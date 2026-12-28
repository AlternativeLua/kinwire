use crate::wire::{Envelope, now};
use anyhow::{Context, Result};
use iroh::{EndpointAddr, EndpointId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};

const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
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

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.exists() {
            crate::home::private().create_new(true).write(true).open(path)?;
        }
        let db = Connection::open(path)?;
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
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL, peer TEXT NOT NULL, incoming INTEGER NOT NULL,
                 thread TEXT NOT NULL, reply_to TEXT, hop INTEGER NOT NULL, sender TEXT NOT NULL, target TEXT NOT NULL,
                 room TEXT NOT NULL, everyone INTEGER NOT NULL, text TEXT NOT NULL, sent_at INTEGER NOT NULL, state TEXT NOT NULL,
                 note TEXT NOT NULL DEFAULT '', UNIQUE(id, peer, incoming, target));
             CREATE INDEX IF NOT EXISTS mail_open ON mail(state, incoming);",
        )?;
        let store = Self(db);
        store.0.execute("DELETE FROM mail WHERE sent_at < ?1", [now() - KEEP_MS])?;
        store.0.execute("DELETE FROM sessions WHERE live = 0 AND seen < ?1", [now() - KEEP_MS])?;
        Ok(store)
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", [key, value])?;
        Ok(())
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

    pub fn remove_peer(&self, id: EndpointId) -> Result<()> {
        self.0.execute("DELETE FROM peers WHERE id = ?1", [id.to_string()])?;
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

    pub fn add_mail(&self, peer: &str, incoming: bool, e: &Envelope, everyone: bool, state: &str) -> Result<bool> {
        let added = self.0.execute(
            "INSERT OR IGNORE INTO mail(id, peer, incoming, thread, reply_to, hop, sender, target, room, everyone, text, sent_at, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                e.id,
                peer,
                incoming,
                e.thread,
                e.reply_to,
                e.hop,
                e.from,
                e.to.as_deref().unwrap_or(""),
                e.room.as_deref().unwrap_or(""),
                everyone,
                e.text,
                e.sent_at,
                state
            ],
        )?;
        Ok(added > 0)
    }

    fn mail(&self, rest: &str, params: impl rusqlite::Params) -> Result<Vec<Mail>> {
        let mut query = self.0.prepare_cached(&format!(
            "SELECT seq, peer, incoming, id, thread, reply_to, hop, sender, target, room, text, sent_at, state, note, everyone FROM mail {rest}"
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn already_received(&self, peer: &str, id: &str) -> Result<bool> {
        Ok(self
            .0
            .query_row("SELECT 1 FROM mail WHERE id = ?1 AND peer = ?2 AND incoming = 1 LIMIT 1", [id, peer], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn find(&self, id: &str) -> Result<Vec<Mail>> {
        self.mail("WHERE id = ?1 ORDER BY seq", [id])
    }

    pub fn queued(&self, peer: EndpointId) -> Result<Vec<Mail>> {
        self.mail("WHERE peer = ?1 AND incoming = 0 AND state = 'queued' ORDER BY seq LIMIT 100", [peer.to_string()])
    }

    /// Room mail with no addressee goes to the first session of that room that opens.
    pub fn waiting(&self, name: &str, room: Option<&str>) -> Result<Vec<Mail>> {
        self.mail(
            "WHERE incoming = 1 AND state = 'waiting' AND (target = ?1 OR target = '')
             AND (room = ?2 OR (room = '' AND target != '')) ORDER BY seq LIMIT 20",
            [name, room.unwrap_or("")],
        )
    }

    pub fn inbox(&self, name: &str, room: Option<&str>, limit: u32) -> Result<Vec<Mail>> {
        let mut mail = self.mail(
            "WHERE incoming = 1 AND target = ?1 AND (room = ?2 OR room = '') ORDER BY seq DESC LIMIT ?3",
            params![name, room.unwrap_or(""), limit],
        )?;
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

    pub fn hand_over(&self, seqs: &[i64], name: &str) -> Result<()> {
        for seq in seqs {
            self.0.execute("UPDATE OR REPLACE mail SET state = 'handed', target = ?2 WHERE seq = ?1", params![seq, name])?;
        }
        Ok(())
    }
}
