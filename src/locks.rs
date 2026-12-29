use crate::guard::{self, Limit};
use crate::net::ask;
use crate::node::{Caller, Node, branch_of, lock, overlap, shared_path};
use crate::store::Peer;
use crate::wire::{Answer, Claim, Frame, Level, Lock, new_id, now, valid_id};
use anyhow::{Context, Result, bail, ensure};
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::time::Duration;

const MAX_PATHS: usize = 20;
const MAX_HELD: usize = 100;
const MAX_THEIRS: usize = 300;
const MAX_WAITING: usize = 200;
const MAX_MINUTES: u64 = 480;
/// More than one or two at a time is hoarding.
const MAX_ISSUES: usize = 3;
/// Issues are claimed as locks inside git's own folder, where no file can be locked. So computers with an older kinwire respect them.
const ISSUES: &str = ".git/kinwire/issue/";
const CLAIM_WAIT: Duration = Duration::from_secs(2);
/// How long the others have after the start to say what they have locked.
const FIRST_WORDS: Duration = Duration::from_secs(3);
/// Longer than a claim can take, so a promise outlives the gap until the lock itself is announced.
const PROMISE_MS: i64 = 10_000;
const REMEMBER_MS: i64 = 2 * 3600 * 1000;
/// Longer than any lock and the longest quiet mode together.
const WAIT_MS: i64 = 8 * 24 * 3600 * 1000;
const DENIED_MS: i64 = 10 * 60_000;
/// Longer than the pause between two looks at what is due, so others hear of a renewal before their copy ends.
const RENEW_MS: i64 = 45_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub id: String,
    pub session: String,
    pub room: String,
    pub path: String,
    pub why: Option<String>,
    pub since: i64,
    pub until: i64,
    pub lease: i64,
    pub auto: bool,
    /// Set where locks count per branch.
    pub branch: Option<String>,
    /// The copy of the project it is in. In one copy there is only one file, whatever branch comes and goes.
    pub tree: Option<String>,
}

struct Theirs {
    /// Given here. The id they sent is only good for telling their own locks apart.
    key: String,
    lock: Lock,
    holder: String,
    since: i64,
    until: i64,
}

struct Pending {
    id: String,
    session: String,
    room: String,
    branch: Option<String>,
    tree: Option<String>,
    paths: Vec<String>,
    since: i64,
    lost: bool,
}

struct Promise {
    peer: EndpointId,
    room: String,
    branch: Option<String>,
    paths: Vec<String>,
    agent: String,
    why: Option<String>,
    left: i64,
    until: i64,
}

/// Files that sessions here give up once the computer that asked for them has really locked them.
struct Takeover {
    peer: EndpointId,
    room: String,
    paths: Vec<String>,
    sessions: Vec<String>,
    until: i64,
}

/// What an agent here was turned away for, kept so that the person can see it and go past it.
struct Denied {
    key: String,
    peer: EndpointId,
    room: String,
    path: String,
    holder: String,
    why: Option<String>,
    elsewhere: bool,
    at: i64,
    until: i64,
}

/// The person here chose to work past what a computer says about this path.
struct Ignored {
    peer: EndpointId,
    room: String,
    path: String,
    until: i64,
}

#[derive(Serialize, Deserialize)]
struct Waiting {
    session: String,
    room: String,
    branch: Option<String>,
    tree: Option<String>,
    path: String,
    since: i64,
    /// The computer that has it, and until when it said so. After a restart nothing is known until that computer is heard again.
    holder: Option<(String, i64)>,
}

struct Recent {
    room: String,
    path: String,
    who: String,
    at: i64,
}

/// Where a path counts.
struct Spot<'a> {
    room: &'a str,
    branch: &'a Option<String>,
    /// `None` when it is somewhere else.
    tree: &'a Option<String>,
}

impl Spot<'_> {
    /// Whether something else on this computer is in another copy and on another branch.
    fn apart_here(&self, branch: &Option<String>, tree: &Option<String>) -> bool {
        apart(self.branch, branch) && self.tree != tree
    }
}

#[derive(Default)]
pub(crate) struct Table {
    held: Vec<Held>,
    theirs: HashMap<EndpointId, Vec<Theirs>>,
    pending: Vec<Pending>,
    promised: Vec<Promise>,
    waiting: Vec<Waiting>,
    recent: Vec<Recent>,
    takeovers: Vec<Takeover>,
    denied: Vec<Denied>,
    ignored: Vec<Ignored>,
    /// Until when each computer believes each lock here lasts.
    published: HashMap<(EndpointId, String), i64>,
    /// Which sessions were told already that a computer has the same file, by the lock they hold.
    warned: HashSet<(EndpointId, String)>,
    /// What was last saved of `waiting`.
    saved: String,
    /// Computers whose list of locks came since the start.
    heard: HashSet<EndpointId>,
}

enum Clash {
    Here(Held),
    Taking { session: String },
    There { peer: EndpointId, lock: Lock, left: i64 },
    Promised { peer: EndpointId, path: String, agent: String, why: Option<String>, left: i64 },
}

fn clash(room: &str, path: &str, other_room: &str, other: &str) -> bool {
    room == other_room && overlap(&path.to_lowercase(), &other.to_lowercase())
}

/// On different branches, and both sides want locks to count per branch. If only one does, it counts everywhere, so that both
/// computers always come to the same answer.
fn apart(a: &Option<String>, b: &Option<String>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

fn valid_branch(name: &str) -> bool {
    (1..=200).contains(&name.len()) && !name.chars().any(|c| c.is_control() || c.is_whitespace()) && guard::clean(name) == name
}

fn covers(held: &str, path: &str) -> bool {
    Path::new(&path.to_lowercase()).starts_with(held.to_lowercase())
}

pub(crate) fn valid_path(path: &str) -> bool {
    (1..=400).contains(&path.len())
        && !path.chars().any(char::is_control)
        && guard::clean(path) == path
        && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)))
}

fn issue_of(path: &str) -> Option<&str> {
    path.strip_prefix(ISSUES).filter(|key| valid_issue(key))
}

fn valid_issue(key: &str) -> bool {
    (1..=40).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !key.starts_with('-')
}

/// `42`, `#42`, `ABC-12` or the address of an issue. The same issue always gives the same key.
pub fn issue_key(text: &str) -> Result<String> {
    let text = text.trim();
    let last = match text.split_once("/issues/") {
        Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or_default(),
        None => text.trim_start_matches('#'),
    };
    let key = if last.bytes().all(|b| b.is_ascii_digit()) { last.trim_start_matches('0') } else { last };
    ensure!(valid_issue(key), "name an issue by its number, such as 42");
    Ok(key.to_uppercase())
}

pub fn issue_name(key: &str) -> String {
    if key.bytes().all(|b| b.is_ascii_digit()) { format!("#{key}") } else { key.into() }
}

/// What a lock is on, in words.
pub fn thing(path: &str) -> String {
    issue_of(path).map_or_else(|| path.into(), |key| format!("issue {}", issue_name(key)))
}

impl Table {
    /// What a session waits for, newest first, and who has it.
    pub fn waits_of(
        &self,
        session: &str,
        room: Option<&str>,
        names: &HashMap<String, String>,
        here: &str,
    ) -> Vec<(String, Option<String>, i64)> {
        let holder = |w: &Waiting| {
            let own = self.held.iter().find(|h| h.session != session && clash(&w.room, &w.path, &h.room, &h.path));
            let own = own.map(|h| format!("{}@{here}", names.get(&h.session).map_or("agent", String::as_str)));
            let theirs = || {
                self.theirs
                    .values()
                    .flatten()
                    .find(|t| clash(&w.room, &w.path, &t.lock.room, &t.lock.path))
                    .map(|t| t.holder.clone())
            };
            let denied = || self.denied.iter().find(|d| clash(&w.room, &w.path, &d.room, &d.path)).map(|d| d.holder.clone());
            own.or_else(theirs).or_else(denied)
        };
        self.waiting
            .iter()
            .rev()
            .filter(|w| w.session == session && room == Some(w.room.as_str()))
            .map(|w| (w.path.clone(), holder(w), w.since))
            .collect()
    }

    /// The issue a session claimed last, with its title.
    pub fn claim_of(&self, session: &str, room: Option<&str>) -> Option<(String, Option<String>)> {
        let claims = self
            .held
            .iter()
            .filter(|h| h.session == session && room == Some(h.room.as_str()))
            .filter_map(|h| Some((issue_of(&h.path)?, h)));
        claims.max_by_key(|(_, h)| h.since).map(|(key, h)| (issue_name(key), h.why.clone()))
    }

    pub fn load(&mut self, held: Vec<Held>, waiting: Option<String>) {
        self.held = held;
        self.waiting = waiting.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    }

    fn expire(&mut self) {
        let now = now();
        self.held.retain(|h| h.until > now);
        for list in self.theirs.values_mut() {
            let (live, gone): (Vec<_>, Vec<_>) = std::mem::take(list).into_iter().partition(|t| t.until > now);
            *list = live;
            self.recent.extend(gone.into_iter().map(|t| Recent { room: t.lock.room, path: t.lock.path, who: t.holder, at: now }));
        }
        self.pending.retain(|p| now - p.since < PROMISE_MS);
        self.promised.retain(|p| p.until > now);
        self.waiting.retain(|w| now - w.since < WAIT_MS);
        self.recent.retain(|r| now - r.at < REMEMBER_MS);
        let extra = self.recent.len().saturating_sub(300);
        self.recent.drain(..extra);
        self.takeovers.retain(|t| t.until > now);
        self.denied.retain(|d| d.until > now);
        self.ignored.retain(|i| i.until > now);
        self.published.retain(|(_, id), _| self.held.iter().any(|h| h.id == *id));
        self.warned.retain(|(_, id)| self.held.iter().any(|h| h.id == *id));
    }

    fn ignores(&self, peer: EndpointId, room: &str, path: &str) -> bool {
        self.ignored.iter().any(|i| i.peer == peer && i.room == room && covers(&i.path, path))
    }

    fn deny(&mut self, peer: EndpointId, lock: &Lock, holder: String) {
        let until = now() + (lock.left_seconds as i64 * 1000).clamp(2 * 60_000, DENIED_MS);
        let same = |d: &Denied| d.peer == peer && d.room == lock.room && d.path == lock.path;
        let key = self.denied.iter().find(|d| same(d)).map_or_else(|| new_id("d"), |d| d.key.clone());
        self.denied.retain(|d| !same(d));
        if self.denied.len() < 200 {
            let (room, path, why) = (lock.room.clone(), lock.path.clone(), lock.why.clone());
            self.denied.push(Denied { key, peer, room, path, holder, why, elsewhere: lock.elsewhere, at: now(), until });
        }
    }

    /// Everything that stands in the way of `path`, except what `session` or `asking` has itself.
    fn against(&self, at: &Spot, path: &str, session: &str, asking: Option<EndpointId>, peers: &[Peer]) -> Vec<Clash> {
        let (room, branch) = (at.room, at.branch);
        let allowed =
            |id: &EndpointId| Some(*id) != asking && peers.iter().any(|p| p.id == *id && !p.paused && p.may_use(Some(room)));
        let mut found = Vec::new();
        for h in &self.held {
            if h.session != session && clash(room, path, &h.room, &h.path) && !at.apart_here(&h.branch, &h.tree) {
                found.push(Clash::Here(h.clone()));
            }
        }
        for (peer, list) in self.theirs.iter().filter(|(peer, _)| allowed(peer)) {
            for t in list {
                let past = self.ignores(*peer, room, &t.lock.path) || self.ignores(*peer, room, path);
                if clash(room, path, &t.lock.room, &t.lock.path) && !apart(branch, &t.lock.branch) && !past {
                    found.push(Clash::There { peer: *peer, lock: t.lock.clone(), left: t.until - now() });
                }
            }
        }
        for p in self.promised.iter().filter(|p| allowed(&p.peer) && !apart(branch, &p.branch)) {
            let other = p.paths.iter().find(|other| clash(room, path, &p.room, other) && !self.ignores(p.peer, room, other));
            if let Some(other) = other.filter(|_| !self.ignores(p.peer, room, path)) {
                found.push(Clash::Promised {
                    peer: p.peer,
                    path: other.clone(),
                    agent: p.agent.clone(),
                    why: p.why.clone(),
                    left: p.left,
                });
            }
        }
        if asking.is_none() {
            for p in self.pending.iter().filter(|p| p.session != session && !at.apart_here(&p.branch, &p.tree)) {
                if p.paths.iter().any(|other| clash(room, path, &p.room, other)) {
                    found.push(Clash::Taking { session: p.session.clone() });
                }
            }
        }
        found
    }

    fn wait_for(&mut self, session: &str, at: &Spot, path: &str, holder: Option<(EndpointId, i64)>) {
        // There are other issues to do, so nobody waits for one.
        if issue_of(path).is_some() {
            return;
        }
        let (room, branch) = (at.room, at.branch);
        let holder = holder.map(|(peer, until)| (peer.to_string(), until));
        let known = |w: &&mut Waiting| {
            w.session == session && w.room == room && w.path == path && w.branch == *branch && w.tree == *at.tree
        };
        if let Some(w) = self.waiting.iter_mut().find(known) {
            w.holder = holder.or(w.holder.take());
        } else if !self.waits_full(session) {
            let (session, room, branch, tree) = (session.into(), room.into(), branch.clone(), at.tree.clone());
            self.waiting.push(Waiting { session, room, branch, tree, path: path.into(), since: now(), holder });
        }
    }

    /// Refuses one lock too many, and lets go of the oldest one that came from an edit.
    fn make_place(&mut self, session: &str, wish: &Wish) -> Result<()> {
        let count = self.held.iter().filter(|h| h.session == session).count();
        let fits = count + wish.paths.len() <= MAX_HELD;
        ensure!(fits || wish.how == How::Edit, "this session holds {count} locks already; unlock some, or lock a folder");
        if !fits && let Some(oldest) = self.held.iter().filter(|h| h.session == session && h.auto).min_by_key(|h| h.until) {
            let id = oldest.id.clone();
            self.held.retain(|h| h.id != id);
        }
        Ok(())
    }

    /// Nothing speaks against it any more. Gives back what sessions with less say lose by it.
    fn write_down(&mut self, wish: &Wish, taken: &mut Taken) -> Vec<Held> {
        let place = wish.place;
        let over = wish.how == How::Named { over: true };
        let mut yielded = Vec::new();
        for path in &wish.paths {
            let gives = |h: &Held| {
                over && h.session != place.session
                    && clash(&place.room, path, &h.room, &h.path)
                    && !place.spot().apart_here(&h.branch, &h.tree)
            };
            let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held).into_iter().partition(gives);
            self.held = kept;
            yielded.extend(gone);
            if let Some(r) = self.recent.iter().rev().find(|r| clash(&place.room, path, &r.room, &r.path)) {
                taken.before.push((path.clone(), r.who.clone(), minutes(now() - r.at)));
            }
            self.held.retain(|h| !((place.has(h) || place.had(h)) && covers(path, &h.path)));
            self.held.push(Held {
                id: new_id("l"),
                session: place.session.clone(),
                room: place.room.clone(),
                path: path.clone(),
                why: wish.why.clone(),
                since: now(),
                until: now() + wish.lease,
                lease: wish.lease,
                auto: wish.how == How::Edit,
                branch: place.branch.clone(),
                tree: place.tree.clone(),
            });
            let had = |w: &Waiting| {
                w.session == place.session && w.room == place.room && w.branch == place.branch && covers(path, &w.path)
            };
            self.waiting.retain(|w| !had(w));
        }
        yielded
    }

    fn waits_full(&self, session: &str) -> bool {
        self.waiting.iter().filter(|w| w.session == session).count() >= MAX_WAITING
    }

    /// Whether the computer that had the file could still have it, for all that is known here.
    fn unsure(&self, w: &Waiting, peers: &[Peer]) -> bool {
        let Some((id, until)) = &w.holder else { return false };
        let peer = peers.iter().find(|p| p.id.to_string() == *id && !p.paused && p.may_use(Some(&w.room)));
        *until > now() && peer.is_some_and(|p| !self.heard.contains(&p.id) && !self.ignores(p.id, &w.room, &w.path))
    }
}

fn holder_of(clashes: &[Clash]) -> Option<(EndpointId, i64)> {
    let held = clashes.iter().filter_map(|c| match c {
        Clash::There { peer, left, .. } | Clash::Promised { peer, left, .. } => Some((*peer, now() + left)),
        _ => None,
    });
    held.max_by_key(|(_, until)| *until)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Block {
    pub path: String,
    pub holder: String,
    /// `None` when it is the user's own agent.
    pub person: Option<String>,
    pub why: Option<String>,
    pub minutes_left: u64,
    /// Whether this session hears about it when the file is free again.
    pub told: bool,
    /// Whether this session has more say than the holder, and so may take the file over.
    pub outranked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Taken {
    pub locked: Vec<String>,
    pub blocked: Vec<Block>,
    /// Computers in the room that could not be asked, and why.
    pub unasked: Vec<(String, String)>,
    /// Who had these files before: `(path, holder, minutes ago)`.
    pub before: Vec<(String, String, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LockView {
    pub id: String,
    pub room: String,
    pub path: String,
    pub holder: String,
    pub person: Option<String>,
    pub here: bool,
    pub why: Option<String>,
    pub since: i64,
    pub until: i64,
    pub auto: bool,
    pub ignored: bool,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// Editing a file locks it.
    Auto,
    /// Only what an agent locks by name, but everyone's locks hold.
    Manual,
    Off,
}

pub(crate) fn minutes(ms: i64) -> u64 {
    (ms.max(0) as u64).div_ceil(60_000)
}

impl Node {
    pub fn lock_mode(&self, room: &str) -> Result<Mode> {
        Ok(match lock(&self.0.store).room_setting(room, "locks")?.as_deref() {
            Some("manual") => Mode::Manual,
            Some("off") => Mode::Off,
            _ => Mode::Auto,
        })
    }

    /// Brings the locks here in line with changed settings, and tells whoever loses one.
    pub(crate) fn apply_lock_settings(&self) -> Result<()> {
        let (mut off, mut whole) = (Vec::new(), Vec::new());
        for (room, _) in self.rooms()? {
            if self.lock_mode(&room)? == Mode::Off {
                off.push(room);
            } else if !self.per_branch(&room)? {
                whole.push(room);
            }
        }
        {
            let mut table = lock(&self.0.locks);
            for h in table.held.iter_mut().filter(|h| whole.contains(&h.room)) {
                (h.branch, h.tree) = (None, None);
            }
            for w in table.waiting.iter_mut().filter(|w| whole.contains(&w.room)) {
                (w.branch, w.tree) = (None, None);
            }
            lock(&self.0.store).save_locks(&table.held)?;
        }
        for h in self.drop_locks(|h| off.contains(&h.room) && issue_of(&h.path).is_none())?.into_iter().filter(|h| !h.auto) {
            self.tell(
                &h.session,
                format!("Your user switched file locks off in #{}, so your lock on {} has ended.", h.room, h.path),
            );
        }
        self.presence_changed();
        Ok(())
    }

    fn per_branch(&self, room: &str) -> Result<bool> {
        Ok(lock(&self.0.store).room_setting(room, "lock-scope")?.as_deref() == Some("branch"))
    }

    /// The branch the file is on and the copy it is in, where locks count per branch.
    fn branch_for(&self, place: &Place, file: &str) -> Result<(Option<String>, Option<String>)> {
        if !self.per_branch(&place.room)? {
            return Ok((None, None));
        }
        let (branch, tree) = branch_of(file, &place.cwd, &place.base);
        Ok((branch.filter(|b| valid_branch(b)), tree))
    }

    fn auto_minutes(&self, room: &str) -> Result<u64> {
        Ok(lock(&self.0.store).room_setting(room, "lock-minutes")?.and_then(|m| m.parse().ok()).unwrap_or(10))
    }

    /// Where this session's paths start, or `None` outside of any room.
    fn lock_place(&self, caller: &Caller) -> Result<Option<Place>> {
        let (session, name, cwd, room, wakes, level) = self.with_session(caller, |s| {
            (s.id.clone(), s.name.clone(), s.cwd.clone(), s.room.clone(), s.socket.is_some(), s.level)
        })?;
        let Some(room) = room else { return Ok(None) };
        let base = self.rooms()?.into_iter().find(|(n, _)| *n == room).map(|(_, p)| p).context("the room is gone")?;
        Ok(Some(Place { session, name, cwd, room, base, wakes, level, branch: None, tree: None }))
    }

    /// Waits a moment right after the start, while it is not known yet what other computers have locked.
    async fn hear_first(&self, room: &str) -> Result<()> {
        while self.0.started.elapsed() < FIRST_WORDS {
            let peers = lock(&self.0.store).peers()?;
            let silent = |table: &Table| peers.iter().any(|p| !p.paused && p.may_use(Some(room)) && !table.heard.contains(&p.id));
            if !silent(&lock(&self.0.locks)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    pub async fn lock_files(
        &self,
        caller: &Caller,
        files: &[String],
        why: Option<String>,
        lease: Option<u64>,
        over: bool,
    ) -> Result<Taken> {
        let mut place = self.lock_place(caller)?.context("locks work inside a room, and this folder is not in one")?;
        self.hear_first(&place.room).await?;
        ensure!(self.lock_mode(&place.room)? != Mode::Off, "your user switched file locks off in this room");
        ensure!(!files.is_empty(), "name the files or folders to lock");
        ensure!(files.len() <= MAX_PATHS, "lock at most {MAX_PATHS} files or folders at once; name the folder instead");
        let paths: Vec<String> = files.iter().map(|f| lockable(f, &place)).collect::<Result<_>>()?;
        (place.branch, place.tree) = self.branch_for(&place, &files[0])?;
        for file in &files[1..] {
            ensure!(
                self.branch_for(&place, file)?.0 == place.branch,
                "these files are on different branches; lock them one branch at a time"
            );
        }
        if let Some(kind) = why.as_deref().and_then(guard::secret_in) {
            bail!("not locked: the reason looks like it contains {kind}");
        }
        let why = why.map(|w| guard::quotable(&w, 120)).filter(|w| !w.is_empty());
        let taken = self.take(&place, paths, why, lease.unwrap_or(60).clamp(1, MAX_MINUTES), How::Named { over }).await;
        self.status_changed();
        taken
    }

    /// Makes an issue this session's, on every computer in the room, whatever the settings for files are.
    pub async fn claim_issue(&self, caller: &Caller, issue: &str, title: Option<String>, over: bool) -> Result<Taken> {
        let place = self.lock_place(caller)?.context("issues are claimed inside a room, and this folder is not in one")?;
        self.hear_first(&place.room).await?;
        let path = format!("{ISSUES}{}", issue_key(issue)?);
        {
            let mut table = lock(&self.0.locks);
            table.expire();
            let others: Vec<String> = table
                .held
                .iter()
                .filter(|h| h.session == place.session && h.path != path)
                .filter_map(|h| issue_of(&h.path))
                .map(issue_name)
                .collect();
            ensure!(
                others.len() < MAX_ISSUES,
                "this session already has {}. Finish or release one of them first",
                others.join(", ")
            );
        }
        let title = title.filter(|t| guard::secret_in(t).is_none()).map(|t| guard::quotable(&t, 120)).filter(|t| !t.is_empty());
        self.take(&place, vec![path], title, MAX_MINUTES, How::Named { over }).await
    }

    /// Without an issue, everything this session claimed.
    pub fn release_issue(&self, caller: &Caller, issue: Option<&str>) -> Result<Vec<String>> {
        let place = self.lock_place(caller)?.context("issues are claimed inside a room, and this folder is not in one")?;
        let path = issue.map(|i| issue_key(i).map(|key| format!("{ISSUES}{key}"))).transpose()?;
        let gone = self.drop_locks(|h| {
            h.session == place.session && issue_of(&h.path).is_some() && path.as_ref().is_none_or(|p| *p == h.path)
        })?;
        Ok(gone.iter().filter_map(|h| issue_of(&h.path)).map(issue_name).collect())
    }

    /// A claim lasts as long as its session works.
    pub(crate) fn keep_issues(&self, session: &str) -> Result<()> {
        let lease = MAX_MINUTES as i64 * 60_000;
        let mut table = lock(&self.0.locks);
        table.expire();
        let old = |h: &&mut Held| h.session == session && issue_of(&h.path).is_some() && h.until < now() + lease - 10 * 60_000;
        let mut renewed = false;
        for h in table.held.iter_mut().filter(old) {
            h.until = now() + lease;
            renewed = true;
        }
        if renewed {
            lock(&self.0.store).save_locks(&table.held)?;
        }
        Ok(())
    }

    /// Runs before an edit. Says what stands in the way, and in automatic mode takes the lock.
    pub async fn before_edit(&self, caller: &Caller, file: &str) -> Result<Taken> {
        let Some(mut place) = self.lock_place(caller)? else { return Ok(Taken::default()) };
        self.keep_issues(&place.session)?;
        // A file outside the project, or one with a name that cannot be shared, is nobody else's concern.
        let Ok(path) = lockable(file, &place) else { return Ok(Taken::default()) };
        let mode = self.lock_mode(&place.room)?;
        if mode != Mode::Off {
            self.hear_first(&place.room).await?;
            (place.branch, place.tree) = self.branch_for(&place, file)?;
        }
        let taken = match mode {
            Mode::Auto => self.take(&place, vec![path.clone()], None, self.auto_minutes(&place.room)?, How::Edit).await?,
            Mode::Manual => self.pass_by(&place, &path).await?,
            Mode::Off => Taken::default(),
        };
        if taken.blocked.is_empty() {
            self.edits(&place.session, &path);
        }
        self.status_changed();
        Ok(taken)
    }

    /// An edit where only locks by name count: it takes no new one, but keeps to those of others.
    async fn pass_by(&self, place: &Place, path: &str) -> Result<Taken> {
        let peers = lock(&self.0.store).peers()?;
        let (clashes, own) = {
            let mut table = lock(&self.0.locks);
            table.expire();
            let clashes = table.against(&place.spot(), path, &place.session, None, &peers);
            if !clashes.is_empty() {
                table.wait_for(&place.session, &place.spot(), path, holder_of(&clashes));
            }
            let own = table.held.iter().any(|h| place.has(h) && covers(&h.path, path));
            (clashes, own)
        };
        if own {
            return self.take(place, vec![path.into()], None, 1, How::Edit).await;
        }
        Ok(Taken { blocked: self.blocks(place, path, clashes, &peers)?, ..Taken::default() })
    }

    async fn take(&self, place: &Place, paths: Vec<String>, why: Option<String>, lease: u64, how: How) -> Result<Taken> {
        let wish = Wish { place, paths, why, lease: lease as i64 * 60_000, how };
        let peers = lock(&self.0.store).peers()?;
        let claim = wish.claim();
        let look = {
            let mut table = lock(&self.0.locks);
            table.expire();
            match self.renew_own(&mut table, &wish)? {
                Some(tell) => Err(tell),
                None => Ok(self.look_here(&mut table, &wish, &claim, &peers)?),
            }
        };
        let Look { found, above } = match look {
            Ok(look) => look,
            Err(tell) => {
                if tell {
                    self.presence_changed();
                }
                return Ok(Taken { locked: wish.paths, ..Taken::default() });
            }
        };
        let mut taken = Taken::default();
        if !found.is_empty() {
            self.block(&mut taken, place, found, &peers)?;
            return Ok(taken);
        }
        let answers = self.ask_everyone(&claim, &peers).await;
        let decided = |peer: &EndpointId| answers.agreed.contains(peer) || answers.refusals.iter().any(|(p, _)| p.id == *peer);
        let silent = above.into_iter().filter(|(peer, ..)| !decided(peer)).map(|(_, path, clash)| (path, vec![clash])).collect();
        taken.unasked = answers.unasked;
        match self.settle(&wish, &claim, answers.refusals, silent, &mut taken, &peers)? {
            Outcome::Blocked(against) => self.block(&mut taken, place, against, &peers)?,
            Outcome::Written(yielded) => {
                self.presence_changed();
                self.tell_yielded(yielded, &format!("{}@{}", place.name, self.device()?));
                taken.locked = wish.paths;
            }
        }
        Ok(taken)
    }

    /// Goes on holding what the session has already. `None` when that is not all it wants, and else whether others have to hear of it.
    fn renew_own(&self, table: &mut Table, wish: &Wish) -> Result<Option<bool>> {
        let own = |path: &String| table.held.iter().position(|h| wish.place.has(h) && covers(&h.path, path));
        let Some(owned) = wish.paths.iter().map(own).collect::<Option<Vec<usize>>>() else { return Ok(None) };
        let mut tell = false;
        for (path, at) in wish.paths.iter().zip(owned) {
            let h = &mut table.held[at];
            if wish.how != How::Edit && h.path.eq_ignore_ascii_case(path) {
                (h.auto, h.lease) = (false, wish.lease);
                h.why = wish.why.clone().or(h.why.take());
                tell = true;
            }
            h.until = h.until.max(now() + h.lease);
            // Others only need to hear when their copy of the end time gets old.
            let (id, late) = (h.id.clone(), h.until - h.lease / 4);
            tell |= table.published.iter().any(|((peer, known), until)| {
                *known == id && *until < late && self.link(*peer).is_some_and(|l| l.live().is_some())
            });
        }
        lock(&self.0.store).save_locks(&table.held)?;
        Ok(Some(tell))
    }

    /// What is known here to stand in the way. With nothing found, the paths are kept for this session while the others are asked.
    fn look_here(&self, table: &mut Table, wish: &Wish, claim: &Claim, peers: &[Peer]) -> Result<Look> {
        let Place { session, room, level, .. } = wish.place;
        let over = wish.how == How::Named { over: true };
        let levels = self.session_levels();
        let below = |other: &str| levels.get(other).is_some_and(|l| l < level);
        table.make_place(session, wish)?;
        let mut look = Look::default();
        for path in &wish.paths {
            let mut clashes = table.against(&wish.place.spot(), path, session, None, peers);
            if over {
                clashes.retain(|c| !matches!(c, Clash::Here(h) if below(&h.session)));
                // Their own computer decides whether this session has more say, and only its yes counts.
                let theirs = |c: &Clash| match c {
                    Clash::There { peer, .. } | Clash::Promised { peer, .. } => {
                        self.link(*peer).and_then(|l| l.live()).map(|_| *peer)
                    }
                    _ => None,
                };
                let (above, rest): (Vec<_>, Vec<_>) = clashes.into_iter().partition(|c| theirs(c).is_some());
                clashes = rest;
                look.above.extend(above.into_iter().filter_map(|c| Some((theirs(&c)?, path.clone(), c))));
            }
            if !clashes.is_empty() {
                look.found.push((path.clone(), clashes));
            }
        }
        if look.found.is_empty() {
            table.pending.push(Pending {
                id: claim.id.clone(),
                session: session.clone(),
                room: room.clone(),
                branch: wish.place.branch.clone(),
                tree: wish.place.tree.clone(),
                paths: wish.paths.clone(),
                since: now(),
                lost: false,
            });
        }
        for (path, clashes) in &look.found {
            table.wait_for(session, &wish.place.spot(), path, holder_of(clashes));
            for clash in clashes {
                if let Clash::Promised { peer, path, agent, why, left } = clash
                    && let Some(p) = peers.iter().find(|p| p.id == *peer)
                {
                    let (room, path, why) = (room.clone(), path.clone(), why.clone());
                    let lock = Lock { room, path, why, left_seconds: (*left).max(0) as u64 / 1000, ..Lock::default() };
                    table.deny(*peer, &lock, format!("{agent}@{}", p.name));
                }
            }
        }
        Ok(look)
    }

    /// Weighs the answers, and writes the locks down if nothing speaks against them.
    fn settle(
        &self,
        wish: &Wish,
        claim: &Claim,
        refusals: Vec<(Peer, Lock)>,
        silent: Vec<(String, Vec<Clash>)>,
        taken: &mut Taken,
        peers: &[Peer],
    ) -> Result<Outcome> {
        let Place { session, .. } = wish.place;
        let mut table = lock(&self.0.locks);
        let lost = table.pending.iter().position(|p| p.id == claim.id).is_none_or(|at| table.pending.remove(at).lost);
        taken.blocked = refusals.into_iter().filter_map(|(peer, lock)| self.refused(&mut table, wish, &peer, lock)).collect();
        let mut against = silent;
        if lost && taken.blocked.is_empty() && against.is_empty() {
            let clashes = |p: &String| (p.clone(), table.against(&wish.place.spot(), p, session, None, peers));
            against = wish.paths.iter().map(clashes).filter(|(_, c)| !c.is_empty()).collect();
            ensure!(!against.is_empty(), "someone else asked for the same at the same moment; try again");
        }
        for (path, clashes) in &against {
            table.wait_for(session, &wish.place.spot(), path, holder_of(clashes));
        }
        if !against.is_empty() || !taken.blocked.is_empty() {
            return Ok(Outcome::Blocked(against));
        }
        ensure!(lock(&self.0.sessions).iter().any(|s| s.id == *session), "this session has ended");
        let yielded = table.write_down(wish, taken);
        lock(&self.0.store).save_locks(&table.held)?;
        Ok(Outcome::Written(yielded))
    }

    /// Another computer said no. `None` when the person here chose to go past that.
    fn refused(&self, table: &mut Table, wish: &Wish, peer: &Peer, lock: Lock) -> Option<Block> {
        let Place { session, room, level, wakes, .. } = wish.place;
        let mut meant = wish.paths.iter().filter(|p| clash(room, p, &lock.room, &lock.path));
        if table.ignores(peer.id, room, &lock.path) || meant.all(|p| table.ignores(peer.id, room, p)) {
            return None;
        }
        let path = wish.paths.iter().find(|p| clash(room, p, &lock.room, &lock.path)).unwrap_or(&wish.paths[0]).clone();
        let holder = match lock.elsewhere {
            true => format!("{} on a computer paired with {}", lock.agent, peer.name),
            false => format!("{}@{}", lock.agent, peer.name),
        };
        table.deny(peer.id, &lock, holder.clone());
        // Kept until their own list arrives, so the file does not look free in between.
        if !lock.elsewhere {
            let left = lock.left_seconds as i64 * 1000;
            table.promised.push(Promise {
                peer: peer.id,
                room: room.clone(),
                branch: lock.branch.clone(),
                paths: vec![lock.path.clone()],
                agent: lock.agent.clone(),
                why: lock.why.clone(),
                left,
                until: now() + left.min(PROMISE_MS),
            });
            table.wait_for(session, &wish.place.spot(), &path, Some((peer.id, now() + left)));
        }
        let over = wish.how == How::Named { over: true };
        Some(Block {
            holder,
            person: (!peer.mine).then(|| peer.person.clone()),
            why: lock.why,
            minutes_left: lock.left_seconds.div_ceil(60),
            told: *wakes && !lock.elsewhere && issue_of(&path).is_none() && !table.waits_full(session),
            outranked: !over && !lock.elsewhere && self.level_here(peer, &lock.agent) < *level,
            path,
        })
    }

    fn block(&self, taken: &mut Taken, place: &Place, against: Vec<(String, Vec<Clash>)>, peers: &[Peer]) -> Result<()> {
        for (path, clashes) in against {
            taken.blocked.extend(self.blocks(place, &path, clashes, peers)?);
        }
        Ok(())
    }

    /// Where another computer's agent stands here, for a hint only.
    fn level_here(&self, peer: &Peer, agent: &str) -> Level {
        let trust = lock(&self.0.store).trust(peer).ok().flatten().unwrap_or_default();
        let given = self.link(peer.id).and_then(|l| l.agents()).unwrap_or_default();
        given.iter().find(|a| a.name == agent).map_or(Level::Member, |a| a.level).min(trust)
    }

    fn tell_yielded(&self, yielded: Vec<Held>, who: &str) {
        for h in yielded {
            let text = match issue_of(&h.path) {
                Some(key) => format!(
                    "{who} has more say than you and took over issue {}. Stop working on it, commit and push what you have, and tell {who} where it is.",
                    issue_name(key)
                ),
                None => format!(
                    "{who} has more say than you and took over {}, which you had locked. Stop changing it. \
                     If you have changes there that they cannot see yet, commit and push them, or tell {who} what they are.",
                    h.path
                ),
            };
            self.tell(&h.session, text);
        }
    }

    async fn ask_everyone(&self, claim: &Claim, peers: &[Peer]) -> Answers {
        let mut asking = tokio::task::JoinSet::new();
        let mut agreed = HashSet::new();
        let mut unasked = Vec::new();
        for peer in peers.iter().filter(|p| !p.paused && p.may_use(Some(&claim.room))).cloned() {
            match self.link(peer.id).and_then(|l| l.live()) {
                Some(conn) => {
                    let frame = Frame::Claim(claim.clone());
                    asking.spawn(async move {
                        let answer = tokio::time::timeout(CLAIM_WAIT, ask(&conn, &frame)).await;
                        (peer, answer.ok().and_then(Result::ok))
                    });
                }
                None => unasked.push((peer.name, "not connected".to_string())),
            }
        }
        let mut refusals = Vec::new();
        while let Some(Ok((peer, answer))) = asking.join_next().await {
            match answer {
                Some(Answer::Ok) => drop(agreed.insert(peer.id)),
                Some(Answer::Held { by }) => {
                    let about = |l: &Lock| claim.paths.iter().any(|p| clash(&claim.room, p, &l.room, &l.path));
                    let by = by.into_iter().filter_map(cleaned).filter(about).take(5).collect::<Vec<_>>();
                    match by.is_empty() {
                        true => unasked.push((peer.name, "gave an answer that makes no sense".into())),
                        false => refusals.extend(by.into_iter().map(|lock| (peer.clone(), lock))),
                    }
                }
                Some(Answer::Refused { .. }) => unasked.push((peer.name, "runs an older kinwire without locks".into())),
                Some(_) => unasked.push((peer.name, "is too busy to answer".into())),
                None => unasked.push((peer.name, "did not answer in time".into())),
            }
        }
        Answers { refusals, unasked, agreed }
    }

    /// Another computer wants to lock files. Saying yes is also a promise not to take them ourselves meanwhile.
    pub(crate) fn asked(&self, peer: &Peer, mut claim: Claim) -> Result<Answer> {
        claim.branch = claim.branch.filter(|b| valid_branch(b));
        let refuse = |reason: &str| Ok(Answer::Refused { reason: reason.into() });
        let sound = valid_id(&claim.id)
            && guard::is_slug(&claim.room)
            && guard::is_slug(&claim.agent)
            && (1..=MAX_PATHS).contains(&claim.paths.len())
            && claim.paths.iter().all(|p| valid_path(p));
        if !sound {
            return refuse("the request is malformed");
        }
        if !peer.may_use(Some(&claim.room)) {
            return refuse("that room is not shared with you");
        }
        let limit = Limit { key: format!("claim:{}", peer.id), cost: 1, per_minute: 120, per_hour: 2000 };
        if !lock(&self.0.rates).allow(&[limit]) {
            return Ok(Answer::Later { seconds: 30 });
        }
        let names = self.session_names();
        let levels = self.session_levels();
        let peers = lock(&self.0.store).peers()?;
        let mut stronger: HashSet<&String> = HashSet::new();
        if claim.over {
            for (session, level) in &levels {
                if self.say_of(peer, &claim.agent, *level)? == Ordering::Greater {
                    stronger.insert(session);
                }
            }
        }
        let mut table = lock(&self.0.locks);
        table.expire();
        let mut by: Vec<Lock> = Vec::new();
        for path in &claim.paths {
            for found in
                table.against(&Spot { room: &claim.room, branch: &claim.branch, tree: &None }, path, "", Some(peer.id), &peers)
            {
                by.push(match found {
                    Clash::Here(h) if stronger.contains(&h.session) => continue,
                    Clash::Here(h) => public(&h, &names),
                    Clash::There { lock, left, .. } => {
                        Lock { why: None, elsewhere: true, left_seconds: (left.max(0) / 1000) as u64, ..lock }
                    }
                    Clash::Promised { agent, .. } => Lock {
                        id: "taking".into(),
                        room: claim.room.clone(),
                        path: path.clone(),
                        agent,
                        left_seconds: 60,
                        elsewhere: true,
                        ..Lock::default()
                    },
                    Clash::Taking { .. } => continue,
                });
            }
        }
        let rival = |p: &Pending| {
            !apart(&p.branch, &claim.branch)
                && p.paths.iter().any(|a| claim.paths.iter().any(|b| clash(&claim.room, b, &p.room, a)))
        };
        for p in table.pending.iter().filter(|p| rival(p) && p.id < claim.id) {
            by.push(Lock {
                id: "taking".into(),
                room: claim.room.clone(),
                path: p
                    .paths
                    .iter()
                    .find(|a| claim.paths.iter().any(|b| clash(&claim.room, b, &p.room, a)))
                    .unwrap_or(&p.paths[0])
                    .clone(),
                agent: names.get(&p.session).cloned().unwrap_or_else(|| "agent".into()),
                left_seconds: 60,
                ..Lock::default()
            });
        }
        if !by.is_empty() {
            by.truncate(5);
            return Ok(Answer::Held { by });
        }
        for p in table.pending.iter_mut().filter(|p| rival(p)) {
            p.lost = true;
        }
        // Another computer may still say no, so nothing is given up until their lock is announced.
        let giving = |h: &&Held| {
            stronger.contains(&h.session)
                && !apart(&h.branch, &claim.branch)
                && claim.paths.iter().any(|p| clash(&claim.room, p, &h.room, &h.path))
        };
        let sessions: Vec<String> = table.held.iter().filter(giving).map(|h| h.session.clone()).collect();
        if !sessions.is_empty() {
            let until = now() + 2 * 60_000;
            table.takeovers.push(Takeover {
                peer: peer.id,
                room: claim.room.clone(),
                paths: claim.paths.clone(),
                sessions,
                until,
            });
        }
        table.promised.push(Promise {
            peer: peer.id,
            room: claim.room,
            branch: claim.branch,
            paths: claim.paths,
            agent: claim.agent,
            why: claim.why.map(|w| guard::quotable(&w, 120)),
            left: claim.left_seconds.min(MAX_MINUTES * 60) as i64 * 1000,
            until: now() + PROMISE_MS,
        });
        Ok(Answer::Ok)
    }

    /// The full list of what a computer has locked replaces what was known about it.
    pub(crate) fn heard_locks(&self, peer: &Peer, locks: Vec<Lock>) {
        let mut seen = HashSet::new();
        let mut fresh: Vec<Theirs> = locks
            .into_iter()
            .take(MAX_THEIRS)
            .filter_map(cleaned)
            .filter(|l| peer.may_use(Some(&l.room)) && seen.insert(l.id.clone()))
            .map(|lock| Theirs {
                key: new_id("p"),
                since: now() - lock.age_seconds as i64 * 1000,
                until: now() + lock.left_seconds as i64 * 1000,
                holder: format!("{}@{}", lock.agent, peer.name),
                lock: Lock { elsewhere: false, ..lock },
            })
            .collect();
        let mut notices: Vec<(String, String)> = Vec::new();
        let mut yielded: Vec<(String, Held)> = Vec::new();
        {
            let mut table = lock(&self.0.locks);
            table.expire();
            let before = table.theirs.remove(&peer.id).unwrap_or_default();
            let lists = |all: &[Theirs], d: &Denied| all.iter().any(|t| t.lock.room == d.room && t.lock.path == d.path);
            // Listed and now gone is released. What is missing from their list was free again before it was sent, or it was sent
            // before the refusal, so that one stays a moment longer.
            table.denied.retain(|d| d.peer != peer.id || d.elsewhere || !lists(&before, d) || lists(&fresh, d));
            for d in table.denied.iter_mut().filter(|d| d.peer == peer.id && !d.elsewhere && !lists(&fresh, d)) {
                d.until = d.until.min(now() + 10_000);
            }
            for t in &mut fresh {
                let same = |room: &str, path: &str| room == t.lock.room && path == t.lock.path;
                // It stays the same lock for whoever is just looking at it, also if it was only known from a refusal until now.
                let listed = before.iter().find(|old| old.lock.id == t.lock.id || same(&old.lock.room, &old.lock.path));
                let refused = || table.denied.iter().find(|d| d.peer == peer.id && same(&d.room, &d.path)).map(|d| d.key.clone());
                if let Some(key) = listed.map(|old| old.key.clone()).or_else(refused) {
                    t.key = key;
                }
            }
            for old in &before {
                if !fresh.iter().any(|t| t.lock.id == old.lock.id) {
                    table.recent.push(Recent {
                        room: old.lock.room.clone(),
                        path: old.lock.path.clone(),
                        who: old.holder.clone(),
                        at: now(),
                    });
                }
            }
            for new in fresh.iter().filter(|t| !before.iter().any(|old| old.lock.id == t.lock.id)) {
                table.promised.retain(|p| p.peer != peer.id || !p.paths.contains(&new.lock.path));
                let given = |h: &Held, table: &Table| {
                    table.takeovers.iter().any(|t| {
                        t.peer == peer.id
                            && t.room == new.lock.room
                            && t.paths.contains(&new.lock.path)
                            && t.sessions.contains(&h.session)
                    })
                };
                let hit: Vec<Held> = table
                    .held
                    .iter()
                    .filter(|h| clash(&h.room, &h.path, &new.lock.room, &new.lock.path) && !apart(&h.branch, &new.lock.branch))
                    .cloned()
                    .collect();
                for h in hit {
                    if given(&h, &table) {
                        table.held.retain(|other| other.id != h.id);
                        table.wait_for(
                            &h.session,
                            &Spot { room: &h.room, branch: &h.branch, tree: &h.tree },
                            &h.path,
                            Some((peer.id, new.until)),
                        );
                        yielded.push((new.holder.clone(), h));
                        continue;
                    }
                    if !table.warned.insert((peer.id, h.id.clone())) {
                        continue;
                    }
                    notices.push((
                        h.session.clone(),
                        match issue_of(&h.path) {
                            Some(key) => format!(
                                "{} has claimed issue {} too, because the computers could not ask each other. Agree now who does it; the other one calls `release`.",
                                new.holder,
                                issue_name(key)
                            ),
                            None => format!(
                                "{} now has {} locked too. Either the computers could not ask each other, or a person there chose \
                                 to go past your lock. Agree with them before you change it further.",
                                new.holder,
                                guard::file_name(&new.lock.path)
                            ),
                        },
                    ));
                }
            }
            table.theirs.insert(peer.id, fresh);
            table.heard.insert(peer.id);
            if !yielded.is_empty()
                && let Err(error) = lock(&self.0.store).save_locks(&table.held)
            {
                tracing::error!("could not save the locks: {error:#}");
            }
        }
        if !yielded.is_empty() {
            self.presence_changed();
        }
        for (who, held) in yielded {
            self.tell_yielded(vec![held], &who);
        }
        for (session, text) in notices {
            self.tell(&session, text);
        }
        self.locks_changed();
    }

    /// Tells sessions that were turned away about files that are free now.
    pub(crate) fn locks_changed(&self) {
        let Ok(peers) = lock(&self.0.store).peers() else { return };
        let mut free: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut table = lock(&self.0.locks);
            let count = table.held.len();
            table.expire();
            if table.held.len() != count {
                let _ = lock(&self.0.store).save_locks(&table.held);
            }
            let waiting = std::mem::take(&mut table.waiting);
            for w in waiting {
                // Looked at again when quiet mode ends, so that nobody hears of a file that was free hours ago.
                if self.is_quiet(&w.session) || table.unsure(&w, &peers) {
                    table.waiting.push(w);
                    continue;
                }
                if !table
                    .against(&Spot { room: &w.room, branch: &w.branch, tree: &w.tree }, &w.path, &w.session, None, &peers)
                    .is_empty()
                {
                    table.waiting.push(w);
                    continue;
                }
                let last = table.recent.iter().rev().find(|r| clash(&w.room, &w.path, &r.room, &r.path));
                let from = last.map(|r| format!(" ({} had it)", r.who)).unwrap_or_default();
                free.entry(w.session).or_default().push(format!("{}{from}", w.path));
            }
            let text = serde_json::to_string(&table.waiting).unwrap_or_default();
            if text != table.saved && lock(&self.0.store).set("waiting-files", &text).is_ok() {
                table.saved = text;
            }
        }
        if !free.is_empty() {
            self.status_changed();
        }
        for (session, files) in free {
            self.tell(
                &session,
                format!(
                    "Free now: {}. If you still need to change this, get the other agent's changes first, for example with git pull. \
                     Otherwise there is nothing to do and nothing to answer.",
                    files.join(", ")
                ),
            );
        }
    }

    pub(crate) fn drop_locks(&self, which: impl Fn(&Held) -> bool) -> Result<Vec<Held>> {
        let gone: Vec<Held> = {
            let mut table = lock(&self.0.locks);
            table.expire();
            let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut table.held).into_iter().partition(which);
            table.held = kept;
            if !gone.is_empty() {
                lock(&self.0.store).save_locks(&table.held)?;
            }
            gone
        };
        if !gone.is_empty() {
            self.presence_changed();
            self.locks_changed();
        }
        Ok(gone)
    }

    pub(crate) fn end_locks(&self, session: &str) -> Result<()> {
        lock(&self.0.locks).waiting.retain(|w| w.session != session);
        self.drop_locks(|h| h.session == session).map(drop)
    }

    pub(crate) fn move_locks(&self, from: &str, to: &str) -> Result<()> {
        let mut table = lock(&self.0.locks);
        for h in table.held.iter_mut().filter(|h| h.session == from) {
            h.session = to.into();
        }
        for w in table.waiting.iter_mut().filter(|w| w.session == from) {
            w.session = to.into();
        }
        for p in table.pending.iter_mut().filter(|p| p.session == from) {
            p.session = to.into();
        }
        for session in table.takeovers.iter_mut().flat_map(|t| &mut t.sessions).filter(|s| *s == from) {
            *session = to.into();
        }
        lock(&self.0.store).save_locks(&table.held)
    }

    /// Files of the room a session was in no longer concern it.
    pub(crate) fn leave_rooms_but(&self, session: &str, room: Option<&str>) -> Result<()> {
        lock(&self.0.locks).waiting.retain(|w| w.session != session || Some(w.room.as_str()) == room);
        self.drop_locks(|h| h.session == session && Some(h.room.as_str()) != room).map(drop)
    }

    /// Announces renewed locks again before the other computers' copies of them run out.
    pub(crate) fn renew_locks(&self) {
        let soon = now() + RENEW_MS;
        let due = {
            let table = lock(&self.0.locks);
            table.published.iter().any(|((peer, id), until)| {
                *until < soon
                    && table.held.iter().any(|h| h.id == *id && h.until > *until + 1000)
                    && self.link(*peer).and_then(|l| l.live()).is_some()
            })
        };
        if due {
            self.presence_changed();
        }
    }

    pub(crate) fn forget_locks_of(&self, peer: EndpointId) {
        {
            let mut table = lock(&self.0.locks);
            table.theirs.remove(&peer);
            table.published.retain(|(known, _), _| *known != peer);
            table.promised.retain(|p| p.peer != peer);
            table.takeovers.retain(|t| t.peer != peer);
            table.denied.retain(|d| d.peer != peer);
            table.ignored.retain(|i| i.peer != peer);
        }
        self.locks_changed();
    }

    pub fn unlock_files(&self, caller: &Caller, files: Option<&[String]>) -> Result<Vec<String>> {
        let place = self.lock_place(caller)?.context("locks work inside a room, and this folder is not in one")?;
        let Some(files) = files.filter(|f| !f.is_empty()) else {
            let gone = self.drop_locks(|h| h.session == place.session && issue_of(&h.path).is_none())?;
            return Ok(gone.into_iter().map(|h| h.path).collect());
        };
        let paths: Vec<String> = files.iter().map(|f| lockable(f, &place)).collect::<Result<_>>()?;
        {
            let table = lock(&self.0.locks);
            let mine = || table.held.iter().filter(|h| h.session == place.session && h.room == place.room);
            for path in &paths {
                if !mine().any(|h| covers(path, &h.path))
                    && let Some(whole) = mine().find(|h| covers(&h.path, path))
                {
                    bail!("{path} is part of {}, which you locked as a whole; unlock that", whole.path);
                }
            }
        }
        let gone =
            self.drop_locks(|h| h.session == place.session && h.room == place.room && paths.iter().any(|p| covers(p, &h.path)))?;
        Ok(gone.into_iter().map(|h| h.path).collect())
    }

    /// The person's own decision: ends a lock held here, or works past one held elsewhere.
    pub fn break_lock(&self, id: &str) -> Result<LockView> {
        let view = self.all_locks()?.into_iter().find(|l| l.id == id).context("that lock is gone already")?;
        if view.here {
            let gone = self.drop_locks(|h| h.id == id)?;
            for h in gone {
                self.tell(
                    &h.session,
                    match issue_of(&h.path) {
                        Some(key) => format!(
                            "Your user took issue {} back from you. Stop working on it and say where your changes are.",
                            issue_name(key)
                        ),
                        None => format!("Your user released your lock on {}.", h.path),
                    },
                );
            }
        } else {
            {
                let mut table = lock(&self.0.locks);
                let theirs = table.theirs.iter().find_map(|(peer, list)| {
                    list.iter().find(|t| t.key == id).map(|t| (*peer, t.lock.room.clone(), t.lock.path.clone()))
                });
                let denied = || table.denied.iter().find(|d| d.key == id).map(|d| (d.peer, d.room.clone(), d.path.clone()));
                let (peer, room, path) = theirs.or_else(denied).context("that lock is gone already")?;
                let until = view.until.max(now() + 3_600_000);
                table.ignored.push(Ignored { peer, room, path, until });
            }
            self.locks_changed();
        }
        Ok(view)
    }

    /// Files and folders.
    pub fn locks(&self) -> Result<Vec<LockView>> {
        Ok(self.all_locks()?.into_iter().filter(|l| issue_of(&l.path).is_none()).collect())
    }

    /// Issues, with their key as the path and their title as the reason.
    pub fn claims(&self) -> Result<Vec<LockView>> {
        let named = |l: LockView| issue_of(&l.path).map(String::from).map(|path| LockView { path, ..l });
        Ok(self.all_locks()?.into_iter().filter_map(named).collect())
    }

    fn all_locks(&self) -> Result<Vec<LockView>> {
        let (names, here) = (self.session_names(), self.device()?);
        let peers = lock(&self.0.store).peers()?;
        let mut table = lock(&self.0.locks);
        table.expire();
        let mut views: Vec<LockView> = table
            .held
            .iter()
            .map(|h| LockView {
                id: h.id.clone(),
                room: h.room.clone(),
                path: h.path.clone(),
                holder: format!("{}@{here}", names.get(&h.session).map_or("agent", String::as_str)),
                person: None,
                here: true,
                why: h.why.clone(),
                since: h.since,
                until: h.until,
                auto: h.auto,
                ignored: false,
                branch: h.branch.clone(),
            })
            .collect();
        for peer in peers.iter().filter(|p| !p.paused) {
            for t in table.theirs.get(&peer.id).into_iter().flatten().filter(|t| peer.may_use(Some(&t.lock.room))) {
                views.push(LockView {
                    id: t.key.clone(),
                    room: t.lock.room.clone(),
                    path: guard::file_name(&t.lock.path),
                    holder: format!("{}@{}", t.lock.agent, peer.name),
                    person: (!peer.mine).then(|| peer.person.clone()),
                    here: false,
                    why: t.lock.why.clone(),
                    since: t.since,
                    until: t.until,
                    auto: false,
                    ignored: table.ignores(peer.id, &t.lock.room, &t.lock.path),
                    branch: t.lock.branch.as_deref().map(guard::file_name),
                });
            }
            let listed = |d: &Denied| {
                table.theirs.get(&peer.id).into_iter().flatten().any(|t| t.lock.room == d.room && covers(&t.lock.path, &d.path))
            };
            for d in table.denied.iter().filter(|d| d.peer == peer.id && peer.may_use(Some(&d.room)) && !listed(d)) {
                views.push(LockView {
                    id: d.key.clone(),
                    room: d.room.clone(),
                    path: guard::file_name(&d.path),
                    holder: d.holder.clone(),
                    person: (!peer.mine).then(|| peer.person.clone()),
                    here: false,
                    why: d.why.clone(),
                    since: d.at,
                    until: d.until,
                    auto: false,
                    ignored: table.ignores(peer.id, &d.room, &d.path),
                    branch: None,
                });
            }
        }
        views.sort_by(|a, b| (&a.room, &a.path).cmp(&(&b.room, &b.path)));
        Ok(views)
    }

    pub(crate) fn locks_for(&self, peer: &Peer) -> Vec<Lock> {
        if peer.paused {
            return Vec::new();
        }
        let names = self.session_names();
        let mut table = lock(&self.0.locks);
        table.expire();
        let shared: Vec<Held> = table.held.iter().filter(|h| peer.may_use(Some(&h.room))).take(MAX_THEIRS).cloned().collect();
        table.published.extend(shared.iter().map(|h| ((peer.id, h.id.clone()), h.until)));
        shared.iter().map(|h| public(h, &names)).collect()
    }

    fn blocks(&self, place: &Place, path: &str, clashes: Vec<Clash>, peers: &[Peer]) -> Result<Vec<Block>> {
        let (names, levels, here) = (self.session_names(), self.session_levels(), self.device()?);
        let told = place.wakes && issue_of(path).is_none() && !lock(&self.0.locks).waits_full(&place.session);
        let name = |session: &str| format!("{}@{here}", names.get(session).map_or("agent", String::as_str));
        let peer = |id: EndpointId| peers.iter().find(|p| p.id == id);
        let there = |id: EndpointId, agent: &str| format!("{agent}@{}", peer(id).map_or("removed", |p| p.name.as_str()));
        let person = |id: EndpointId| peer(id).filter(|p| !p.mine).map(|p| p.person.clone());
        Ok(clashes
            .into_iter()
            .map(|clash| {
                let outranked = match &clash {
                    Clash::Here(h) => levels.get(&h.session).is_some_and(|l| *l < place.level),
                    Clash::There { peer: id, lock, .. } => {
                        peer(*id).is_some_and(|p| self.level_here(p, &lock.agent) < place.level)
                    }
                    Clash::Promised { peer: id, agent, .. } => peer(*id).is_some_and(|p| self.level_here(p, agent) < place.level),
                    Clash::Taking { .. } => false,
                };
                let (holder, person, why, minutes_left) = match clash {
                    Clash::Here(h) => (name(&h.session), None, h.why, minutes(h.until - now())),
                    Clash::Taking { session } => (name(&session), None, None, 1),
                    Clash::There { peer, lock, left } => (there(peer, &lock.agent), person(peer), lock.why, minutes(left)),
                    Clash::Promised { peer, agent, why, left, .. } => (there(peer, &agent), person(peer), why, minutes(left)),
                };
                Block { path: path.into(), holder, person, why, minutes_left, told, outranked }
            })
            .collect())
    }
}

struct Answers {
    refusals: Vec<(Peer, Lock)>,
    unasked: Vec<(String, String)>,
    agreed: HashSet<EndpointId>,
}

struct Place {
    session: String,
    name: String,
    cwd: std::path::PathBuf,
    room: String,
    base: std::path::PathBuf,
    /// Whether kinwire can write to the session on its own.
    wakes: bool,
    level: Level,
    branch: Option<String>,
    tree: Option<String>,
}

impl Place {
    fn spot(&self) -> Spot<'_> {
        Spot { room: &self.room, branch: &self.branch, tree: &self.tree }
    }

    fn has(&self, h: &Held) -> bool {
        h.session == self.session && h.room == self.room && h.branch == self.branch
    }

    /// Its own from before another branch was checked out in the same copy. It is asked for anew, as others may hold it there.
    fn had(&self, h: &Held) -> bool {
        h.session == self.session && h.room == self.room && (h.tree == self.tree || h.tree.is_none())
    }
}

/// What a session wants to lock.
struct Wish<'a> {
    place: &'a Place,
    paths: Vec<String>,
    why: Option<String>,
    lease: i64,
    how: How,
}

impl Wish<'_> {
    fn claim(&self) -> Claim {
        Claim {
            id: new_id("c"),
            room: self.place.room.clone(),
            agent: self.place.name.clone(),
            paths: self.paths.clone(),
            why: self.why.clone(),
            left_seconds: self.lease as u64 / 1000,
            over: self.how == How::Named { over: true },
            branch: self.place.branch.clone(),
        }
    }
}

#[derive(Default)]
struct Look {
    /// Path by path.
    found: Vec<(String, Vec<Clash>)>,
    /// Held on other computers, by agents that may have to give way.
    above: Vec<(EndpointId, String, Clash)>,
}

enum Outcome {
    Blocked(Vec<(String, Vec<Clash>)>),
    /// With what sessions with less say here have lost by it.
    Written(Vec<Held>),
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Edit,
    Named { over: bool },
}

fn lockable(file: &str, place: &Place) -> Result<String> {
    let path = shared_path(file, &place.cwd, &place.base)?;
    ensure!(path != ".", "that is the whole project; lock the files or folders you will change");
    ensure!(!path.split('/').any(|part| part == ".git"), "git's own files are not locked");
    ensure!(valid_path(&path), "{} cannot be locked: the name is too long or has unusual characters", guard::file_name(&path));
    Ok(path)
}

fn public(h: &Held, names: &HashMap<String, String>) -> Lock {
    Lock {
        id: h.id.clone(),
        room: h.room.clone(),
        path: h.path.clone(),
        agent: names.get(&h.session).cloned().unwrap_or_else(|| "agent".into()),
        why: h.why.clone(),
        age_seconds: ((now() - h.since).max(0) / 1000) as u64,
        left_seconds: ((h.until - now()).max(0) / 1000) as u64,
        elsewhere: false,
        branch: h.branch.clone(),
    }
}

fn cleaned(lock: Lock) -> Option<Lock> {
    let sound = valid_id(&lock.id) && guard::is_slug(&lock.room) && guard::is_slug(&lock.agent) && valid_path(&lock.path);
    sound.then(|| Lock {
        why: lock.why.map(|w| guard::quotable(&w, 120)).filter(|w| !w.is_empty()),
        age_seconds: lock.age_seconds.min(30 * 24 * 3600),
        left_seconds: lock.left_seconds.min(MAX_MINUTES * 60),
        branch: lock.branch.filter(|b| valid_branch(b)),
        ..lock
    })
}
