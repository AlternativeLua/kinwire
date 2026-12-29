use crate::locks::Held;
use crate::runs::Kept;
use crate::wire::{Credit, Envelope, Level, ReadMark, now};
use anyhow::{Context, Result};
use iroh::{EndpointAddr, EndpointId};
use serde::{Deserialize, Serialize};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DAY_MS: i64 = 24 * 3600 * 1000;
pub const KEEP_DAYS: i64 = 30;
/// How long a message waits for its reader at most.
const UNDELIVERED_DAYS: i64 = 90;
const DONE: &str = "state NOT IN ('queued', 'waiting', 'handing')";
/// Raise when a table changes, with a step that carries what is saved over.
const VERSION: i64 = 3;
pub const LOCAL: &str = "local";

/// The flag says that deleted text still has to be wiped from the journal.
pub struct Store(Connection, Cell<bool>);

#[derive(Debug, Clone)]
pub struct Peer {
    pub id: EndpointId,
    pub name: String,
    pub person: String,
    /// Another computer of the same person: sees every session, not only shared rooms.
    pub mine: bool,
    pub rooms: Vec<String>,
    pub addr: EndpointAddr,
    pub paused: bool,
}

impl Peer {
    pub fn may_use(&self, room: Option<&str>) -> bool {
        self.mine || room.is_some_and(|room| self.rooms.iter().any(|r| r == room))
    }
}

#[derive(Debug, Clone)]
pub struct Mail {
    pub seq: i64,
    /// The id agents see. The sender picks `envelope.id`, so that one is never trusted to be unique.
    pub id: String,
    pub session: String,
    pub peer: String,
    pub incoming: bool,
    pub envelope: Envelope,
    pub everyone: bool,
    pub state: String,
    pub note: String,
    /// 0 while nobody has read it.
    pub read_at: i64,
    pub readers: String,
}

/// Which finished messages to delete. What was not delivered yet always stays, except when it is named itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Forget {
    All,
    OlderThan { days: i64 },
    With { computer: String },
    Room { name: String },
    One { seq: i64 },
}

#[derive(Debug, Clone)]
pub struct SavedSession {
    pub id: String,
    pub name: String,
    pub cwd: PathBuf,
    pub socket: Option<PathBuf>,
    pub pid: Option<i32>,
}

pub struct NewMail<'a> {
    pub id: &'a str,
    pub peer: &'a str,
    pub incoming: bool,
    pub envelope: &'a Envelope,
    pub everyone: bool,
    /// Whose inbox it is in, or who sent it. Empty while a room's mail has no reader.
    pub session: &'a str,
    pub cwd: &'a str,
    pub state: &'a str,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.exists() {
            crate::home::private().create_new(true).write(true).open(path)?;
        }
        let db = Connection::open(path)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        anyhow::ensure!(version <= VERSION, "the messages were saved by a newer kinwire; update this one");
        if version < 2 {
            db.execute_batch("DROP TABLE IF EXISTS mail;")?;
        }
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 2000;
             PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS peers(
                 id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, person TEXT NOT NULL, mine INTEGER NOT NULL,
                 rooms TEXT NOT NULL, addr TEXT NOT NULL, paused INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS rooms(name TEXT PRIMARY KEY, path TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions(
                 id TEXT PRIMARY KEY, name TEXT NOT NULL, cwd TEXT NOT NULL, socket TEXT, pid INTEGER,
                 live INTEGER NOT NULL, seen INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS mail(
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL, wire_id TEXT NOT NULL, peer TEXT NOT NULL, incoming INTEGER NOT NULL,
                 thread TEXT NOT NULL, reply_to TEXT, hop INTEGER NOT NULL, sender TEXT NOT NULL, target TEXT NOT NULL,
                 room TEXT NOT NULL, everyone INTEGER NOT NULL, session TEXT NOT NULL,
                 cwd TEXT NOT NULL, text TEXT NOT NULL, sent_at INTEGER NOT NULL, state TEXT NOT NULL,
                 note TEXT NOT NULL DEFAULT '', UNIQUE(wire_id, peer, incoming, session));
             CREATE TABLE IF NOT EXISTS locks(
                 id TEXT PRIMARY KEY, session TEXT NOT NULL, room TEXT NOT NULL, path TEXT NOT NULL, why TEXT,
                 since INTEGER NOT NULL, until INTEGER NOT NULL, lease INTEGER NOT NULL, auto INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS levels(session TEXT PRIMARY KEY, level INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS quiets(session TEXT PRIMARY KEY, until INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS person_wrote(session TEXT PRIMARY KEY, at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS room_settings(room TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(room, key));
             CREATE TABLE IF NOT EXISTS trust(peer TEXT PRIMARY KEY, level INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS credits(
                 peer TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL, allowed INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS reports(
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, peer TEXT NOT NULL, body TEXT NOT NULL, at INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS mail_open ON mail(state, incoming);",
        )?;
        for (table, column) in [
            ("mail", "human INTEGER NOT NULL DEFAULT 0"),
            ("mail", "urgent INTEGER NOT NULL DEFAULT 0"),
            ("mail", "read_at INTEGER NOT NULL DEFAULT 0"),
            ("mail", "readers TEXT NOT NULL DEFAULT ''"),
            // 1 while the sender still has to be told that it was read.
            ("mail", "receipt INTEGER NOT NULL DEFAULT 0"),
            ("locks", "branch TEXT"),
            ("locks", "tree TEXT"),
        ] {
            let name = column.split(' ').next().unwrap_or_default();
            let known: i64 =
                db.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2", [table, name], |r| r.get(0))?;
            if known == 0 {
                db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column};"))?;
            }
        }
        if (1..3).contains(&version) {
            // Earlier versions left deleted text behind in the file.
            db.execute_batch("VACUUM;")?;
        }
        db.pragma_update(None, "user_version", VERSION)?;
        let store = Self(db, Cell::new((1..3).contains(&version)));
        store.0.execute("UPDATE mail SET state = 'waiting' WHERE state = 'handing'", [])?;
        store.prune()?;
        Ok(store)
    }

    pub fn prune(&self) -> Result<()> {
        let days = self.setting("keep-days")?.and_then(|d| d.parse().ok()).unwrap_or(KEEP_DAYS);
        // What was promised to arrive is not dropped just because the history is short.
        let gone = self.0.execute(
            &format!("DELETE FROM mail WHERE sent_at < ?2 OR (sent_at < ?1 AND {DONE})"),
            [now() - days * DAY_MS, now() - days.max(UNDELIVERED_DAYS) * DAY_MS],
        )?;
        if gone > 0 || self.1.get() {
            self.scrub();
        }
        self.0.execute("DELETE FROM sessions WHERE live = 0 AND seen < ?1", [now() - KEEP_DAYS * DAY_MS])?;
        self.0.execute("DELETE FROM quiets WHERE until < ?1", [now()])?;
        self.0.execute("DELETE FROM reports WHERE at < ?1", [now() - days * DAY_MS])?;
        self.0.execute("DELETE FROM levels WHERE session NOT IN (SELECT id FROM sessions)", [])?;
        self.0.execute("DELETE FROM person_wrote WHERE at < ?1", [now() - days * DAY_MS])?;
        Ok(())
    }

    pub fn runs(&self) -> Result<Vec<Kept>> {
        let mut query = self.0.prepare_cached("SELECT body FROM runs")?;
        let rows = query.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        // One that a later version wrote differently is left out rather than keeping kinwire from starting.
        Ok(rows.iter().filter_map(|body| serde_json::from_str(body).ok()).collect())
    }

    pub fn save_run(&self, run: &Kept) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO runs VALUES (?1, ?2)", [&run.id, &serde_json::to_string(run)?])?;
        Ok(())
    }

    pub fn remove_run(&self, id: &str) -> Result<()> {
        self.0.execute("DELETE FROM runs WHERE id = ?1", [id])?;
        Ok(())
    }

    /// What has to be written into another computer's test run once it is connected.
    pub fn add_report(&self, peer: EndpointId, body: &str) -> Result<()> {
        self.0.execute("INSERT INTO reports(peer, body, at) VALUES (?1, ?2, ?3)", params![peer.to_string(), body, now()])?;
        Ok(())
    }

    pub fn next_report(&self, peer: EndpointId) -> Result<Option<(i64, String)>> {
        let mut query = self.0.prepare_cached("SELECT seq, body FROM reports WHERE peer = ?1 ORDER BY seq LIMIT 1")?;
        Ok(query.query_row([peer.to_string()], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    pub fn drop_report(&self, seq: i64) -> Result<()> {
        self.0.execute("DELETE FROM reports WHERE seq = ?1", [seq])?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    pub fn unset(&self, key: &str) -> Result<()> {
        self.0.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn room_settings(&self) -> Result<Vec<(String, String, String)>> {
        let mut query = self.0.prepare_cached("SELECT room, key, value FROM room_settings ORDER BY room, key")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn room_setting(&self, room: &str, key: &str) -> Result<Option<String>> {
        let own = self
            .0
            .query_row("SELECT value FROM room_settings WHERE room = ?1 AND key = ?2", [room, key], |r| r.get(0))
            .optional()?;
        Ok(match own {
            Some(value) => Some(value),
            None => self.setting(key)?,
        })
    }

    pub fn set_room(&self, room: &str, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(value) => self.0.execute("INSERT OR REPLACE INTO room_settings VALUES (?1, ?2, ?3)", [room, key, value])?,
            None => self.0.execute("DELETE FROM room_settings WHERE room = ?1 AND key = ?2", [room, key])?,
        };
        Ok(())
    }

    /// Until when a session, or with an empty name the whole computer, wants quiet.
    pub fn quiet(&self, session: &str) -> Result<Option<i64>> {
        Ok(self
            .0
            .query_row(
                "SELECT MAX(until) FROM quiets WHERE session IN ('', ?1) AND until > ?2",
                params![session, now()],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn quiets(&self) -> Result<Vec<(String, i64)>> {
        let mut query = self.0.prepare_cached("SELECT session, until FROM quiets WHERE until > ?1")?;
        let rows = query.query_map([now()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_quiet(&self, session: &str, until: Option<i64>) -> Result<()> {
        match until {
            Some(until) => self.0.execute("INSERT OR REPLACE INTO quiets VALUES (?1, ?2)", params![session, until])?,
            None => self.0.execute("DELETE FROM quiets WHERE session = ?1", [session])?,
        };
        Ok(())
    }

    /// Deletes for good: the text is wiped from the database and its journal.
    pub fn forget(&self, what: &Forget) -> Result<(usize, bool)> {
        let count = match what {
            Forget::All => self.0.execute(&format!("DELETE FROM mail WHERE {DONE}"), [])?,
            Forget::OlderThan { days } => {
                self.0.execute(&format!("DELETE FROM mail WHERE {DONE} AND sent_at < ?1"), [now() - days * DAY_MS])?
            }
            Forget::With { computer } => self.0.execute(
                &format!("DELETE FROM mail WHERE {DONE} AND peer = (SELECT id FROM peers WHERE name = ?1)"),
                [computer],
            )?,
            Forget::Room { name } => self.0.execute(&format!("DELETE FROM mail WHERE {DONE} AND room = ?1"), [name])?,
            Forget::One { seq } => self.0.execute(
                "DELETE FROM mail WHERE state != 'handing' AND EXISTS (SELECT 1 FROM mail AS one WHERE one.seq = ?1
                 AND one.wire_id = mail.wire_id AND one.peer = mail.peer AND one.incoming = mail.incoming)",
                [seq],
            )?,
        };
        self.scrub();
        Ok((count, !self.1.get()))
    }

    /// Empties the journal, which still holds what was deleted from the database itself. While another program reads the
    /// database that cannot be done; then it is tried again later, without keeping anyone waiting.
    fn scrub(&self) {
        let _ = self.0.busy_timeout(Duration::from_millis(100));
        let busy = self.0.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0)).unwrap_or(1);
        let _ = self.0.busy_timeout(Duration::from_secs(2));
        self.1.set(busy != 0);
    }

    /// Marks what this session was handed as read. The sender hears of it if `tell`.
    pub fn mark_read(&self, session: &str, ids: &[String], by: &str, tell: bool) -> Result<usize> {
        let mut count = 0;
        for id in ids {
            count += self.0.execute(
                // By the name the sender wrote to: the session may be somewhere else by now.
                "UPDATE mail SET read_at = ?3, readers = CASE target WHEN '' THEN ?4 ELSE target END, receipt = (peer != 'local' AND ?5)
                 WHERE id = ?1 AND session = ?2 AND incoming = 1 AND state IN ('handed', 'handing') AND read_at = 0",
                params![id, session, now(), by, tell],
            )?;
        }
        Ok(count)
    }

    pub fn unread(&self, session: &str) -> Result<Vec<String>> {
        let mut query = self
            .0
            .prepare_cached("SELECT id FROM mail WHERE session = ?1 AND incoming = 1 AND state = 'handed' AND read_at = 0 ORDER BY seq DESC LIMIT 200")?;
        let rows = query.query_map([session], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn receipts_due(&self, peer: EndpointId) -> Result<Vec<(i64, ReadMark)>> {
        let mut query = self
            .0
            .prepare_cached("SELECT seq, wire_id, readers FROM mail WHERE peer = ?1 AND receipt = 1 ORDER BY seq LIMIT 100")?;
        let rows = query.query_map([peer.to_string()], |r| Ok((r.get(0)?, ReadMark { id: r.get(1)?, by: r.get(2)? })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn no_receipts(&self) -> Result<()> {
        self.0.execute("UPDATE mail SET receipt = 0 WHERE receipt = 1", [])?;
        Ok(())
    }

    pub fn receipts_told(&self, seqs: &[i64]) -> Result<()> {
        for seq in seqs {
            self.0.execute("UPDATE mail SET receipt = 2 WHERE seq = ?1", [seq])?;
        }
        Ok(())
    }

    /// A computer says that a message from here was read there. It can only speak about what was sent to it.
    pub fn was_read(&self, peer: &str, mark: &ReadMark) -> Result<()> {
        self.0.execute(
            "UPDATE mail SET read_at = CASE read_at WHEN 0 THEN ?3 ELSE read_at END,
                 readers = CASE WHEN readers = '' THEN ?4 WHEN length(readers) > 300 OR ', ' || readers || ', ' LIKE '%, ' || ?4 || ', %'
                     THEN readers ELSE readers || ', ' || ?4 END,
                 state = CASE state WHEN 'queued' THEN 'sent' ELSE state END
             WHERE wire_id = ?1 AND peer = ?2 AND incoming = 0 AND state IN ('sent', 'stored', 'queued')",
            params![mark.id, peer, now(), mark.by],
        )?;
        Ok(())
    }

    /// What this session sent, oldest first.
    pub fn sent_by(&self, session: &str, limit: u32) -> Result<Vec<Mail>> {
        let mut mail = self.mail(
            "WHERE (incoming = 0 AND session = ?1) OR (peer = 'local' AND note = ?1) ORDER BY seq DESC LIMIT ?2",
            params![session, limit],
        )?;
        mail.reverse();
        Ok(mail)
    }

    pub fn locks(&self) -> Result<Vec<Held>> {
        let mut query = self.0.prepare_cached("SELECT id, session, room, path, why, since, until, lease, auto, branch, tree FROM locks")?;
        let rows = query.query_map([], |r| {
            Ok(Held {
                id: r.get(0)?,
                session: r.get(1)?,
                room: r.get(2)?,
                path: r.get(3)?,
                why: r.get(4)?,
                since: r.get(5)?,
                until: r.get(6)?,
                lease: r.get(7)?,
                auto: r.get(8)?,
                branch: r.get(9)?,
                tree: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_locks(&self, held: &[Held]) -> Result<()> {
        let all = self.0.unchecked_transaction()?;
        all.execute("DELETE FROM locks", [])?;
        for h in held {
            all.prepare_cached("INSERT INTO locks(id, session, room, path, why, since, until, lease, auto, branch, tree) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)")?
                .execute(params![h.id, h.session, h.room, h.path, h.why, h.since, h.until, h.lease, h.auto, h.branch, h.tree])?;
        }
        Ok(all.commit()?)
    }

    /// The level the person gave this session itself, if any.
    pub fn level(&self, session: &str) -> Result<Option<Level>> {
        let level: Option<u8> =
            self.0.query_row("SELECT level FROM levels WHERE session = ?1", [session], |r| r.get(0)).optional()?;
        Ok(level.map(Level::from))
    }

    pub fn save_level(&self, session: &str, level: Level) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO levels VALUES (?1, ?2)", params![session, u8::from(level)])?;
        Ok(())
    }

    /// The most say agents of a computer can have here, whatever their own user gave them.
    /// `None` until the person decides: then another person's agents never have more say than anyone here.
    pub fn trust(&self, peer: &Peer) -> Result<Option<Level>> {
        let saved: Option<u8> =
            self.0.query_row("SELECT level FROM trust WHERE peer = ?1", [peer.id.to_string()], |r| r.get(0)).optional()?;
        Ok(saved.map(Level::from).or(peer.mine.then_some(Level::Lead)))
    }

    pub fn save_trust(&self, peer: EndpointId, level: Option<Level>) -> Result<()> {
        match level {
            Some(level) => {
                self.0.execute("INSERT OR REPLACE INTO trust VALUES (?1, ?2)", params![peer.to_string(), u8::from(level)])?
            }
            None => self.0.execute("DELETE FROM trust WHERE peer = ?1", [peer.to_string()])?,
        };
        Ok(())
    }

    /// Each computer's wish for how to be credited, and whether the person here agreed to it.
    pub fn credits(&self) -> Result<Vec<(String, Credit, bool)>> {
        let mut query = self.0.prepare_cached("SELECT peer, name, email, allowed FROM credits")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, Credit { name: r.get(1)?, email: r.get(2)? }, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_credit(&self, peer: EndpointId, credit: Option<&Credit>, allowed: bool) -> Result<()> {
        let peer = peer.to_string();
        match credit {
            Some(c) => self.0.execute("INSERT OR REPLACE INTO credits VALUES (?1, ?2, ?3, ?4)", params![peer, c.name, c.email, allowed])?,
            None => self.0.execute("DELETE FROM credits WHERE peer = ?1", [peer])?,
        };
        Ok(())
    }

    /// Computers whose agents wrote to this session, or without one to anyone in these rooms, and not just to everyone.
    pub fn helpers(&self, session: Option<&str>, rooms: &[String], since: i64) -> Result<Vec<String>> {
        let mut query = self.0.prepare_cached(
            "SELECT DISTINCT peer FROM mail WHERE incoming = 1 AND everyone = 0 AND state = 'handed' AND sent_at >= ?1
             AND room IN (SELECT value FROM json_each(?2)) AND (?3 IS NULL OR session = ?3)",
        )?;
        let rows = query.query_map(params![since, serde_json::to_string(rooms)?, session], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn peers(&self) -> Result<Vec<Peer>> {
        let mut query = self.0.prepare_cached("SELECT id, name, person, mine, rooms, addr, paused FROM peers ORDER BY name")?;
        let rows = query.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get(6)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, person, mine, rooms, addr, paused) = row?;
            Ok(Peer {
                id: id.parse().ok().context("damaged peer id")?,
                name,
                person,
                mine,
                rooms: serde_json::from_str(&rooms)?,
                addr: serde_json::from_str(&addr)?,
                paused,
            })
        })
        .collect()
    }

    pub fn peer(&self, id: EndpointId) -> Result<Option<Peer>> {
        Ok(self.peers()?.into_iter().find(|p| p.id == id))
    }

    pub fn save_peer(&self, peer: &Peer) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO peers VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                peer.id.to_string(),
                peer.name,
                peer.person,
                peer.mine,
                serde_json::to_string(&peer.rooms)?,
                serde_json::to_string(&peer.addr)?,
                peer.paused
            ],
        )?;
        Ok(())
    }

    /// Only the address: the network side must never write back access rights it read earlier.
    pub fn save_addr(&self, id: EndpointId, addr: &EndpointAddr) -> Result<()> {
        self.0.execute("UPDATE peers SET addr = ?2 WHERE id = ?1", params![id.to_string(), serde_json::to_string(addr)?])?;
        Ok(())
    }

    pub fn remove_peer(&self, id: EndpointId) -> Result<()> {
        self.0.execute("DELETE FROM peers WHERE id = ?1", [id.to_string()])?;
        self.0.execute("DELETE FROM credits WHERE peer = ?1", [id.to_string()])?;
        self.0.execute("DELETE FROM trust WHERE peer = ?1", [id.to_string()])?;
        self.0.execute("DELETE FROM reports WHERE peer = ?1", [id.to_string()])?;
        self.0.execute("DELETE FROM settings WHERE key = 'about:' || ?1", [id.to_string()])?;
        self.0.execute(
            "UPDATE mail SET state = 'refused', note = 'the computer was removed' WHERE peer = ?1 AND state = 'queued'",
            [id.to_string()],
        )?;
        self.0.execute("DELETE FROM mail WHERE peer = ?1 AND state = 'waiting'", [id.to_string()])?;
        Ok(())
    }

    pub fn rooms(&self) -> Result<Vec<(String, PathBuf)>> {
        let mut query = self.0.prepare_cached("SELECT name, path FROM rooms ORDER BY name")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_room(&self, name: &str, path: &Path) -> Result<()> {
        let path = path.to_str().context("the folder's name is not valid text")?;
        self.0.execute("INSERT OR REPLACE INTO rooms VALUES (?1, ?2)", [name, path])?;
        Ok(())
    }

    pub fn remove_room(&self, name: &str) -> Result<bool> {
        self.0.execute("DELETE FROM room_settings WHERE room = ?1", [name])?;
        Ok(self.0.execute("DELETE FROM rooms WHERE name = ?1", [name])? > 0)
    }

    pub fn save_session(&self, s: &SavedSession, live: bool) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![s.id, s.name, s.cwd.to_string_lossy(), s.socket.as_ref().map(|p| p.to_string_lossy()), s.pid, live, now()],
        )?;
        Ok(())
    }

    pub fn end_session(&self, id: &str) -> Result<()> {
        self.0.execute("UPDATE sessions SET live = 0, seen = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    /// After `/clear` the same window goes on under a new id.
    pub fn move_mail(&self, from: &str, to: &str) -> Result<()> {
        self.0.execute("UPDATE OR IGNORE mail SET session = ?2 WHERE session = ?1", [from, to])?;
        self.0.execute("UPDATE mail SET note = ?2 WHERE note = ?1 AND peer = 'local'", [from, to])?;
        self.0.execute("UPDATE OR REPLACE quiets SET session = ?2 WHERE session = ?1", [from, to])?;
        self.0.execute("UPDATE OR REPLACE person_wrote SET session = ?2 WHERE session = ?1", [from, to])?;
        Ok(())
    }

    /// A session that opens takes over what waited for closed sessions of the same folder.
    pub fn adopt_mail(&self, session: &str, cwd: &str) -> Result<()> {
        self.0.execute(
            "UPDATE OR IGNORE mail SET session = ?1 WHERE incoming = 1 AND state = 'waiting' AND cwd = ?2
             AND session NOT IN ('', 'human') AND session NOT IN (SELECT id FROM sessions WHERE live = 1)",
            [session, cwd],
        )?;
        Ok(())
    }

    pub fn drop_revoked(&self, peer: EndpointId, rooms: &[String]) -> Result<()> {
        self.0.execute(
            "DELETE FROM mail WHERE peer = ?1 AND incoming = 1 AND state = 'waiting'
             AND room NOT IN (SELECT value FROM json_each(?2))",
            [peer.to_string(), serde_json::to_string(rooms)?],
        )?;
        Ok(())
    }

    pub fn session_name(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.query_row("SELECT name FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?)
    }

    /// Sessions by name that are closed now but may come back, newest first.
    pub fn known_sessions(&self, live_only: bool) -> Result<Vec<SavedSession>> {
        let mut query = self
            .0
            .prepare_cached("SELECT id, name, cwd, socket, pid FROM sessions WHERE live >= ?1 ORDER BY seen DESC")?;
        let rows = query.query_map([live_only], |r| {
            Ok(SavedSession {
                id: r.get(0)?,
                name: r.get(1)?,
                cwd: PathBuf::from(r.get::<_, String>(2)?),
                socket: r.get::<_, Option<String>>(3)?.map(PathBuf::from),
                pid: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_mail(&self, m: &NewMail) -> Result<bool> {
        let e = m.envelope;
        let added = self.0.execute(
            "INSERT OR IGNORE INTO mail(id, wire_id, peer, incoming, thread, reply_to, hop, sender, target, room,
                 everyone, session, cwd, text, sent_at, state, human, urgent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                m.id,
                e.id,
                m.peer,
                m.incoming,
                e.thread,
                e.reply_to,
                e.hop,
                e.from,
                e.to.as_deref().unwrap_or(""),
                e.room.as_deref().unwrap_or(""),
                m.everyone,
                m.session,
                m.cwd,
                e.text,
                e.sent_at,
                m.state,
                e.human,
                e.urgent
            ],
        )?;
        Ok(added > 0)
    }

    fn mail(&self, rest: &str, params: impl rusqlite::Params) -> Result<Vec<Mail>> {
        let mut query = self.0.prepare_cached(&format!(
            "SELECT seq, peer, incoming, wire_id, thread, reply_to, hop, sender, target, room, text, sent_at, state, note, everyone, id, session, human, urgent, read_at, readers FROM mail {rest}"
        ))?;
        let filled = |text: String| (!text.is_empty()).then_some(text);
        let rows = query.query_map(params, |r: &Row| {
            Ok(Mail {
                seq: r.get(0)?,
                peer: r.get(1)?,
                incoming: r.get(2)?,
                envelope: Envelope {
                    fresh: r.get::<_, u32>(6)? == 0,
                    id: r.get(3)?,
                    thread: r.get(4)?,
                    reply_to: r.get(5)?,
                    hop: r.get(6)?,
                    from: r.get(7)?,
                    to: filled(r.get(8)?),
                    room: filled(r.get(9)?),
                    text: r.get(10)?,
                    sent_at: r.get(11)?,
                    human: r.get(17)?,
                    urgent: r.get(18)?,
                },
                state: r.get(12)?,
                note: r.get(13)?,
                everyone: r.get(14)?,
                id: r.get(15)?,
                session: r.get(16)?,
                read_at: r.get(19)?,
                readers: r.get(20)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a message came before, and then the sessions that do not have it yet.
    pub fn person_wrote(&self, session: &str) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO person_wrote VALUES (?1, ?2)", params![session, now()])?;
        Ok(())
    }

    /// How far the newest message from this agent, or without one from any agent, was from a person. Nothing counts from before
    /// the user wrote to the session.
    pub fn last_heard(&self, session: &str, from: Option<(&str, &str)>) -> Result<Option<u32>> {
        let (peer, sender) = from.unwrap_or_default();
        let mut query = self.0.prepare_cached(
            "SELECT hop FROM mail WHERE session = ?1 AND incoming = 1 AND human = 0 AND (?2 = '' OR (peer = ?2 AND sender = ?3))
             AND sent_at > COALESCE((SELECT at FROM person_wrote WHERE session = ?1), 0) ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(query.query_row([session, peer, sender], |r| r.get(0)).optional()?)
    }

    /// The same for the newest message from a session here to another computer's agent.
    pub fn last_sent(&self, session: &str, peer: &str, to: &str) -> Result<Option<u32>> {
        let mut query = self.0.prepare_cached(
            "SELECT hop FROM mail WHERE session = ?1 AND incoming = 0 AND peer = ?2 AND target = ?3
             AND sent_at > COALESCE((SELECT at FROM person_wrote WHERE session = ?1), 0) ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(query.query_row([session, peer, to], |r| r.get(0)).optional()?)
    }

    pub fn already_received(&self, peer: &str, id: &str) -> Result<Option<Vec<String>>> {
        let mut query = self
            .0
            .prepare_cached("SELECT session, state IN ('waiting', 'handing') FROM mail WHERE wire_id = ?1 AND peer = ?2 AND incoming = 1")?;
        let rows: Vec<(String, bool)> =
            query.query_map([id, peer], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok((!rows.is_empty()).then(|| rows.into_iter().filter(|(_, waits)| *waits).map(|(session, _)| session).collect()))
    }

    pub fn still_queued(&self, seq: i64) -> Result<bool> {
        Ok(self.0.query_row("SELECT 1 FROM mail WHERE seq = ?1 AND state = 'queued'", [seq], |_| Ok(())).optional()?.is_some())
    }

    pub fn received(&self, session: &str, id: &str) -> Result<Option<Mail>> {
        Ok(self.mail("WHERE id = ?1 AND session = ?2 AND incoming = 1 LIMIT 1", [id, session])?.pop())
    }

    pub fn letter(&self, seq: i64) -> Result<Option<Mail>> {
        Ok(self.mail("WHERE seq = ?1", [seq])?.pop())
    }

    pub fn sent(&self, peer: &str, wire_id: &str) -> Result<Option<Mail>> {
        Ok(self.mail("WHERE wire_id = ?1 AND peer = ?2 AND incoming = 0 LIMIT 1", [wire_id, peer])?.pop())
    }

    pub fn note_local_sender(&self, wire_id: &str, session: &str) -> Result<()> {
        self.0.execute("UPDATE mail SET note = ?2 WHERE wire_id = ?1 AND peer = 'local'", [wire_id, session])?;
        Ok(())
    }

    pub fn sent_locally(&self, wire_id: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT note FROM mail WHERE wire_id = ?1 AND peer = 'local' LIMIT 1", [wire_id], |r| r.get(0))
            .optional()?)
    }

    pub fn waiting_from(&self, peer: &str, session: &str) -> Result<usize> {
        let count: i64 = self.0.query_row(
            "SELECT COUNT(*) FROM mail WHERE peer = ?1 AND session = ?2 AND incoming = 1 AND state = 'waiting'",
            [peer, session],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn queued(&self, peer: EndpointId) -> Result<Vec<Mail>> {
        self.mail("WHERE peer = ?1 AND incoming = 0 AND state = 'queued' ORDER BY seq LIMIT 1000", [peer.to_string()])
    }

    /// Mail for this session, or for its room when nobody was there.
    pub fn waiting(&self, session: &str, room: Option<&str>) -> Result<Vec<Mail>> {
        self.mail(
            "WHERE incoming = 1 AND state = 'waiting' AND (session = ?1 OR (session = '' AND room = ?2))
             ORDER BY seq LIMIT 2000",
            [session, room.unwrap_or("")],
        )
    }

    pub fn inbox(&self, session: &str, limit: u32) -> Result<Vec<Mail>> {
        let mut mail =
            self.mail("WHERE incoming = 1 AND session = ?1 ORDER BY seq DESC LIMIT ?2", params![session, limit])?;
        mail.reverse();
        Ok(mail)
    }

    pub fn log(&self, limit: u32) -> Result<Vec<Mail>> {
        // A message to several sessions is one message.
        let mut mail = self.mail(
            "WHERE seq IN (SELECT MAX(seq) FROM mail GROUP BY wire_id, peer, incoming) ORDER BY seq DESC LIMIT ?1",
            [limit],
        )?;
        mail.reverse();
        Ok(mail)
    }

    pub fn settle(&self, seq: i64, state: &str, note: &str) -> Result<()> {
        self.0.execute("UPDATE mail SET state = ?2, note = ?3 WHERE seq = ?1", params![seq, state, note])?;
        Ok(())
    }

    /// Taken before posting, so that two sessions can never show the same message.
    pub fn claim(&self, seqs: &[i64], session: &str, cwd: &str) -> Result<()> {
        for seq in seqs {
            self.0.execute(
                "UPDATE OR REPLACE mail SET state = 'handing', session = ?2, cwd = ?3 WHERE seq = ?1",
                params![seq, session, cwd],
            )?;
        }
        Ok(())
    }

    pub fn give_back(&self, seqs: &[i64]) -> Result<()> {
        for seq in seqs {
            self.0.execute("UPDATE mail SET state = 'waiting' WHERE seq = ?1", [seq])?;
        }
        Ok(())
    }

    pub fn hand_over(&self, seqs: &[i64], session: &str, name: &str) -> Result<()> {
        for seq in seqs {
            self.0.execute(
                "UPDATE OR REPLACE mail SET state = 'handed', session = ?2, target = ?3 WHERE seq = ?1",
                params![seq, session, name],
            )?;
        }
        Ok(())
    }
}
