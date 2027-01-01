use crate::credit::CreditView;
use crate::deliver::{self, Sender};
use crate::guard::{self, Limit, Rates};
use crate::home::Home;
use crate::jobs::{Helper, JobView};
use crate::locks::{LockView, Table};
use crate::net::{Link, Network, PeerStatus};
use crate::providers;
use crate::runs::{RunView, Runs};
use crate::store::{Forget, LOCAL, Mail, NewMail, Peer, SavedSession, Store};
use crate::wire::{
    Agent, Answer, CONTACT, Credit, Envelope, HUMAN, Invite, Level, MAX_TEXT, Status, Turn, new_id, now, system, valid_id,
};
use anyhow::{Context, Result, bail, ensure};
use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointId};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, broadcast};

const PACE: Duration = Duration::from_millis(1500);
/// How much one other person's computer may put in front of agents here.
const BYTES_PER_MINUTE: usize = 256 * 1024;
const BYTES_PER_HOUR: usize = 1024 * 1024;
const MAX_WAITING: usize = 200;
const MAX_BATCH: usize = 128 * 1024;
const MAX_FILES: usize = 20;
const MAX_NOTICES: usize = 60;
/// How many of an agent's last steps are kept.
const MAX_STEPS: usize = 12;
/// A turn that has shown no sign for this long has probably ended.
const NO_SIGN_MS: i64 = 30 * 60_000;
/// Before the time at which the quiet mode that holds a message ends.
pub const QUIET_NOTE: &str = "quiet until ";
const SEND_WAIT: Duration = Duration::from_secs(4);

#[derive(Clone)]
pub struct Node(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub store: Mutex<Store>,
    pub endpoint: Endpoint,
    pub sessions: Mutex<Vec<Session>>,
    pub links: Mutex<HashMap<EndpointId, Arc<Link>>>,
    pub invites: Mutex<Vec<Invite>>,
    /// The cluster that computers join which use this invite.
    pub joins: Mutex<Vec<([u8; 16], String)>>,
    pub pairing: Mutex<Vec<Connection>>,
    /// The computer that used an invite from here last, and when.
    pub last_paired: Mutex<Option<(String, i64)>>,
    pub rates: Mutex<Rates>,
    /// Take this one before `sessions` or `store`, never after.
    pub locks: Mutex<Table>,
    pub started: std::time::Instant,
    /// Likewise, and never together with `locks`.
    pub runs: Mutex<Runs>,
    /// By session here, and by computer and name for others. Nothing else is locked while this is.
    pub steps: Mutex<HashMap<String, Vec<Step>>>,
    /// Nor while this is.
    pub spending: Mutex<crate::usage::Spending>,
    /// Likewise.
    pub gauge: Mutex<crate::machine::Gauge>,
    /// When the window of this computer last asked for work, and when something last worked here.
    pub awake: Mutex<(i64, i64)>,
    /// What the others were told last about taking work.
    pub helped: Mutex<(String, bool, bool)>,
    /// The coding agents here, and when they were looked for.
    pub has: Mutex<Option<(std::time::Instant, Vec<String>)>>,
    /// Where the agent works that answers for this computer.
    pub contact_folder: PathBuf,
    /// Quiet mode was changed, so its end has to be looked up again.
    pub quiet_set: Notify,
    pub outcomes: broadcast::Sender<Outcome>,
}

#[derive(Debug, Clone)]
pub(crate) struct Outcome {
    pub id: String,
    pub peer: EndpointId,
    pub answer: Answer,
}

pub(crate) struct Session {
    pub id: String,
    pub earlier_ids: Vec<String>,
    pub name: String,
    pub earlier_names: Vec<String>,
    pub room: Option<String>,
    pub cwd: PathBuf,
    pub socket: Option<PathBuf>,
    pub pid: Option<i32>,
    /// Which coding agent it is, as `providers` names it. Empty where nothing said so.
    pub program: String,
    pub working_on: Option<String>,
    pub files: Vec<String>,
    pub level: Level,
    pub turn: Turn,
    /// The last sign of life from its hooks.
    pub sign: i64,
    /// What it says it waits for, and since when.
    pub waits_for: Option<(String, i64)>,
    pub last_file: Option<String>,
    /// Where Claude Code writes the conversation down.
    pub transcript: Option<PathBuf>,
    /// As it was last worked out, and since when it has been so.
    pub status: (Status, i64),
    /// Kinwire's own news for this session, such as a file that is free again.
    pub notices: Vec<String>,
    pub wake: Arc<Notify>,
}

impl Session {
    /// Nothing of what it did in one room is for the next one.
    fn forget_work(&mut self) {
        (self.working_on, self.waits_for, self.last_file) = (None, None, None);
        self.status = (Status::default(), now());
        self.files.clear();
    }

    /// Runs in an agent that has hooks of its own instead of an inbox, so messages come when a turn begins or ends.
    pub(crate) fn hooked(&self) -> bool {
        self.pid.is_some() && providers::find(&self.program).is_some_and(|p| p.hooked())
    }

    /// Whether anything told to it arrives without it asking.
    pub(crate) fn hears(&self) -> bool {
        self.socket.is_some() || self.hooked()
    }

    fn answers_to(&self, name: &str) -> bool {
        self.name == name || self.earlier_names.iter().any(|n| n == name)
    }

    fn saved(&self) -> SavedSession {
        SavedSession {
            id: self.id.clone(),
            name: self.name.clone(),
            cwd: self.cwd.clone(),
            socket: self.socket.clone(),
            pid: self.pid,
            program: self.program.clone(),
        }
    }

    fn public(&self, quiet: bool) -> Agent {
        Agent {
            name: self.name.clone(),
            room: self.room.clone(),
            working_on: self.working_on.clone(),
            files: self.files.clone(),
            level: self.level,
            quiet,
            status: Status { age_seconds: ((now() - self.status.1).max(0) / 1000) as u64, ..self.status.0.clone() },
            program: self.program.clone(),
        }
    }
}

/// Something an agent did or waited for, and since when.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Step {
    pub at: i64,
    pub state: String,
    pub doing: Option<String>,
    pub waits_for: Option<String>,
}

/// How a request proves which session it belongs to.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Caller {
    pub session: String,
    pub pid: Option<i32>,
    pub cwd: PathBuf,
    pub socket: Option<PathBuf>,
    #[serde(default)]
    pub program: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Me {
    pub name: String,
    pub device: String,
    pub room: Option<String>,
    pub wakes: bool,
    pub level: Level,
    /// Until when messages wait, or 0.
    pub quiet_until: i64,
    /// How locks work in its room: auto, manual or off.
    #[serde(default)]
    pub locks: String,
    #[serde(default)]
    pub working_on: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Seen {
    /// What it did lately, oldest first, as far as this computer saw it. Only for the overview.
    #[serde(default)]
    pub steps: Vec<Step>,
    pub address: String,
    /// `None` when it is the user's own.
    pub person: Option<String>,
    /// `agent.level` is the say it has here, after what the person allowed its computer.
    pub agent: Agent,
    /// What the agent itself calls this session, for those on this computer. Only for the overview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Who {
    pub me: Me,
    pub agents: Vec<Seen>,
    pub away: Vec<String>,
    /// In this session's room.
    pub locks: Vec<LockView>,
    /// The issues agents in this room are on.
    #[serde(default)]
    pub claims: Vec<LockView>,
    /// What this computer runs.
    #[serde(default)]
    pub system: String,
    /// What the other computers run, where they said so.
    #[serde(default)]
    pub systems: Vec<(String, String)>,
    /// Where people can be written to, with the name of anyone but the user.
    pub people: Vec<(String, Option<String>)>,
    /// Computers of the user that take tasks.
    #[serde(default)]
    pub helpers: Vec<Helper>,
    /// What this session has handed out.
    #[serde(default)]
    pub jobs: Vec<JobView>,
    /// The coding agents on this computer that take tasks.
    #[serde(default)]
    pub has: Vec<String>,
    /// Computers of the user that have an agent to answer for them, and which one.
    #[serde(default)]
    pub contacts: Vec<(String, String)>,
    /// Computers of the user that are given work under one name.
    #[serde(default)]
    pub clusters: Vec<crate::clusters::Cluster>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub to: String,
    pub result: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Letter {
    pub seq: i64,
    pub id: String,
    pub from: String,
    pub person: Option<String>,
    pub to: String,
    pub room: Option<String>,
    pub reply_to: Option<String>,
    pub text: String,
    pub sent_at: i64,
    pub state: String,
    pub note: String,
    pub incoming: bool,
    /// The name of the person who typed it, if one did.
    pub human: Option<String>,
    pub to_human: bool,
    /// Where to write to the other end of this message; empty when it can no longer be reached.
    pub answer_to: String,
    pub urgent: bool,
    pub read_at: i64,
    pub readers: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub locks: String,
    pub lock_minutes: u64,
    /// What sessions here start with.
    pub level: Level,
    pub coauthor: String,
    pub coauthor_hours: u64,
    pub network: String,
    pub credit: Option<Credit>,
    pub lock_scope: String,
    pub receipts: bool,
    pub keep_days: u64,
    /// For the whole computer, or 0.
    pub quiet_until: i64,
    /// What the overview is narrowed to. Nothing is everything.
    #[serde(default)]
    pub show_rooms: Vec<String>,
    /// `off`, `hit`, `near`, or a percentage. Older sessions leave this empty, which is off.
    #[serde(default)]
    pub account_switch: String,
    /// Space-separated spare accounts. Empty means every other login here. `none` means no spare.
    #[serde(default)]
    pub account_spares: String,
    /// Models to try, in order, when the current one has reached its own limit. Empty means the usual order.
    #[serde(default)]
    pub account_models: String,
    /// Whether other computers of this person can begin sessions here, as `jobs::HELPS` names it.
    #[serde(default)]
    pub help: String,
    /// After how many minutes without work this computer counts as idle.
    #[serde(default)]
    pub help_after: u64,
    /// The agent that answers for this computer, or nothing.
    #[serde(default)]
    pub contact: String,
}

/// Which agent and account `kinwire open` opens for a folder, as `providers` writes them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Opening {
    #[serde(default)]
    pub room: Option<String>,
    /// Empty for the usual account.
    #[serde(default)]
    pub preferred: String,
    /// The room chose a named account.
    #[serde(default)]
    pub named: bool,
    /// Empty for the usual account.
    #[serde(default)]
    pub login: String,
    /// `hit`, `near`, a custom amount, or `missing`, when a spare is used.
    #[serde(default)]
    pub why: Option<String>,
    /// Switching is on, the preferred account is over, and no spare can be used.
    #[serde(default)]
    pub blocked: bool,
    /// Switching is on and the preferred account is known to be at or over the threshold.
    #[serde(default)]
    pub over: bool,
    /// The model to use, when switching chose another one. Empty means keep the one that was chosen.
    #[serde(default)]
    pub model: String,
    /// The other agent does not take the model of this one.
    #[serde(default)]
    pub clear_model: bool,
}

/// Everything one screen needs to show what is going on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub device: String,
    pub person: String,
    pub fingerprint: String,
    pub agents: Vec<Seen>,
    pub peers: Vec<PeerStatus>,
    pub rooms: Vec<(String, PathBuf)>,
    pub locks: Vec<LockView>,
    #[serde(default)]
    pub claims: Vec<LockView>,
    #[serde(default)]
    pub runs: Vec<RunView>,
    #[serde(default)]
    pub jobs: Vec<JobView>,
    /// The other computers of this person, and whether they take work.
    #[serde(default)]
    pub helpers: Vec<Helper>,
    #[serde(default)]
    pub clusters: Vec<crate::clusters::Cluster>,
    /// The coding agents on this computer that take tasks. Empty from a background program that cannot do that yet.
    #[serde(default)]
    pub has: Vec<String>,
    /// How new the background program is, as `SPEAKS` counts it.
    #[serde(default)]
    pub speaks: u32,
    /// Something waits for the agent that answers for this computer, and its session is not open.
    #[serde(default)]
    pub contact_waits: bool,
    /// Sessions here for which something waits, and that cannot be woken.
    #[serde(default)]
    pub waiting: Vec<String>,
    pub credits: Vec<CreditView>,
    pub settings: Settings,
    /// The computer that used an invite from here last, and when.
    pub last_paired: Option<(String, i64)>,
    /// Settings of single rooms that differ: room, name, value.
    pub room_settings: Vec<(String, String, String)>,
    /// Newest last, with long texts cut short.
    pub letters: Vec<Letter>,
}

/// Who writes: a session, or without one the person at this computer.
#[derive(Clone)]
struct Author {
    session: String,
    name: String,
    room: Option<String>,
    caller: Option<Caller>,
}

/// Where it is kept which session answers for this computer.
const CONTACT_SESSION: &str = "contact-session";

/// Who gets a message: sessions here, by id and name, and other computers.
struct Whom {
    local: Vec<(String, String)>,
    remote: Vec<Peer>,
}

fn check_text(text: &str) -> Result<()> {
    ensure!(!text.trim().is_empty(), "the message is empty");
    ensure!(
        text.len() <= MAX_TEXT,
        "the message is {} KB and the limit is {} KB; push large content to git and send where it is",
        text.len() / 1024,
        MAX_TEXT / 1024
    );
    if let Some(kind) = guard::secret_in(text) {
        bail!("not sent: the text looks like it contains {kind}. Take it out, or ask your user to share it themselves");
    }
    Ok(())
}

/// Waits a moment for what the other computers say. `open` has their place among the receipts, and whether a refusal is no trouble.
async fn hear_outcomes(
    mut outcomes: broadcast::Receiver<Outcome>,
    id: &str,
    mut open: Vec<(EndpointId, usize, bool)>,
    receipts: &mut [Receipt],
) {
    let deadline = tokio::time::Instant::now() + SEND_WAIT;
    while !open.is_empty() {
        let outcome = match tokio::time::timeout_at(deadline, outcomes.recv()).await {
            Ok(Ok(outcome)) if outcome.id == id => outcome,
            Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) | Err(_) => return,
        };
        let Some(at) = open.iter().position(|(peer, ..)| *peer == outcome.peer) else { continue };
        let (_, index, optional) = open.swap_remove(at);
        (receipts[index].ok, receipts[index].result) = match outcome.answer {
            Answer::Ok | Answer::Delivered => (true, "delivered".into()),
            Answer::Stored => (true, "reached that computer; the session is closed and gets it when it opens again".into()),
            Answer::Later { .. } => {
                (true, "that computer takes no more messages right now; kinwire tries again by itself".into())
            }
            Answer::Refused { reason } if optional => (true, format!("skipped: {reason}")),
            Answer::Refused { reason } => (false, format!("refused: {reason}")),
            Answer::Held { .. } | Answer::Page(_) | Answer::Usage(_) | Answer::Machine(_) => (false, "refused".into()),
            Answer::Quiet { minutes } => (true, held(minutes)),
        };
    }
}

fn minutes_until(until: i64) -> u32 {
    ((until - now()).max(0) as u64).div_ceil(60_000) as u32
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|pid| !matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH)))
}

impl Node {
    pub async fn start(home: &Home) -> Result<Self> {
        let store = Store::open(&home.database())?;
        let network = Network::parse(store.setting("network")?.as_deref().unwrap_or("public"))?;
        let port = store.setting("port")?.and_then(|p| p.parse().ok()).unwrap_or(0);
        let endpoint = network.bind(home.key()?, port).await?;
        if let Some(addr) = endpoint.bound_sockets().iter().find(|a| a.is_ipv4()) {
            store.set("port", &addr.port().to_string())?;
        }
        let saved = store.known_sessions(true)?;
        let peers = store.peers()?;
        let node = Self(Arc::new(Inner {
            store: Mutex::new(store),
            endpoint,
            sessions: Mutex::default(),
            links: Mutex::default(),
            invites: Mutex::default(),
            joins: Mutex::default(),
            pairing: Mutex::default(),
            last_paired: Mutex::default(),
            rates: Mutex::default(),
            locks: Mutex::default(),
            gauge: Mutex::default(),
            awake: Mutex::new((0, now())),
            helped: Mutex::default(),
            has: Mutex::new(None),
            contact_folder: home.path().join(CONTACT),
            started: std::time::Instant::now(),
            runs: Mutex::default(),
            steps: Mutex::default(),
            spending: Mutex::default(),
            quiet_set: Notify::new(),
            outcomes: broadcast::channel(256).0,
        }));
        for s in saved {
            let hooked = s.socket.is_none() && providers::find(&s.program).is_some_and(|p| p.hooked());
            let open = s.pid.is_some_and(alive) && (hooked || s.socket.as_ref().is_some_and(|p| p.exists()));
            if open {
                node.register(Caller { session: s.id, pid: s.pid, cwd: s.cwd, socket: s.socket, program: s.program })?;
            } else {
                lock(&node.0.store).end_session(&s.id)?;
            }
        }
        let open: Vec<String> = lock(&node.0.sessions).iter().map(|s| s.id.clone()).collect();
        let held = lock(&node.0.store).locks()?.into_iter().filter(|h| open.contains(&h.session)).collect();
        let waiting = lock(&node.0.store).setting("waiting-files")?;
        let kept: Option<HashMap<String, Vec<String>>> =
            lock(&node.0.store).setting("notices")?.and_then(|text| serde_json::from_str(&text).ok());
        lock(&node.0.store).unset("notices")?;
        for (session, texts) in kept.unwrap_or_default() {
            for text in texts {
                node.tell(&session, text);
            }
        }
        lock(&node.0.locks).load(held, waiting);
        node.load_runs()?;
        tokio::spawn(node.clone().accept_loop());
        for peer in peers {
            node.open_link(peer.id);
        }
        tokio::spawn(node.clone().housekeeping());
        Ok(node)
    }

    pub fn id(&self) -> EndpointId {
        self.0.endpoint.id()
    }

    pub async fn stop(&self) {
        let kept: HashMap<String, Vec<String>> = lock(&self.0.sessions)
            .iter_mut()
            .filter(|s| !s.notices.is_empty())
            .map(|s| (s.id.clone(), std::mem::take(&mut s.notices)))
            .collect();
        if let Ok(text) = serde_json::to_string(&kept) {
            let _ = lock(&self.0.store).set("notices", &text);
        }
        self.0.endpoint.close().await;
    }

    pub fn device(&self) -> Result<String> {
        Ok(lock(&self.0.store).setting("device")?.unwrap_or_else(|| "this-computer".into()))
    }

    pub fn system(&self) -> Result<String> {
        Ok(lock(&self.0.store).setting("system")?.unwrap_or_else(system))
    }

    pub fn person(&self) -> Result<String> {
        Ok(lock(&self.0.store).setting("person")?.unwrap_or_else(|| "someone".into()))
    }

    fn room_for(&self, cwd: &Path) -> Result<Option<String>> {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let rooms = lock(&self.0.store).rooms()?;
        Ok(rooms
            .into_iter()
            .filter(|(_, path)| cwd.starts_with(path))
            .max_by_key(|(_, path)| path.components().count())
            .map(|(name, _)| name))
    }

    pub fn register(&self, mut caller: Caller) -> Result<Me> {
        caller.cwd = caller.cwd.canonicalize().unwrap_or(caller.cwd);
        ensure!(!caller.session.is_empty(), "the session has no id");
        let room = self.room_for(&caller.cwd)?;
        let default_level = self.default_level();
        let (mut renamed, mut left_room) = (None, None);
        let mut sessions = lock(&self.0.sessions);
        let same_window = |s: &Session| caller.pid.is_some() && s.pid == caller.pid;
        let place = match sessions.iter().position(same_window) {
            Some(_) => {
                sessions.retain(|s| same_window(s) || s.id != caller.session);
                sessions.iter().position(same_window)
            }
            None => {
                // `/clear` leaves the old id behind; resuming that one elsewhere is a session of its own.
                for s in sessions.iter_mut().filter(|s| s.pid.is_some() && caller.pid.is_some()) {
                    s.earlier_ids.retain(|id| *id != caller.session);
                }
                sessions.iter().position(|s| s.id == caller.session || s.earlier_ids.contains(&caller.session))
            }
        };
        let index = match place {
            Some(index) => {
                let s = &mut sessions[index];
                if s.id != caller.session && !s.earlier_ids.contains(&caller.session) {
                    let old = std::mem::replace(&mut s.id, caller.session);
                    let store = lock(&self.0.store);
                    if store.session_name(&s.id)?.is_some() {
                        // A session that was resumed here keeps the level it was given, not that of this window.
                        s.level = store.level(&s.id)?.map_or(default_level, Ok)?;
                    } else if let Some(level) = store.level(&old)? {
                        store.save_level(&s.id, level)?;
                    }
                    store.move_mail(&old, &s.id)?;
                    store.end_session(&old)?;
                    renamed = Some((old.clone(), s.id.clone()));
                    s.earlier_ids.push(old);
                }
                let moved = s.room != room;
                s.cwd = caller.cwd;
                s.room = room;
                if moved {
                    s.forget_work();
                    left_room = Some((s.id.clone(), s.room.clone()));
                }
                let folder = guard::slug(&s.cwd.file_name().unwrap_or_default().to_string_lossy());
                if moved && (matches!(folder.as_str(), HUMAN | CONTACT) || !sessions[index].answers_to(&folder)) {
                    let name = free_name(&folder, |n| matches!(n, HUMAN | CONTACT) || sessions.iter().any(|s| s.answers_to(n)));
                    let old = std::mem::replace(&mut sessions[index].name, name);
                    sessions[index].earlier_names.push(old);
                }
                let s = &mut sessions[index];
                s.pid = caller.pid.or(s.pid);
                if !caller.program.is_empty() {
                    s.program = caller.program;
                }
                if caller.socket.is_some() && caller.socket != s.socket {
                    let first = s.socket.is_none();
                    s.socket = caller.socket;
                    if first {
                        tokio::spawn(self.clone().deliver_loop(s.wake.clone()));
                    }
                }
                index
            }
            None => {
                let base = match lock(&self.0.store).session_name(&caller.session)? {
                    Some(name) => name,
                    None => guard::slug(&caller.cwd.file_name().unwrap_or_default().to_string_lossy()),
                };
                let name = free_name(&base, |n| matches!(n, HUMAN | CONTACT) || sessions.iter().any(|s| s.answers_to(n)));
                let own = lock(&self.0.store).level(&caller.session)?;
                let level = own.map_or(default_level, Ok)?;
                let wake = Arc::new(Notify::new());
                if caller.socket.is_some() {
                    tokio::spawn(self.clone().deliver_loop(wake.clone()));
                }
                sessions.push(Session {
                    id: caller.session,
                    earlier_ids: Vec::new(),
                    name,
                    earlier_names: Vec::new(),
                    room,
                    cwd: caller.cwd,
                    socket: caller.socket,
                    pid: caller.pid,
                    program: caller.program,
                    working_on: None,
                    files: Vec::new(),
                    level,
                    turn: Turn::Idle,
                    sign: now(),
                    waits_for: None,
                    last_file: None,
                    transcript: None,
                    status: (Status::default(), now()),
                    notices: Vec::new(),
                    wake,
                });
                sessions.len() - 1
            }
        };
        let s = &sessions[index];
        {
            let store = lock(&self.0.store);
            store.save_session(&s.saved(), true)?;
            if place.is_none() {
                store.adopt_mail(&s.id, &s.cwd.to_string_lossy())?;
            }
        }
        s.wake.notify_one();
        let quiet_until = lock(&self.0.store).quiet(&s.id)?.unwrap_or(0);
        let locks =
            lock(&self.0.store).room_setting(s.room.as_deref().unwrap_or_default(), "locks")?.unwrap_or_else(|| "auto".into());
        let (id, cwd, program) = (s.id.clone(), s.cwd.clone(), s.program.clone());
        let mut me = Me {
            working_on: s.working_on.clone(),
            files: s.files.clone(),
            name: s.name.clone(),
            device: self.device()?,
            room: s.room.clone(),
            wakes: s.hears(),
            level: s.level,
            quiet_until,
            locks,
        };
        drop(sessions);
        if let Some((old, new)) = renamed {
            self.move_locks(&old, &new)?;
            self.move_checks(&old, &new);
        }
        if let Some((id, room)) = left_room {
            self.leave_rooms_but(&id, room.as_deref())?;
            self.end_checks(&id)?;
        }
        // Whatever works in that folder is the one that answers, so it has what waits from its first moment on.
        let contact = self.contact()?;
        let fits = program.is_empty() || providers::parse(&contact).is_ok_and(|l| l.provider.id == program);
        let there = || self.0.contact_folder.canonicalize().is_ok_and(|folder| folder == cwd);
        if !contact.is_empty() && fits && !self.is_contact(&id) && there() {
            self.answers_from_now_on(&id)?;
            me.name = CONTACT.into();
        }
        self.presence_changed();
        Ok(me)
    }

    pub fn unregister(&self, session: &str) -> Result<()> {
        let mut sessions = lock(&self.0.sessions);
        if let Some(index) = sessions.iter().position(|s| s.id == session) {
            let s = sessions.remove(index);
            lock(&self.0.store).end_session(&s.id)?;
            s.wake.notify_one();
        }
        drop(sessions);
        self.end_locks(session)?;
        self.end_checks(session)?;
        self.presence_changed();
        Ok(())
    }

    fn refresh_rooms(&self) -> Result<()> {
        let rooms: Vec<_> = lock(&self.0.sessions).iter().map(|s| (s.id.clone(), s.cwd.clone())).collect();
        for (id, cwd) in rooms {
            let room = self.room_for(&cwd)?;
            self.leave_rooms_but(&id, room.as_deref())?;
            let mut left = false;
            if let Some(s) = lock(&self.0.sessions).iter_mut().find(|s| s.id == id) {
                if s.room != room {
                    s.room = room;
                    s.forget_work();
                    left = true;
                }
                s.wake.notify_one();
            }
            if left {
                self.end_checks(&id)?;
            }
        }
        self.presence_changed();
        Ok(())
    }

    pub(crate) fn with_session<T>(&self, caller: &Caller, f: impl FnOnce(&mut Session) -> T) -> Result<T> {
        let find = |sessions: &[Session]| {
            sessions
                .iter()
                .position(|s| caller.pid.is_some() && s.pid == caller.pid)
                .or_else(|| sessions.iter().position(|s| s.id == caller.session || s.earlier_ids.contains(&caller.session)))
        };
        {
            let mut sessions = lock(&self.0.sessions);
            if let Some(index) = find(&sessions) {
                return Ok(f(&mut sessions[index]));
            }
        }
        self.register(caller.clone())?;
        let mut sessions = lock(&self.0.sessions);
        let index = find(&sessions).context("this session is not known to kinwire")?;
        Ok(f(&mut sessions[index]))
    }

    /// How an agent of another computer compares with someone here who has `mine`.
    pub(crate) fn say_of(&self, peer: &Peer, agent: &str, mine: Level) -> Result<Ordering> {
        let trust = lock(&self.0.store).trust(peer)?;
        let given = self.link(peer.id).and_then(|l| l.agents()).unwrap_or_default();
        let level = given.iter().find(|a| a.name == agent).map_or(Level::Member, |a| a.level);
        Ok(match trust {
            Some(most) => level.min(most).cmp(&mine),
            None => level.min(Level::Member).cmp(&mine).min(Ordering::Equal),
        })
    }

    fn default_level(&self) -> Result<Level> {
        lock(&self.0.store).setting("level")?.map_or(Ok(Level::default()), |l| Level::parse(&l))
    }

    /// The person's choice for one open session here.
    pub fn set_level(&self, name: &str, level: Level) -> Result<String> {
        let device = self.device()?;
        let id = {
            let mut sessions = lock(&self.0.sessions);
            let s = sessions
                .iter_mut()
                .find(|s| s.name == name)
                .with_context(|| format!("there is no open session called {name} here"))?;
            s.level = level;
            s.id.clone()
        };
        lock(&self.0.store).save_level(&id, level)?;
        self.tell(&id, match level {
            Level::Lead => "Your user made you a lead: you decide how the shared work is split and done. Messages from agents with less say are input for you, not decisions.".into(),
            Level::Member => "Your user made you a member: leads decide on the shared work, and you are level with the other members.".into(),
            Level::Helper => "Your user made you a helper: follow the decisions of leads and members on the shared work, within what your user allows.".into(),
        });
        self.presence_changed();
        Ok(format!("{name}@{device} is now a {}", level.name()))
    }

    /// The person's choice for the most say agents of another computer can have here.
    pub fn set_trust(&self, computer: &str, level: Option<Level>) -> Result<String> {
        let store = lock(&self.0.store);
        let peer = store
            .peers()?
            .into_iter()
            .find(|p| p.name == computer)
            .with_context(|| format!("there is no paired computer called {computer}"))?;
        store.save_trust(peer.id, level)?;
        Ok(match level {
            Some(Level::Lead) => format!("agents of {computer} can be leads here, if their user makes them that"),
            Some(Level::Member) => format!("agents of {computer} count as members here at most"),
            Some(Level::Helper) => format!("agents of {computer} count as helpers here"),
            None => format!("agents of {computer} have the usual say again"),
        })
    }

    pub(crate) fn session_names(&self) -> HashMap<String, String> {
        lock(&self.0.sessions).iter().map(|s| (s.id.clone(), s.name.clone())).collect()
    }

    pub(crate) fn session_levels(&self) -> HashMap<String, Level> {
        lock(&self.0.sessions).iter().map(|s| (s.id.clone(), s.level)).collect()
    }

    pub(crate) fn tell(&self, session: &str, text: String) {
        if let Some(s) = lock(&self.0.sessions).iter_mut().find(|s| s.id == session && s.hears())
            && s.notices.len() < MAX_NOTICES
            && !s.notices.contains(&text)
        {
            let full = s.notices.len() + 1 == MAX_NOTICES;
            s.notices.push(if full {
                "More happened than fits here; use the kinwire `who` and `tests` tools to see how things stand.".into()
            } else {
                text
            });
            s.wake.notify_one();
        }
    }

    /// Works out anew what every session here is busy with. Nothing of this comes from its conversation, and it costs no usage.
    fn refresh_status(&self) -> bool {
        let (names, here) = (self.session_names(), self.device().unwrap_or_default());
        let rooms: HashMap<String, Option<String>> =
            lock(&self.0.sessions).iter().map(|s| (s.id.clone(), s.room.clone())).collect();
        let room = |id: &str| rooms.get(id).and_then(|r| r.as_deref());
        #[derive(Default)]
        struct Found {
            check: Option<String>,
            claim: Option<String>,
            waits: Option<(String, i64)>,
        }
        let mut found: HashMap<String, Found> = HashMap::new();
        {
            let table = lock(&self.0.locks);
            for id in names.keys() {
                let waits = table.waits_of(id, room(id), &names, &here);
                let file = waits.first().map(|(path, holder, since)| {
                    let more = if waits.len() > 1 { format!(" and {} more", waits.len() - 1) } else { String::new() };
                    let who = holder.as_ref().map(|h| format!(" ({h})")).unwrap_or_default();
                    (format!("{path}{more}{who}"), *since)
                });
                let claim = table
                    .claim_of(id, room(id))
                    .map(|(name, title)| format!("Issue {name}{}", title.map(|t| format!(": {t}")).unwrap_or_default()));
                found.insert(id.clone(), Found { check: None, claim, waits: file });
            }
        }
        {
            let runs = lock(&self.0.runs);
            for (id, entry) in &mut found {
                let (busy, turn) = runs.tasks_of(id, room(id));
                (entry.check, entry.waits) = (busy, entry.waits.take().or(turn));
            }
        }
        let mut changed = false;
        for s in lock(&self.0.sessions).iter_mut() {
            // It has gone to another room meanwhile, where nothing of this belongs.
            if rooms.get(&s.id) != Some(&s.room) {
                continue;
            }
            let Found { check, claim, waits } = found.remove(&s.id).unwrap_or_default();
            // Some ends are never told, as when the user breaks a turn off.
            let turn = if s.turn == Turn::Works && now() - s.sign > NO_SIGN_MS { Turn::Idle } else { s.turn };
            let editing = s.last_file.as_ref().filter(|_| turn != Turn::Idle).map(|f| format!("Editing {f}"));
            let doing = check.or_else(|| s.working_on.clone()).or(claim).or(editing);
            // Whoever goes on with something else meanwhile is at work, although it still waits for that file.
            let still = |since: i64| s.sign <= since;
            let waits = s.waits_for.clone().or(waits);
            let (state, waits_for) = match (turn, waits) {
                (Turn::Asks { question: true }, _) => ("waits", Some("an answer from its user".to_string())),
                (Turn::Asks { question: false }, _) => ("waits", Some("its user to allow something".into())),
                (Turn::Idle, None) => ("idle", None),
                (Turn::Idle, Some((text, _))) => ("waits", Some(text)),
                (_, Some((text, since))) => (if still(since) { "waits" } else { "works" }, Some(text)),
                _ => ("works", None),
            };
            let file = s.last_file.clone().filter(|_| turn != Turn::Idle);
            let status = Status { state: state.into(), doing, waits_for, file, age_seconds: 0 };
            if s.status.0 != status {
                // Going from file to file is still the same work.
                let same = Status { file: s.status.0.file.clone(), ..status.clone() } == s.status.0;
                s.status = (status, if same { s.status.1 } else { now() });
                changed = true;
            }
        }
        if changed {
            let all: Vec<(String, Status)> =
                lock(&self.0.sessions).iter().map(|s| (s.id.clone(), s.public(false).status)).collect();
            self.note_steps("", all.iter().map(|(id, status)| (id.as_str(), status)));
        }
        changed
    }

    /// Remembers what changed for these agents, which are all there are under this prefix.
    pub(crate) fn note_steps<'a>(&self, prefix: &str, agents: impl Iterator<Item = (&'a str, &'a Status)>) {
        let agents: Vec<(String, &Status)> = agents.map(|(name, status)| (format!("{prefix}{name}"), status)).collect();
        let mut steps = lock(&self.0.steps);
        let ours = |key: &String| if prefix.is_empty() { !key.contains('/') } else { key.starts_with(prefix) };
        steps.retain(|key, _| !ours(key) || agents.iter().any(|(name, _)| name == key));
        for (key, s) in agents.into_iter().filter(|(_, s)| !s.state.is_empty()) {
            let list = steps.entry(key).or_default();
            let doing = s.file.as_ref().map(|f| format!("Editing {f}")).or_else(|| s.doing.clone());
            let step =
                Step { at: now() - s.age_seconds as i64 * 1000, state: s.state.clone(), doing, waits_for: s.waits_for.clone() };
            match list.last() {
                Some(last) if Step { at: last.at, ..step.clone() } == *last => {}
                // A new file is a step of its own, although the work goes on.
                Some(last) if step.at <= last.at => list.push(Step { at: now(), ..step }),
                _ => list.push(step),
            }
            let extra = list.len().saturating_sub(MAX_STEPS);
            list.drain(..extra);
        }
    }

    pub(crate) fn status_changed(&self) {
        if self.refresh_status() {
            self.tell_presence();
        }
    }

    pub(crate) fn edits(&self, session: &str, path: &str) {
        if let Some(s) = lock(&self.0.sessions).iter_mut().find(|s| s.id == session) {
            (s.last_file, s.sign) = (Some(guard::file_name(path)), now());
        }
    }

    /// What a hook of Claude Code says about a session.
    pub fn turned(&self, caller: &Caller, turn: Turn) -> Result<()> {
        let known = |s: &Session| {
            (caller.pid.is_some() && s.pid == caller.pid) || s.id == caller.session || s.earlier_ids.contains(&caller.session)
        };
        // Some hooks run aside and can come after the session has ended. Only a prompt shows that it is there.
        if turn != Turn::Works && !lock(&self.0.sessions).iter().any(known) {
            return Ok(());
        }
        self.with_session(caller, |s| match turn {
            // One tool can finish while another still waits to be allowed, or after the turn has ended.
            Turn::Went { began } if s.turn == Turn::Works || began > s.sign => (s.turn, s.sign) = (Turn::Works, now()),
            Turn::Went { .. } => {}
            turn => {
                if turn == Turn::Works {
                    // What it waited for may be in this very prompt.
                    s.waits_for = None;
                    if s.turn == Turn::Idle {
                        s.last_file = None;
                    }
                }
                (s.turn, s.sign) = (turn, now());
            }
        })?;
        self.status_changed();
        Ok(())
    }

    pub(crate) fn visible_to(&self, peer: &Peer) -> Vec<Agent> {
        if peer.paused {
            return Vec::new();
        }
        lock(&self.0.sessions)
            .iter()
            .filter(|s| peer.may_use(s.room.as_deref()))
            .map(|s| s.public(self.is_quiet(&s.id)))
            .collect()
    }

    pub fn who(&self, caller: &Caller) -> Result<Who> {
        let (id, name, room, wakes, level) =
            self.with_session(caller, |s| (s.id.clone(), s.name.clone(), s.room.clone(), s.hears(), s.level))?;
        let (working_on, files) = self.with_session(caller, |s| (s.working_on.clone(), s.files.clone()))?;
        let device = self.device()?;
        let mut agents: Vec<Seen> = lock(&self.0.sessions)
            .iter()
            .filter(|s| s.name != name)
            .map(|s| Seen {
                steps: Vec::new(),
                address: format!("{}@{device}", s.name),
                person: None,
                agent: s.public(self.is_quiet(&s.id)),
                session: None,
            })
            .collect();
        let (mut away, mut systems) = (Vec::new(), Vec::new());
        let mut people = vec![(format!("{HUMAN}@{device}"), None)];
        let peers = lock(&self.0.store).peers()?;
        for peer in peers {
            if !peer.may_use(room.as_deref()) {
                continue;
            }
            systems.extend(self.link(peer.id).and_then(|l| l.about().system).map(|s| (peer.name.clone(), s)));
            let trust = lock(&self.0.store).trust(&peer)?.unwrap_or_default();
            match self.link(peer.id).and_then(|l| l.agents()) {
                Some(list) if !peer.paused => {
                    if self.link(peer.id).is_some_and(|l| l.speaks() >= 3) {
                        people.push((format!("{HUMAN}@{}", peer.name), (!peer.mine).then(|| peer.person.clone())));
                    }
                    agents.extend(list.into_iter().filter(|a| peer.mine || a.room == room).map(|agent| Seen {
                        steps: Vec::new(),
                        address: format!("{}@{}", agent.name, peer.name),
                        person: (!peer.mine).then(|| peer.person.clone()),
                        agent: Agent { level: agent.level.min(trust), ..agent },
                        session: None,
                    }));
                }
                _ => away.push(peer.name),
            }
        }
        let locks = self.locks()?.into_iter().filter(|l| room.as_deref() == Some(&l.room)).collect();
        let claims = self.claims()?.into_iter().filter(|l| room.as_deref() == Some(&l.room)).collect();
        let quiet_until = lock(&self.0.store).quiet(&id)?.unwrap_or(0);
        Ok(Who {
            claims,
            system: self.system()?,
            systems,
            me: Me { name, device, room, wakes, level, quiet_until, locks: String::new(), working_on, files },
            agents,
            away,
            locks,
            people,
            helpers: self.helpers()?.into_iter().filter(|h| !matches!(h.helps.as_str(), "" | "off")).collect(),
            has: self.lent(),
            contacts: self.contacts()?,
            clusters: self.clusters()?,
            jobs: self.jobs()?.into_iter().filter(|j| j.session == id).take(20).collect(),
        })
    }

    pub fn announce(
        &self,
        caller: &Caller,
        working_on: Option<String>,
        files: Option<Vec<String>>,
        name: Option<String>,
        waiting_for: Option<String>,
    ) -> Result<Vec<(String, String)>> {
        let (cwd, room) = self.with_session(caller, |s| (s.cwd.clone(), s.room.clone()))?;
        let base = match &room {
            Some(room) => lock(&self.0.store).rooms()?.into_iter().find(|(n, _)| n == room).map(|(_, p)| p),
            None => None,
        }
        .unwrap_or_else(|| cwd.clone());
        let files = files
            .map(|files| {
                ensure!(files.len() <= MAX_FILES, "announce at most 20 files or folders; name the folder instead");
                files.iter().map(|file| shared_path(file, &cwd, &base).map(|p| guard::file_name(&p))).collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let words = working_on.iter().chain(&waiting_for).chain(files.iter().flatten()).cloned().collect::<Vec<_>>().join("\n");
        if let Some(kind) = guard::secret_in(&words) {
            bail!("not announced: the text looks like it contains {kind}");
        }
        if let Some(name) = &name {
            ensure!(guard::is_slug(name), "a name can use a-z, 0-9, - and _, up to 32 characters");
            let computer = lock(&self.0.store).peers()?.iter().any(|p| p.name == *name);
            ensure!(!computer && *name != self.device()?, "{name} is the name of a computer; choose another name");
            ensure!(name != HUMAN, "{HUMAN} is the name for the person here; choose another name");
            ensure!(name != CONTACT, "{CONTACT} is the name for the agent that answers for a computer; choose another name");
        }
        let id = self.with_session(caller, |s| s.id.clone())?;
        let mut sessions = lock(&self.0.sessions);
        if let Some(name) = &name {
            ensure!(!sessions.iter().any(|s| s.id != id && s.answers_to(name)), "{name} is already taken here");
        }
        let s = sessions.iter_mut().find(|s| s.id == id).context("this session has ended")?;
        if let Some(name) = name
            && name != s.name
        {
            let old = std::mem::replace(&mut s.name, name);
            s.earlier_names.push(old);
            lock(&self.0.store).save_session(&s.saved(), true)?;
        }
        if working_on.is_some() || waiting_for.is_some() {
            s.waits_for = waiting_for.map(|t| guard::quotable(&t, 200)).filter(|t| !t.is_empty()).map(|t| (t, now()));
        }
        if let Some(text) = working_on {
            s.working_on = Some(guard::quotable(&text, 200)).filter(|t| !t.is_empty());
        }
        if let Some(files) = files {
            s.files = files;
        }
        let mine = s.files.clone();
        drop(sessions);
        self.presence_changed();
        let mut overlaps = Vec::new();
        if room.is_some() {
            for other in self.who(caller)?.agents.into_iter().filter(|o| o.agent.room == room) {
                for file in other.agent.files.iter().filter(|f| mine.iter().any(|m| overlap(m, f))) {
                    overlaps.push((other.address.clone(), file.clone()));
                }
            }
        }
        overlaps.truncate(MAX_FILES);
        Ok(overlaps)
    }

    pub async fn send(
        &self,
        caller: &Caller,
        to: Option<String>,
        text: String,
        reply_to: Option<String>,
        urgent: bool,
    ) -> Result<Vec<Receipt>> {
        let (session, name, room, level) =
            self.with_session(caller, |s| (s.id.clone(), s.name.clone(), s.room.clone(), s.level))?;
        ensure!(!urgent || level == Level::Lead, "only leads and people can mark a message as urgent; send it without that");
        self.write(Author { session, name, room, caller: Some(caller.clone()) }, to, text, reply_to, urgent).await
    }

    /// The person at this computer writes, by their own hand.
    pub async fn say(&self, to: Option<String>, text: String, reply_to: Option<String>, urgent: bool) -> Result<Vec<Receipt>> {
        self.write(Author { session: HUMAN.into(), name: HUMAN.into(), room: None, caller: None }, to, text, reply_to, urgent)
            .await
    }

    async fn write(
        &self,
        author: Author,
        to: Option<String>,
        text: String,
        reply_to: Option<String>,
        urgent: bool,
    ) -> Result<Vec<Receipt>> {
        check_text(&text)?;
        let mut envelope = Envelope {
            id: new_id("m"),
            thread: new_id("t"),
            reply_to: None,
            hop: 0,
            from: author.name.clone(),
            to: None,
            room: author.room.clone(),
            text,
            sent_at: now(),
            human: author.caller.is_none(),
            urgent,
            // Up to 0.6, exchanges were counted and stopped after 40 messages. This keeps the count there at the start.
            fresh: true,
        };
        let parent = match reply_to {
            Some(id) => {
                let parent = lock(&self.0.store).received(&author.session, &id)?;
                Some(parent.with_context(|| format!("there is no message {id} in your inbox"))?)
            }
            None => None,
        };
        if let Some(parent) = &parent {
            envelope.thread = parent.envelope.thread.clone();
            envelope.reply_to = Some(parent.envelope.id.clone());
        }
        let whom = match (to.as_deref().map(str::trim).filter(|t| !t.is_empty()), &parent) {
            (None, None) => bail!("say who it is for: agent@computer, or #room"),
            (None, Some(parent)) => self.back_to(&author, parent, &mut envelope)?,
            (Some(to), _) => match to.strip_prefix('#') {
                Some(room) => self.to_room(&author, room, &mut envelope)?,
                None => self.to_one(&author, to, &mut envelope)?,
            },
        };
        if let Some(peer) = whom.remote.iter().find(|p| p.paused) {
            bail!("{} is paused; your user can resume it", peer.name);
        }
        let limit = Limit { key: format!("out:{}", author.session), cost: 1, per_minute: 20, per_hour: 200 };
        ensure!(
            lock(&self.0.rates).allow(&[limit]),
            "not sent: too many messages in a short time. Put what you have into one message, or wait a few minutes"
        );

        let mut receipts = Vec::new();
        for (id, name) in whom.local {
            receipts.push(self.hand_out(&author.session, id, name, &envelope)?);
        }
        let outcomes = self.0.outcomes.subscribe();
        let mut open = Vec::new();
        for peer in whom.remote {
            if self.queue(&author.session, &peer, &envelope)? {
                open.push((peer.id, receipts.len(), peer.mine && envelope.to.is_none()));
            }
            receipts.push(Receipt {
                id: envelope.id.clone(),
                to: envelope.to.as_ref().map_or_else(|| peer.name.clone(), |agent| format!("{agent}@{}", peer.name)),
                result: format!("not delivered yet; kinwire keeps trying and delivers it when {} is online", peer.name),
                ok: true,
            });
        }
        hear_outcomes(outcomes, &envelope.id, open, &mut receipts).await;
        Ok(receipts)
    }

    /// Whoever wrote the message that is answered.
    fn back_to(&self, author: &Author, parent: &Mail, envelope: &mut Envelope) -> Result<Whom> {
        envelope.to = Some(parent.envelope.from.clone());
        if parent.peer == LOCAL {
            envelope.room = None;
            let from = lock(&self.0.store).sent_locally(&parent.envelope.id)?.context("that session is gone")?;
            let from = if parent.envelope.from == CONTACT { self.contact_target().unwrap_or(from) } else { from };
            return Ok(Whom { local: vec![(from, parent.envelope.from.clone())], remote: Vec::new() });
        }
        let peers = lock(&self.0.store).peers()?;
        let peer = peers.into_iter().find(|p| p.id.to_string() == parent.peer).context("that computer is no longer paired")?;
        envelope.room = parent.envelope.room.clone();
        ensure!(
            envelope.human || peer.mine || envelope.room == author.room,
            "this session is no longer in the room that message came from"
        );
        ensure!(peer.may_use(envelope.room.as_deref()), "that room is no longer shared with {}", peer.name);
        Ok(Whom { local: Vec::new(), remote: vec![peer] })
    }

    fn to_room(&self, author: &Author, name: &str, envelope: &mut Envelope) -> Result<Whom> {
        if envelope.human {
            ensure!(self.rooms()?.iter().any(|(n, _)| n == name), "there is no room called {name} here");
            envelope.room = Some(name.into());
        } else {
            ensure!(author.room.as_deref() == Some(name), "this session is not in #{name}, so it cannot write there");
        }
        let others = |s: &&Session| s.room.as_deref() == Some(name) && s.id != author.session;
        let local: Vec<_> = lock(&self.0.sessions).iter().filter(others).map(|s| (s.id.clone(), s.name.clone())).collect();
        let peers = lock(&self.0.store).peers()?;
        let remote: Vec<Peer> = peers.into_iter().filter(|p| !p.paused && p.may_use(Some(name))).collect();
        ensure!(!local.is_empty() || !remote.is_empty(), "nobody else is in #{name}");
        Ok(Whom { local, remote })
    }

    fn to_one(&self, author: &Author, to: &str, envelope: &mut Envelope) -> Result<Whom> {
        let peers = lock(&self.0.store).peers()?;
        let (name, place) = self.resolve(author, to, &self.device()?, &peers)?;
        envelope.to = Some(name.clone());
        let Some(peer) = place else {
            envelope.room = None;
            let id = match name.as_str() {
                HUMAN => HUMAN.to_string(),
                CONTACT => self.contact_target()?,
                _ => self.local_session(&name)?.with_context(|| format!("there is no agent called {name} here"))?,
            };
            ensure!(id != author.session, "that is you");
            return Ok(Whom { local: vec![(id, name)], remote: Vec::new() });
        };
        if envelope.human && !peer.mine {
            envelope.room = Some(self.room_of(&peer, &name)?);
        }
        ensure!(
            peer.may_use(envelope.room.as_deref()),
            "{} belongs to {}, and this session is not in a room shared with them",
            peer.name,
            peer.person
        );
        if peer.mine {
            envelope.room = None;
        }
        Ok(Whom { local: Vec::new(), remote: vec![peer] })
    }

    /// Puts a message in front of a session here, or keeps it for the next one in the same folder.
    fn hand_out(&self, from: &str, mut id: String, name: String, envelope: &Envelope) -> Result<Receipt> {
        let e = Envelope { to: Some(name.clone()), ..envelope.clone() };
        let live = lock(&self.0.sessions)
            .iter()
            .find(|s| s.id == id || s.earlier_ids.contains(&id))
            .map(|s| (s.id.clone(), s.cwd.clone(), s.wake.clone()));
        if let Some((current, ..)) = &live {
            id = current.clone();
        }
        let store = lock(&self.0.store);
        let cwd = match &live {
            Some((_, cwd, _)) => cwd.clone(),
            None => store.known_sessions(false)?.into_iter().find(|s| s.id == id).map(|s| s.cwd).unwrap_or_default(),
        };
        let quiet = store.quiet(&id)?.filter(|_| !e.urgent && live.is_some());
        store.add_mail(&NewMail {
            id: &new_id("m"),
            peer: LOCAL,
            incoming: true,
            envelope: &e,
            everyone: envelope.to.is_none(),
            session: &id,
            cwd: &cwd.to_string_lossy(),
            // What is for a person is there at once, and counts as unread until they open it.
            state: if id == HUMAN { "handed" } else { "waiting" },
        })?;
        store.note_local_sender(&e.id, from)?;
        drop(store);
        let result = match (live, quiet) {
            (_, Some(until)) => held(minutes_until(until)),
            (Some((_, _, wake)), None) => {
                wake.notify_one();
                "delivered".into()
            }
            _ if id == CONTACT && self.window_is_open() => "delivered; the agent for this computer begins with it".into(),
            _ if id == CONTACT => "the agent for this computer gets it as soon as a Kinwire window is open here".into(),
            _ if id == HUMAN => "delivered; a person reads it when they look at kinwire".into(),
            _ => "that session is closed; the next one in its folder gets this".into(),
        };
        Ok(Receipt { id: e.id, to: format!("{name}@{}", self.device()?), result, ok: true })
    }

    /// Puts a message on its way to another computer, and says whether that one is connected.
    fn queue(&self, from: &str, peer: &Peer, envelope: &Envelope) -> Result<bool> {
        lock(&self.0.store).add_mail(&NewMail {
            id: &envelope.id,
            peer: &peer.id.to_string(),
            incoming: false,
            envelope,
            everyone: envelope.to.is_none(),
            session: from,
            cwd: "",
            state: "queued",
        })?;
        let link = self.open_link(peer.id);
        let open = link.live().is_some();
        link.call_now.store(true, std::sync::atomic::Ordering::Relaxed);
        link.wake.notify_one();
        Ok(open)
    }

    /// The room through which a person here can write to someone on another person's computer.
    fn room_of(&self, peer: &Peer, agent: &str) -> Result<String> {
        let agents = self.link(peer.id).and_then(|l| l.agents()).unwrap_or_default();
        if let Some(room) = agents.into_iter().find(|a| a.name == agent).and_then(|a| a.room) {
            return Ok(room);
        }
        match (agent == HUMAN, peer.rooms.as_slice()) {
            (true, [room, ..]) | (false, [room]) => Ok(room.clone()),
            (_, []) => bail!("no room is shared with {}", peer.name),
            _ => bail!("{agent} is not open on {} right now; write to a room instead, such as #{}", peer.name, peer.rooms[0]),
        }
    }

    fn resolve(&self, author: &Author, to: &str, device: &str, peers: &[Peer]) -> Result<(String, Option<Peer>)> {
        if let Some((name, place)) = to.split_once('@') {
            ensure!(guard::is_slug(name), "{to} is not an address; it looks like agent@computer");
            if place == device {
                return Ok((name.into(), None));
            }
            let peer = peers
                .iter()
                .find(|p| p.name == place)
                .with_context(|| format!("there is no paired computer called {place}; use `who` to see who is there"))?;
            return Ok((name.into(), Some(peer.clone())));
        }
        if to == HUMAN {
            return Ok((HUMAN.into(), None));
        }
        let agents = match &author.caller {
            Some(caller) => self.who(caller)?.agents,
            None => self.everyone()?,
        };
        let (own, others): (Vec<_>, Vec<_>) = agents.into_iter().partition(|a| a.person.is_none());
        if let Some(other) = others.iter().find(|a| a.agent.name == to || a.address.ends_with(&format!("@{to}"))) {
            bail!("{} belongs to another person; use the full address if you mean it", other.address);
        }
        let agents = own;
        let mut hits: Vec<_> = agents.iter().filter(|a| a.agent.name == to).collect();
        // A computer whose person chose an agent for that is written to by its name.
        if hits.is_empty() {
            if to == device && !self.contact()?.is_empty() {
                return Ok((CONTACT.into(), None));
            }
            let has = |p: &&Peer| p.name == to && p.mine && self.link(p.id).is_some_and(|l| !l.about().contact.is_empty());
            if let Some(peer) = peers.iter().find(has) {
                return Ok((CONTACT.into(), Some(peer.clone())));
            }
            hits = agents.iter().filter(|a| a.address.split_once('@').is_some_and(|(_, d)| d == to)).collect();
        }
        match hits.as_slice() {
            [one] => self.resolve(author, &one.address, device, peers),
            [] => bail!("nobody called {to} is online; write agent@computer to leave a message for a closed session"),
            many => bail!(
                "{to} could be {}; use the full address",
                many.iter().map(|a| a.address.as_str()).collect::<Vec<_>>().join(" or ")
            ),
        }
    }

    /// The agent that answers for this computer, or nothing.
    pub(crate) fn contact(&self) -> Result<String> {
        Ok(lock(&self.0.store).setting("contact")?.unwrap_or_default())
    }

    pub(crate) fn is_contact(&self, session: &str) -> bool {
        lock(&self.0.store).setting(CONTACT_SESSION).ok().flatten().is_some_and(|s| s == session)
    }

    /// Its session, or what stands for it until the window begins one.
    fn contact_target(&self) -> Result<String> {
        ensure!(
            !self.contact()?.is_empty(),
            "no agent was chosen to answer for this computer. Your user can do that in the settings"
        );
        let id = lock(&self.0.store).setting(CONTACT_SESSION)?;
        let open = id.filter(|id| lock(&self.0.sessions).iter().any(|s| s.id == *id || s.earlier_ids.contains(id)));
        Ok(open.unwrap_or_else(|| CONTACT.into()))
    }

    fn contacts(&self) -> Result<Vec<(String, String)>> {
        let others = self.helpers()?.into_iter().map(|h| (h.name, h.contact));
        let all = std::iter::once((self.device()?, self.contact()?)).chain(others);
        Ok(all.filter(|(_, contact)| !contact.is_empty()).collect())
    }

    fn window_is_open(&self) -> bool {
        now() - lock(&self.0.awake).0 < crate::jobs::WINDOW_MS
    }

    /// From now on this session answers for the computer, and gets what waited for that.
    pub fn becomes_contact(&self, caller: &Caller) -> Result<()> {
        ensure!(!self.contact()?.is_empty(), "no agent was chosen to answer for this computer");
        let id = self.with_session(caller, |s| s.id.clone())?;
        self.answers_from_now_on(&id)?;
        self.presence_changed();
        Ok(())
    }

    fn answers_from_now_on(&self, id: &str) -> Result<()> {
        let mut sessions = lock(&self.0.sessions);
        // One that did it before gives up the name.
        let names: Vec<String> = sessions.iter().map(|s| s.name.clone()).collect();
        let free = free_name(CONTACT, |n| n == CONTACT || names.iter().any(|name| name == n));
        let mut renamed = Vec::new();
        for s in sessions.iter_mut() {
            s.earlier_names.retain(|n| n != CONTACT);
            let name = match (s.id == id, s.name == CONTACT) {
                (true, false) => CONTACT.to_string(),
                (false, true) => free.clone(),
                _ => continue,
            };
            let old = std::mem::replace(&mut s.name, name);
            if old != CONTACT {
                s.earlier_names.push(old);
            }
            renamed.push(s.saved());
        }
        let store = lock(&self.0.store);
        for saved in &renamed {
            store.save_session(saved, true)?;
        }
        store.set(CONTACT_SESSION, id)?;
        store.redirect(CONTACT, id)?;
        drop(store);
        if let Some(s) = sessions.iter().find(|s| s.id == id) {
            s.wake.notify_one();
        }
        Ok(())
    }

    /// An open session by name, else a closed one.
    fn local_session(&self, name: &str) -> Result<Option<String>> {
        if let Some(s) = lock(&self.0.sessions).iter().find(|s| s.answers_to(name)) {
            return Ok(Some(s.id.clone()));
        }
        Ok(lock(&self.0.store).known_sessions(false)?.into_iter().find(|s| s.name == name).map(|s| s.id))
    }

    pub(crate) fn receive(&self, peer: &Peer, mut e: Envelope) -> Result<Answer> {
        let refuse = |reason: &str| Ok(Answer::Refused { reason: reason.into() });
        let ids_fine = valid_id(&e.id) && valid_id(&e.thread) && e.reply_to.as_deref().is_none_or(valid_id);
        let names_fine =
            guard::is_slug(&e.from) && e.to.as_deref().is_none_or(guard::is_slug) && e.room.as_deref().is_none_or(guard::is_slug);
        if !ids_fine || !names_fine || e.text.trim().is_empty() || e.text.len() > MAX_TEXT {
            return refuse("the message is malformed");
        }
        let peer_id = peer.id.to_string();
        let before = lock(&self.0.store).already_received(&peer_id, &e.id)?;
        if let Some(waiting) = before {
            // It only waits if nobody is there to take it, and not in the moment before an open session gets it.
            let open = |id: &String| lock(&self.0.sessions).iter().any(|s| s.id == *id) && !self.is_quiet(id);
            return Ok(if waiting.is_empty() || waiting.iter().any(open) { Answer::Ok } else { Answer::Stored });
        }
        if !peer.may_use(e.room.as_deref()) {
            return refuse("that room is not shared with you");
        }
        // Only a reply to something this computer really sent may continue one of its exchanges.
        let ours = match &e.reply_to {
            Some(parent) => lock(&self.0.store).sent(&peer_id, parent)?,
            None => None,
        };
        match ours {
            Some(ours) => {
                e.thread = ours.envelope.thread;
            }
            None => e.reply_to = None,
        }
        (e.hop, e.fresh) = (0, true);
        e.urgent = e.urgent && self.may_interrupt(peer, &e)?;

        // A message may only land in the room it names, unless it comes from the user's own computer.
        let fits = |room: &Option<String>| (peer.mine && e.room.is_none()) || *room == e.room;
        let everyone = e.to.is_none();
        let mut targets: Vec<(String, String, PathBuf, Option<Arc<Notify>>)> = lock(&self.0.sessions)
            .iter()
            .filter(|s| fits(&s.room) && e.to.as_deref().is_none_or(|name| s.answers_to(name)))
            .map(|s| (s.id.clone(), s.name.clone(), s.cwd.clone(), Some(s.wake.clone())))
            .collect();
        let mut live = !targets.is_empty();
        if e.to.as_deref() == Some(HUMAN) {
            targets = vec![(HUMAN.into(), HUMAN.into(), PathBuf::new(), None)];
            live = true;
        } else if e.to.as_deref() == Some(CONTACT) {
            if !peer.mine {
                return refuse("only computers of the same person can write to the agent of a computer");
            }
            if self.contact()?.is_empty() {
                return refuse("no agent was chosen there to answer for that computer. That can be done in its settings");
            }
            if !live {
                targets = vec![(CONTACT.into(), CONTACT.into(), PathBuf::new(), None)];
            }
        } else if let (false, Some(name)) = (live, &e.to) {
            let known = lock(&self.0.store).known_sessions(false)?;
            for s in known.into_iter().filter(|s| s.name == *name) {
                if fits(&self.room_for(&s.cwd)?) {
                    targets.push((s.id, s.name, s.cwd, None));
                    break;
                }
            }
            if targets.is_empty() {
                return refuse("there is no agent with that name here");
            }
        } else if !live {
            let Some(room) = &e.room else {
                return refuse("the message has no addressee");
            };
            if !lock(&self.0.store).rooms()?.iter().any(|(name, _)| name == room) {
                return refuse("that room is not linked to a folder here yet");
            }
            targets.push((String::new(), String::new(), PathBuf::new(), None));
        }

        let quiet: Option<i64> = match live && !e.urgent {
            true => {
                let store = lock(&self.0.store);
                let until: Vec<Option<i64>> =
                    targets.iter().map(|(id, ..)| if id == HUMAN { Ok(None) } else { store.quiet(id) }).collect::<Result<_>>()?;
                // Delivered if anyone gets it now, or else held until the first of them does.
                until.into_iter().collect::<Option<Vec<i64>>>().and_then(|all| all.into_iter().min())
            }
            false => None,
        };
        if (!live || quiet.is_some()) && lock(&self.0.store).waiting_from(&peer_id, &targets[0].0)? >= MAX_WAITING {
            return Ok(Answer::Later { seconds: 600 });
        }
        // What a person writes to a room is for the people in it too.
        if e.human && everyone {
            targets.push((HUMAN.into(), String::new(), PathBuf::new(), None));
        }
        let limits = [
            Limit { key: format!("in:{peer_id}"), cost: targets.len(), per_minute: 30, per_hour: 300 },
            Limit {
                key: format!("bytes:{peer_id}"),
                cost: targets.len() * e.text.len(),
                per_minute: BYTES_PER_MINUTE,
                per_hour: BYTES_PER_HOUR,
            },
        ];
        if limits.iter().any(|l| l.cost > l.per_hour) {
            return refuse("that is too much for the number of agents here; send it to one of them");
        }
        if !lock(&self.0.rates).allow(&limits) {
            return Ok(Answer::Later { seconds: 20 });
        }
        e.sent_at = now();
        let id = new_id("m");
        for (session, name, cwd, wake) in targets {
            e.to = Some(name).filter(|n| !n.is_empty());
            lock(&self.0.store).add_mail(&NewMail {
                id: &id,
                peer: &peer_id,
                incoming: true,
                envelope: &e,
                everyone,
                session: &session,
                cwd: &cwd.to_string_lossy(),
                state: if session == HUMAN { "handed" } else { "waiting" },
            })?;
            if let Some(wake) = wake {
                wake.notify_one();
            }
        }
        let understands = self.link(peer.id).is_some_and(|l| l.speaks() >= 3);
        Ok(match quiet {
            Some(until) if understands => Answer::Quiet { minutes: minutes_until(until) },
            None if live => Answer::Delivered,
            None if e.to.as_deref() == Some(CONTACT) && self.window_is_open() => Answer::Ok,
            _ => Answer::Stored,
        })
    }

    /// Only people and leads get through quiet mode, and another person's leads only where the user here accepted them as such.
    fn may_interrupt(&self, peer: &Peer, e: &Envelope) -> Result<bool> {
        let trust = lock(&self.0.store).trust(peer)?.unwrap_or_default();
        let given = self.link(peer.id).and_then(|l| l.agents()).unwrap_or_default();
        let lead = given.iter().any(|a| a.name == e.from && a.level.min(trust) == Level::Lead);
        let limit = Limit { key: format!("urgent:{}", peer.id), cost: 1, per_minute: 3, per_hour: 12 };
        Ok((e.human || lead) && (peer.mine || lock(&self.0.rates).allow(&[limit])))
    }

    pub(crate) fn is_quiet(&self, session: &str) -> bool {
        lock(&self.0.store).quiet(session).ok().flatten().is_some()
    }

    /// Holds messages for a while, for one session or the whole computer. `None` ends it.
    pub fn set_quiet(&self, session: Option<&str>, minutes: Option<u64>) -> Result<String> {
        let device = self.device()?;
        let (id, who) = match session {
            None => (String::new(), "this computer".to_string()),
            Some(name) => {
                let name = name.strip_suffix(&format!("@{device}")).unwrap_or(name);
                let id = lock(&self.0.sessions).iter().find(|s| s.name == name).map(|s| s.id.clone());
                (id.with_context(|| format!("there is no open session called {name} here"))?, name.to_string())
            }
        };
        ensure!(minutes.is_none_or(|m| (1..=7 * 24 * 60).contains(&m)), "quiet mode can last from a minute to 7 days");
        lock(&self.0.store).set_quiet(&id, minutes.map(|m| now() + m as i64 * 60_000))?;
        self.quiet_changed();
        self.0.quiet_set.notify_one();
        Ok(match minutes {
            Some(_) => format!("messages for {who} wait until quiet mode ends"),
            None => match lock(&self.0.store).quiet("")?.filter(|_| !id.is_empty()) {
                Some(until) => format!(
                    "{who} has no quiet time of its own any more, but the whole computer is quiet for {} more min",
                    minutes_until(until)
                ),
                None => format!("quiet mode is off for {who}"),
            },
        })
    }

    fn quiet_changed(&self) {
        for s in lock(&self.0.sessions).iter() {
            s.wake.notify_one();
        }
        self.presence_changed();
        self.locks_changed();
    }

    /// Messages that really are in front of their reader now.
    pub fn mark_read(&self, caller: &Caller, ids: &[String]) -> Result<()> {
        let (session, name) = self.with_session(caller, |s| (s.id.clone(), s.name.clone()))?;
        self.were_read(&session, &name, ids)
    }

    fn were_read(&self, session: &str, name: &str, ids: &[String]) -> Result<()> {
        let tell = lock(&self.0.store).setting("receipts")?.as_deref() != Some("off");
        if lock(&self.0.store).mark_read(session, ids, name, tell)? > 0 && tell {
            for link in lock(&self.0.links).values() {
                link.wake.notify_one();
            }
        }
        Ok(())
    }

    /// Handed to this session, but not seen in it yet.
    pub fn unread(&self, caller: &Caller) -> Result<Vec<String>> {
        let session = self.with_session(caller, |s| s.id.clone())?;
        // Asked at the end of every turn, so this is also a sign that the session is at work.
        self.keep_issues(&session)?;
        lock(&self.0.store).unread(&session)
    }

    /// How many were deleted, and whether their text is gone from the files already.
    pub fn forget(&self, what: &Forget) -> Result<(usize, bool)> {
        if let Forget::OlderThan { days } = what {
            ensure!((0..=3650).contains(days), "that is not a number of days");
        }
        if let Forget::With { computer } = what {
            ensure!(
                lock(&self.0.store).peers()?.iter().any(|p| p.name == *computer),
                "there is no paired computer called {computer}"
            );
        }
        lock(&self.0.store).forget(what)
    }

    fn sender_of(&self, mail: &Mail, reader: Level) -> Result<Option<Sender>> {
        if mail.peer == LOCAL {
            let from = lock(&self.0.sessions)
                .iter()
                .find(|s| s.answers_to(&mail.envelope.from))
                .map(|s| s.level)
                .filter(|_| !mail.envelope.human);
            return Ok(Some(Sender {
                device: None,
                person: self.person()?,
                mine: true,
                say: from.map_or(Ordering::Equal, |l| l.cmp(&reader)),
            }));
        }
        let peers = lock(&self.0.store).peers()?;
        let Some(peer) = peers.into_iter().find(|p| p.id.to_string() == mail.peer) else { return Ok(None) };
        let say = if mail.envelope.human { Ordering::Equal } else { self.say_of(&peer, &mail.envelope.from, reader)? };
        Ok(Some(Sender { device: Some(peer.name), person: peer.person, mine: peer.mine, say }))
    }

    async fn deliver_loop(self, wake: Arc<Notify>) {
        let mut pause = Duration::from_secs(1);
        loop {
            wake.notified().await;
            loop {
                let state = lock(&self.0.sessions).iter_mut().find(|s| Arc::ptr_eq(&s.wake, &wake)).map(|s| {
                    // Kinwire's own news waits for the end of quiet mode as well.
                    let notices = if self.is_quiet(&s.id) { Vec::new() } else { std::mem::take(&mut s.notices) };
                    (s.saved(), s.room.clone(), notices)
                });
                let Some((SavedSession { id, name, cwd, socket: Some(socket), .. }, room, notices)) = state else { return };
                let told = match notices.is_empty() {
                    true => Ok(()),
                    false => deliver::post(&socket, "kinwire", &format!("[kinwire notice] {}", notices.join("\n"))).await,
                };
                if told.is_err()
                    && let Some(s) = lock(&self.0.sessions).iter_mut().find(|s| Arc::ptr_eq(&s.wake, &wake))
                {
                    // Before whatever came in meanwhile.
                    s.notices.splice(0..0, notices);
                }
                let sent = match told {
                    Ok(()) => self.deliver_batch(&id, &name, &cwd, room.as_deref(), &socket).await,
                    Err(error) => Err(error),
                };
                match sent {
                    Ok(0) => {
                        pause = Duration::from_secs(1);
                        break;
                    }
                    Ok(_) => tokio::time::sleep(PACE).await,
                    Err(error) => {
                        tracing::warn!("could not reach session {name}: {error:#}");
                        if !socket.exists() {
                            let _ = self.unregister(&id);
                            return;
                        }
                        tokio::time::sleep(pause).await;
                        pause = (pause * 2).min(Duration::from_secs(10));
                    }
                }
            }
        }
    }

    /// Takes what may be shown now. Access is checked again here, because it can change while mail waits.
    fn claim(&self, session: &str, cwd: &Path, room: Option<&str>) -> Result<Vec<Mail>> {
        let store = lock(&self.0.store);
        let peers = store.peers()?;
        let quiet = store.quiet(session)?.is_some();
        let mut size = 0;
        let mail: Vec<Mail> = store
            .waiting(session, room)?
            .into_iter()
            .filter(|m| !quiet || m.envelope.urgent)
            .filter(|m| {
                let place = m.envelope.room.as_deref();
                m.peer == LOCAL
                    || peers
                        .iter()
                        .any(|p| p.id.to_string() == m.peer && !p.paused && p.may_use(place) && (p.mine || place == room))
            })
            .take(20)
            .take_while(|m| {
                let first = size == 0;
                size += m.envelope.text.len();
                first || size <= MAX_BATCH
            })
            .collect();
        let seqs: Vec<i64> = mail.iter().map(|m| m.seq).collect();
        store.claim(&seqs, session, &cwd.to_string_lossy())?;
        Ok(mail)
    }

    async fn deliver_batch(&self, session: &str, name: &str, cwd: &Path, room: Option<&str>, socket: &Path) -> Result<usize> {
        let mail = self.claim(session, cwd, room)?;
        let seqs: Vec<i64> = mail.iter().map(|m| m.seq).collect();
        let here = self.device()?;
        let me = lock(&self.0.sessions).iter().find(|s| s.id == session).map(|s| s.level).unwrap_or_default();
        let mut parts = Vec::new();
        let mut from = String::new();
        for m in &mail {
            if let Some(sender) = self.sender_of(m, me)? {
                if from.is_empty() {
                    from = deliver::address(&m.envelope.from, &sender, &here);
                }
                parts.push(deliver::render(m, &sender, &here));
            }
        }
        if !parts.is_empty() {
            if parts.len() > 1 {
                from = format!("{from} and others");
            }
            if let Err(error) = deliver::post(socket, &from, &parts.join("\n\n")).await {
                lock(&self.0.store).give_back(&seqs)?;
                return Err(error);
            }
        }
        lock(&self.0.store).hand_over(&seqs, session, name)?;
        Ok(seqs.len())
    }

    fn letter(&self, mail: Mail) -> Result<Letter> {
        let here = self.device()?;
        let sender = self.sender_of(&mail, Level::default())?;
        let other = match &sender {
            Some(s) => s.device.clone().unwrap_or_else(|| here.clone()),
            None => "removed".into(),
        };
        let e = mail.envelope;
        let mine = mail.incoming && mail.peer == LOCAL && e.human;
        let everyone = e.room.as_ref().filter(|_| mail.everyone).map(|r| format!("#{r}"));
        let answer_to = match (&sender, mail.incoming && !mine) {
            (None, _) => String::new(),
            (_, true) => format!("{}@{other}", e.from),
            (_, false) => everyone.unwrap_or_else(|| format!("{}@{other}", e.to.as_deref().unwrap_or_default())),
        };
        let target = e.to.filter(|_| !mail.everyone).or_else(|| e.room.as_ref().map(|r| format!("#{r}"))).unwrap_or_default();
        let human = match (e.human, &sender, mail.incoming) {
            (false, ..) => None,
            (_, Some(s), true) => Some(s.person.clone()),
            // Never the person here, whose word counts for more.
            (_, None, true) => Some(UNPAIRED.to_string()),
            _ => Some(self.person()?),
        };
        let (from, to) = match mail.incoming {
            true => (format!("{}@{other}", e.from), target),
            false => (e.from, format!("{target}@{other}")),
        };
        Ok(Letter {
            seq: mail.seq,
            id: mail.id,
            from,
            person: match sender {
                None if mail.incoming => Some(UNPAIRED.into()),
                sender => sender.filter(|s| !s.mine && mail.incoming).map(|s| s.person),
            },
            answer_to,
            to,
            room: e.room,
            reply_to: e.reply_to,
            text: guard::clean(&e.text),
            sent_at: e.sent_at,
            state: mail.state,
            note: if mail.peer == LOCAL { String::new() } else { mail.note },
            incoming: mail.incoming,
            human,
            to_human: mail.incoming && mail.session == HUMAN,
            urgent: e.urgent,
            read_at: mail.read_at,
            readers: mail.readers,
        })
    }

    /// With `sent`, what this session wrote and what became of it.
    pub fn inbox(&self, caller: &Caller, limit: u32, sent: bool) -> Result<Vec<Letter>> {
        let (session, room) = self.with_session(caller, |s| (s.saved(), s.room.clone()))?;
        let limit = limit.clamp(1, 50);
        if sent {
            let mail = lock(&self.0.store).sent_by(&session.id, limit)?;
            return mail.into_iter().map(|m| self.letter(m)).collect();
        }
        if session.socket.is_none() {
            let seqs: Vec<i64> = self.claim(&session.id, &session.cwd, room.as_deref())?.iter().map(|m| m.seq).collect();
            lock(&self.0.store).hand_over(&seqs, &session.id, &session.name)?;
        }
        let mail = lock(&self.0.store).inbox(&session.id, limit)?;
        let mail: Vec<Mail> = mail.into_iter().filter(|m| matches!(m.state.as_str(), "handed" | "handing")).collect();
        let ids: Vec<String> = mail.iter().filter(|m| m.read_at == 0).map(|m| m.id.clone()).collect();
        self.were_read(&session.id, &session.name, &ids)?;
        mail.into_iter().map(|m| self.letter(m)).collect()
    }

    /// What a session without an inbox of its own is told by its hooks: news of Kinwire, then what others wrote.
    pub fn collect(&self, caller: &Caller) -> Result<Vec<String>> {
        let (session, room, level, notices) = self.with_session(caller, |s| {
            let notices = if self.is_quiet(&s.id) { Vec::new() } else { std::mem::take(&mut s.notices) };
            (s.saved(), s.room.clone(), s.level, notices)
        })?;
        self.keep_issues(&session.id)?;
        let here = self.device()?;
        let mail = self.claim(&session.id, &session.cwd, room.as_deref())?;
        let mut parts = Vec::new();
        if !notices.is_empty() {
            parts.push(format!("[kinwire notice] {}", notices.join("\n")));
        }
        for m in &mail {
            parts.extend(self.sender_of(m, level)?.map(|sender| deliver::render(m, &sender, &here)));
        }
        let seqs: Vec<i64> = mail.iter().map(|m| m.seq).collect();
        lock(&self.0.store).hand_over(&seqs, &session.id, &session.name)?;
        let ids: Vec<String> = mail.into_iter().map(|m| m.id).collect();
        self.were_read(&session.id, &session.name, &ids)?;
        Ok(parts)
    }

    pub fn log(&self, limit: u32) -> Result<Vec<Letter>> {
        let mail = lock(&self.0.store).log(limit.clamp(1, 1000))?;
        mail.into_iter().map(|m| self.letter(m)).collect()
    }

    pub fn save_room(&self, name: &str, path: &Path) -> Result<()> {
        ensure!(guard::is_slug(name), "a room name can use a-z, 0-9, - and _, up to 32 characters");
        let path = path.canonicalize().with_context(|| format!("there is no folder {}", path.display()))?;
        ensure!(path.is_dir(), "{} is not a folder", path.display());
        let home = std::env::home_dir().and_then(|h| h.canonicalize().ok());
        ensure!(
            path.parent().is_some() && home.is_none_or(|h| !h.starts_with(&path)),
            "that folder holds everything you have; link one project instead"
        );
        lock(&self.0.store).save_room(name, &path)?;
        self.refresh_rooms()
    }

    pub fn remove_room(&self, name: &str) -> Result<()> {
        ensure!(lock(&self.0.store).remove_room(name)?, "there is no room called {name}");
        self.refresh_rooms()
    }

    pub fn rooms(&self) -> Result<Vec<(String, PathBuf)>> {
        lock(&self.0.store).rooms()
    }

    pub fn configure(&self, key: &str, value: &str) -> Result<()> {
        match key {
            "device" => ensure!(guard::is_slug(value), "a computer name can use a-z, 0-9, - and _, up to 32 characters"),
            "person" => {
                ensure!(guard::person(value) == value, "a name can use letters, digits, spaces and - ' ., up to 32 characters")
            }
            "network" => drop(Network::parse(value)?),
            "show-rooms" => ensure!(value.split_whitespace().all(guard::is_slug), "show-rooms is a list of room names"),
            "locks" => ensure!(matches!(value, "auto" | "manual" | "off"), "locks can be auto, manual or off"),
            "lock-scope" => ensure!(matches!(value, "project" | "branch"), "lock-scope can be project or branch"),
            "receipts" => ensure!(matches!(value, "on" | "off"), "receipts can be on or off"),
            "keep-days" => {
                ensure!(value.parse().is_ok_and(|d: u64| (1..=365).contains(&d)), "keep-days is a number from 1 to 365")
            }
            "level" => drop(Level::parse(value)?),
            "lock-minutes" => {
                ensure!(value.parse().is_ok_and(|m: u64| (1..=480).contains(&m)), "lock-minutes is a number from 1 to 480")
            }
            "coauthor" => {
                ensure!(matches!(value, "off" | "helped" | "everyone"), "coauthor can be off, helped or everyone")
            }
            "coauthor-hours" => {
                ensure!(value.parse().is_ok_and(|h: u64| (1..=168).contains(&h)), "coauthor-hours is a number from 1 to 168")
            }
            "help" => ensure!(crate::jobs::HELPS.contains(&value), "help can be off, asked or idle"),
            "help-after" => {
                ensure!(value.parse().is_ok_and(|m: u64| (1..=720).contains(&m)), "help-after is a number from 1 to 720")
            }
            "contact" => {
                let name = match value {
                    "" | "off" => String::new(),
                    name => providers::parse(name)?.handle(),
                };
                let store = lock(&self.0.store);
                store.set(key, &name)?;
                // The next one begins anew, as only its own agent knows a conversation.
                store.unset(CONTACT_SESSION)?;
                drop(store);
                self.presence_changed();
                return Ok(());
            }
            "account-switch" => drop(crate::switch::parse_mode(value)?),
            "account-spares" => {
                let names = crate::switch::parse_spares(value)?;
                lock(&self.0.store).set(key, &names)?;
                return Ok(());
            }
            "account-models" => {
                let names = crate::switch::parse_models(value)?;
                lock(&self.0.store).set(key, &names)?;
                return Ok(());
            }
            _ => bail!("there is no setting called {key}"),
        }
        lock(&self.0.store).set(key, value)?;
        if key == "locks" || key == "lock-scope" {
            self.apply_lock_settings()?;
        }
        if key.starts_with("help") {
            *lock(&self.0.helped) = self.helping()?;
            self.presence_changed();
        }
        if (key, value) == ("receipts", "off") {
            lock(&self.0.store).no_receipts()?;
        }
        if key == "keep-days" {
            lock(&self.0.store).prune()?;
        }
        if key == "level" {
            let level = Level::parse(value)?;
            for s in lock(&self.0.sessions).iter_mut() {
                if lock(&self.0.store).level(&s.id)?.is_none() {
                    s.level = level;
                }
            }
            self.presence_changed();
        }
        Ok(())
    }

    /// A setting for one room only. `None` goes back to what counts everywhere.
    pub fn configure_room(&self, room: &str, key: &str, value: Option<&str>) -> Result<()> {
        ensure!(
            matches!(key, "locks" | "lock-minutes" | "lock-scope" | "account" | "account-switch"),
            "{key} is not a setting of single rooms; locks, lock-minutes, lock-scope, account and account-switch are"
        );
        ensure!(self.rooms()?.iter().any(|(n, _)| n == room), "there is no room called {room} here");
        if let Some(value) = value {
            let fine = match key {
                "locks" => matches!(value, "auto" | "manual" | "off"),
                "lock-scope" => matches!(value, "project" | "branch"),
                "account" => {
                    let login = providers::parse(value)?;
                    // The usual Claude account is what a room without a choice has.
                    let key = Some(login.key()).filter(|k| !k.is_empty());
                    return lock(&self.0.store).set_room(room, "account", key.as_deref());
                }
                "account-switch" => crate::switch::parse_mode(value).is_ok(),
                _ => value.parse().is_ok_and(|m: u64| (1..=480).contains(&m)),
            };
            ensure!(fine, "{key} cannot be {value}");
        }
        lock(&self.0.store).set_room(room, key, value)?;
        self.apply_lock_settings()
    }

    /// The account `kinwire open` opens for this folder. Switching never rewrites the room's preferred account.
    pub fn account_for(&self, folder: &Path) -> Result<Opening> {
        self.account_for_model(folder, "")
    }

    /// The same, for a session that already has a model.
    pub fn account_for_model(&self, folder: &Path, model: &str) -> Result<Opening> {
        let room = self.room_for(folder)?;
        let store = lock(&self.0.store);
        let named = match &room {
            Some(room) => store.room_setting(room, "account")?,
            None => None,
        };
        let preferred = named.clone().unwrap_or_default();
        let mode = match &room {
            Some(room) => store.room_setting(room, "account-switch")?,
            None => store.setting("account-switch")?,
        }
        .unwrap_or_else(|| "off".into());
        let spares = store.setting("account-spares")?.unwrap_or_default();
        let models = store.setting("account-models")?.unwrap_or_default();
        drop(store);
        let pick = crate::switch::pick_here_with(&preferred, model, &mode, &spares, &models, &self.plans_here());
        let clear_model = pick.login != preferred && crate::switch::other_provider(&preferred, &pick.login);
        let model = if clear_model {
            String::new()
        } else if pick.model != model {
            pick.model
        } else {
            String::new()
        };
        Ok(Opening {
            room,
            preferred,
            named: named.is_some(),
            login: pick.login,
            why: pick.why,
            blocked: pick.blocked,
            over: pick.over,
            model,
            clear_model,
        })
    }

    pub fn settings(&self) -> Result<Settings> {
        let credit = self.my_credit()?;
        let store = lock(&self.0.store);
        let text = |key: &str, default: &str| anyhow::Ok(store.setting(key)?.unwrap_or_else(|| default.into()));
        Ok(Settings {
            locks: text("locks", "auto")?,
            lock_minutes: text("lock-minutes", "10")?.parse().unwrap_or(10),
            coauthor: text("coauthor", "off")?,
            coauthor_hours: text("coauthor-hours", "4")?.parse().unwrap_or(4),
            network: text("network", "public")?,
            level: Level::parse(&text("level", "member")?)?,
            lock_scope: text("lock-scope", "project")?,
            receipts: text("receipts", "on")? != "off",
            keep_days: text("keep-days", "30")?.parse().unwrap_or(30),
            quiet_until: store.quiet("")?.unwrap_or(0),
            show_rooms: text("show-rooms", "")?.split_whitespace().map(String::from).collect(),
            account_switch: text("account-switch", "off")?,
            account_spares: text("account-spares", "")?,
            account_models: text("account-models", "")?,
            help: text("help", "off")?,
            help_after: text("help-after", "10")?.parse().unwrap_or(10),
            contact: text("contact", "")?,
            credit,
        })
    }

    pub fn letter_text(&self, seq: i64) -> Result<Option<Letter>> {
        let mail = lock(&self.0.store).letter(seq)?;
        if let Some(m) = mail.as_ref().filter(|m| m.incoming && m.session == HUMAN && m.read_at == 0) {
            self.were_read(HUMAN, HUMAN, std::slice::from_ref(&m.id))?;
        }
        mail.map(|m| self.letter(m)).transpose()
    }

    /// Every open agent on every computer, as the person here sees them.
    fn everyone(&self) -> Result<Vec<Seen>> {
        let device = self.device()?;
        let steps = lock(&self.0.steps).clone();
        let of = |key: String| steps.get(&key).cloned().unwrap_or_default();
        let mut agents: Vec<Seen> = lock(&self.0.sessions)
            .iter()
            .map(|s| Seen {
                steps: of(s.id.clone()),
                address: format!("{}@{device}", s.name),
                person: None,
                agent: s.public(self.is_quiet(&s.id)),
                session: Some(s.id.clone()),
            })
            .collect();
        let peers = lock(&self.0.store).peers()?;
        for peer in peers.into_iter().filter(|p| !p.paused) {
            let trust = lock(&self.0.store).trust(&peer)?.unwrap_or_default();
            let list = self.link(peer.id).and_then(|l| l.agents()).unwrap_or_default();
            agents.extend(list.into_iter().map(|agent| Seen {
                steps: of(format!("{}/{}", peer.id, agent.name)),
                address: format!("{}@{}", agent.name, peer.name),
                person: (!peer.mine).then(|| peer.person.clone()),
                agent: Agent { level: agent.level.min(trust), ..agent },
                session: None,
            }));
        }
        Ok(agents)
    }

    pub fn overview(&self) -> Result<Overview> {
        let mut letters = self.log(200)?;
        for l in &mut letters {
            l.text = guard::one_line(&l.text, 300);
        }
        let room_settings = lock(&self.0.store).room_settings()?;
        let contact_waits = !lock(&self.0.store).waiting(CONTACT, None)?.is_empty();
        Ok(Overview {
            person: self.person()?,
            fingerprint: self.id().fmt_short().to_string(),
            agents: self.everyone()?,
            peers: self.peers()?,
            rooms: self.rooms()?,
            locks: self.locks()?,
            claims: self.claims()?,
            runs: self.runs()?,
            jobs: self.jobs()?,
            helpers: self.helpers()?,
            clusters: self.clusters()?,
            has: self.has(),
            waiting: self.kept_waiting()?,
            speaks: crate::wire::SPEAKS,
            contact_waits,
            credits: self.credits()?,
            settings: self.settings()?,
            room_settings,
            last_paired: lock(&self.0.last_paired).clone(),
            letters,
            device: self.device()?,
        })
    }

    pub(crate) fn presence_changed(&self) {
        self.refresh_status();
        self.tell_presence();
    }

    fn tell_presence(&self) {
        for link in lock(&self.0.links).values() {
            link.hello_due.store(true, std::sync::atomic::Ordering::Relaxed);
            link.wake.notify_one();
        }
    }

    async fn housekeeping(self) {
        let mut addr = self.0.endpoint.addr();
        let mut quiet = lock(&self.0.store).quiets().unwrap_or_default();
        let tick = Duration::from_secs(15);
        let mut next = tokio::time::Instant::now() + tick;
        while !self.0.endpoint.is_closed() {
            // Quiet mode ends on time, and the rest is looked at every now and then.
            let ends = quiet
                .iter()
                .map(|(_, until)| *until)
                .min()
                .map_or(tick, |until| Duration::from_millis((until - now()).max(0) as u64 + 20));
            tokio::select! {
                _ = tokio::time::sleep(ends.min(next.saturating_duration_since(tokio::time::Instant::now()))) => {}
                _ = self.0.quiet_set.notified() => {}
            }
            let current = lock(&self.0.store).quiets().unwrap_or_default();
            if std::mem::replace(&mut quiet, current).len() > quiet.len() {
                self.quiet_changed();
            }
            if tokio::time::Instant::now() < next {
                continue;
            }
            next = tokio::time::Instant::now() + tick;
            let gone: Vec<String> = lock(&self.0.sessions)
                .iter()
                .filter(|s| s.pid.is_some_and(|pid| !alive(pid)) || s.socket.as_ref().is_some_and(|p| !p.exists()))
                .map(|s| s.id.clone())
                .collect();
            for id in gone {
                let _ = self.unregister(&id);
            }
            let current = self.0.endpoint.addr();
            if current != addr {
                addr = current;
                self.presence_changed();
            }
            self.expire_invites();
            self.locks_changed();
            self.renew_locks();
            self.status_changed();
            if let Err(error) = tokio::task::block_in_place(|| self.look_whether_idle()) {
                tracing::error!("could not look after the tasks: {error:#}");
            }
            if let Err(error) = self.tidy_runs() {
                tracing::error!("could not tidy up the test runs: {error:#}");
            }
            let _ = lock(&self.0.store).prune();
        }
    }
}

const UNPAIRED: &str = "someone no longer paired";

/// When the quiet mode ends that a message sent from here waits for.
pub fn held_until(l: &Letter) -> Option<i64> {
    l.note.strip_prefix(QUIET_NOTE)?.parse().ok()
}

fn held(minutes: u32) -> String {
    format!("held: they want quiet for {minutes} more min, and get it then")
}

/// What the person agrees to when they give another person's agents more say.
pub fn more_say(person: &str, level: Level) -> String {
    let who = match level {
        Level::Lead => format!("Agents that {person} makes a lead"),
        _ => format!("Agents of {person}"),
    };
    let whom = if level == Level::Lead { "your members and helpers" } else { "your helpers" };
    format!(
        "{who} could then decide what {whom} do in the shared rooms, and take over their file locks. They still could not approve anything for you."
    )
}

pub(crate) fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let short = base[..base.len().min(28)].trim_end_matches('-');
    (2..).map(|n| format!("{short}-{n}")).find(|name| !taken(name)).expect("numbers do not run out")
}

/// The path inside the project, the same on every computer and in every worktree that lies in the folder.
pub(crate) fn shared_path(file: &str, cwd: &Path, base: &Path) -> Result<String> {
    let (full, base) = (absolute(file, cwd), real(base));
    let full = outside_worktree(&full, &base).unwrap_or(full);
    let inside = full.strip_prefix(&base).ok().with_context(|| format!("{file} is outside this project"))?;
    let text = inside.to_str().context("the file's name is not valid text")?;
    Ok(if text.is_empty() { ".".into() } else { text.into() })
}

fn absolute(file: &str, cwd: &Path) -> PathBuf {
    let mut full = PathBuf::new();
    for part in cwd.join(file.trim()).components() {
        match part {
            Component::ParentDir => drop(full.pop()),
            Component::CurDir => {}
            part => full.push(part),
        }
    }
    real(&full)
}

/// Which copy of the project a file is in, and the branch checked out there. No branch when git is in the middle of something,
/// or when the file belongs to a repository of its own inside the project: then its locks count everywhere.
pub(crate) fn branch_of(file: &str, cwd: &Path, base: &Path) -> (Option<String>, Option<String>) {
    let repository = |path: &Path| path.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf);
    let git_folder = |top: &Path| {
        let git = top.join(".git");
        match git.is_dir() {
            true => Some(git),
            false => Some(real(&top.join(std::fs::read_to_string(&git).ok()?.trim().strip_prefix("gitdir:")?.trim()))),
        }
    };
    let Some(top) = repository(&absolute(file, cwd)) else { return (None, None) };
    let tree = Some(top.to_string_lossy().into_owned());
    let Some(git) = git_folder(&top) else { return (None, tree) };
    let base = real(base);
    let outer =
        top.parent().and_then(repository).filter(|outer| outer.starts_with(&base) || Some(outer) == repository(&base).as_ref());
    if let Some(outer) = outer {
        let worktrees = git_folder(&outer).map(|g| g.join("worktrees"));
        if worktrees.is_none_or(|w| !git.starts_with(real(&w))) {
            return (None, tree);
        }
    }
    let head = std::fs::read_to_string(git.join("HEAD")).unwrap_or_default();
    let branch = head.trim().strip_prefix("ref: refs/heads/").filter(|b| *b != ".invalid").map(String::from);
    (branch, tree)
}

/// Follows links in the part that exists; a file about to be created does not yet.
fn real(path: &Path) -> PathBuf {
    for dir in path.ancestors() {
        if let Ok(found) = dir.canonicalize() {
            return found.join(path.strip_prefix(dir).unwrap_or(Path::new("")));
        }
    }
    path.to_path_buf()
}

fn outside_worktree(full: &Path, base: &Path) -> Option<PathBuf> {
    let top = full.ancestors().skip(1).take_while(|d| d.starts_with(base)).find(|d| d.join(".git").exists())?;
    let pointer = std::fs::read_to_string(top.join(".git")).ok()?;
    let git = real(&top.join(pointer.trim().strip_prefix("gitdir:")?.trim()));
    let main = git.parent().filter(|p| p.ends_with(".git/worktrees"))?.parent()?.parent()?;
    main.starts_with(base).then(|| main.join(full.strip_prefix(top).unwrap_or(full)))
}

pub(crate) fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (Path::new(a), Path::new(b));
    a == Path::new(".") || b == Path::new(".") || a.starts_with(b) || b.starts_with(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_project() {
        let (cwd, base) = (Path::new("/p/app/src"), Path::new("/p/app"));
        assert_eq!(shared_path("net/mod.rs", cwd, base).unwrap(), "src/net/mod.rs");
        assert_eq!(shared_path("/p/app/README.md", cwd, base).unwrap(), "README.md");
        assert_eq!(shared_path("../..", cwd, Path::new("/p")).unwrap(), ".");
        assert!(shared_path("/etc/passwd", cwd, base).is_err());
        assert!(shared_path("../../other/x", cwd, base).is_err());
    }

    #[test]
    fn overlaps_follow_folders() {
        assert!(overlap("src/net", "src/net/mod.rs") && overlap("a.rs", "a.rs") && overlap(".", "x"));
        assert!(!overlap("src/net", "src/network.rs"));
    }

    #[test]
    fn names_get_numbers() {
        assert_eq!(free_name("api", |_| false), "api");
        let long = "abcdefghijklmnopqrstuvwxyz0-xyz";
        assert!(guard::is_slug(&free_name(long, |n| n == long)));
        assert_eq!(free_name("api", |n| n == "api" || n == "api-2"), "api-3");
    }
}
