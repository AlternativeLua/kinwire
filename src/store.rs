use crate::locks::Held;
use crate::wire::{Credit, Envelope, Level, now};
use anyhow::{Context, Result};
use iroh::{EndpointAddr, EndpointId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};

const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
/// Raise when `mail` changes, with a step that carries old messages over.
const VERSION: i64 = 2;
pub const LOCAL: &str = "local";

pub struct Store(Connection);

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
        if version < VERSION {
            db.execute_batch("DROP TABLE IF EXISTS mail;")?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 2000;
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
             CREATE TABLE IF NOT EXISTS trust(peer TEXT PRIMARY KEY, level INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS credits(
                 peer TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL, allowed INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS mail_open ON mail(state, incoming);",
        )?;
        let store = Self(db);
        store.0.execute("UPDATE mail SET state = 'waiting' WHERE state = 'handing'", [])?;
        store.prune()?;
        Ok(store)
    }

    pub fn prune(&self) -> Result<()> {
        self.0.execute("DELETE FROM mail WHERE sent_at < ?1", [now() - KEEP_MS])?;
        self.0.execute("DELETE FROM sessions WHERE live = 0 AND seen < ?1", [now() - KEEP_MS])?;
        self.0.execute("DELETE FROM levels WHERE session NOT IN (SELECT id FROM sessions)", [])?;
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

    pub fn locks(&self) -> Result<Vec<Held>> {
        let mut query = self.0.prepare_cached("SELECT id, session, room, path, why, since, until, lease, auto FROM locks")?;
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_locks(&self, held: &[Held]) -> Result<()> {
        let all = self.0.unchecked_transaction()?;
        all.execute("DELETE FROM locks", [])?;
        for h in held {
            all.prepare_cached("INSERT INTO locks VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?
                .execute(params![h.id, h.session, h.room, h.path, h.why, h.since, h.until, h.lease, h.auto])?;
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
        Ok(())
    }

    /// A session that opens takes over what waited for closed sessions of the same folder.
    pub fn adopt_mail(&self, session: &str, cwd: &str) -> Result<()> {
        self.0.execute(
            "UPDATE OR IGNORE mail SET session = ?1 WHERE incoming = 1 AND state = 'waiting' AND cwd = ?2
             AND session != '' AND session NOT IN (SELECT id FROM sessions WHERE live = 1)",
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
                 everyone, session, cwd, text, sent_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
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
                m.state
            ],
        )?;
        Ok(added > 0)
    }

    fn mail(&self, rest: &str, params: impl rusqlite::Params) -> Result<Vec<Mail>> {
        let mut query = self.0.prepare_cached(&format!(
            "SELECT seq, peer, incoming, wire_id, thread, reply_to, hop, sender, target, room, text, sent_at, state, note, everyone, id, session FROM mail {rest}"
        ))?;
        let filled = |text: String| (!text.is_empty()).then_some(text);
        let rows = query.query_map(params, |r: &Row| {
            Ok(Mail {
                seq: r.get(0)?,
                peer: r.get(1)?,
                incoming: r.get(2)?,
                envelope: Envelope {
                    id: r.get(3)?,
                    thread: r.get(4)?,
                    reply_to: r.get(5)?,
                    hop: r.get(6)?,
                    from: r.get(7)?,
                    to: filled(r.get(8)?),
                    room: filled(r.get(9)?),
                    text: r.get(10)?,
                    sent_at: r.get(11)?,
                },
                state: r.get(12)?,
                note: r.get(13)?,
                everyone: r.get(14)?,
                id: r.get(15)?,
                session: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn already_received(&self, peer: &str, id: &str) -> Result<bool> {
        Ok(self
            .0
            .query_row("SELECT 1 FROM mail WHERE wire_id = ?1 AND peer = ?2 AND incoming = 1 LIMIT 1", [id, peer], |_| Ok(()))
            .optional()?
            .is_some())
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
        let mut mail = self.mail("ORDER BY seq DESC LIMIT ?1", [limit])?;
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
