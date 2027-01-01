use crate::home::{Home, private};
use crate::net::{Paired, PeerChange, PeerStatus};
use crate::node::{Caller, Letter, Me, Node, Receipt, Who};
use crate::runs::{Plan, Report};
use crate::store::Forget;
use crate::wire::{Credit, Level, Turn};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;

const MAX_REQUEST: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    // Fields added later have a default: sessions opened before an update go on with the old program.
    Register(Caller),
    Unregister {
        session: String,
    },
    Who(Caller),
    Send {
        caller: Caller,
        to: Option<String>,
        text: String,
        reply_to: Option<String>,
        #[serde(default)]
        urgent: bool,
    },
    Say {
        to: Option<String>,
        text: String,
        reply_to: Option<String>,
        #[serde(default)]
        urgent: bool,
    },
    Inbox {
        caller: Caller,
        limit: u32,
        #[serde(default)]
        sent: bool,
    },
    MarkRead {
        caller: Caller,
        ids: Vec<String>,
    },
    Unread {
        caller: Caller,
    },
    /// Everything that waits for a session whose agent has no inbox. It counts as read.
    Collect {
        caller: Caller,
    },
    Quiet {
        session: Option<String>,
        minutes: Option<u64>,
    },
    Forget {
        what: Forget,
    },
    ConfigureRoom {
        room: String,
        key: String,
        value: Option<String>,
    },
    Announce {
        caller: Caller,
        working_on: Option<String>,
        files: Option<Vec<String>>,
        name: Option<String>,
        #[serde(default)]
        waiting_for: Option<String>,
    },
    Turn {
        caller: Caller,
        turn: Turn,
    },
    WrittenIn {
        caller: Caller,
        path: PathBuf,
    },
    /// What a session’s status line was told.
    StatusLine {
        caller: Caller,
        login: String,
        line: Box<crate::usage::Line>,
    },
    Usage,
    /// This computer and the others of the person: what they are made of and how busy they are.
    Machines,
    HandWork {
        caller: Option<Caller>,
        to: String,
        /// The coding agent that is to do it.
        #[serde(default)]
        with: String,
        text: String,
        #[serde(default)]
        room: Option<String>,
    },
    /// The window asks what it is to begin.
    TakeJobs,
    JobNow {
        id: String,
        state: String,
        note: String,
        session: Option<String>,
    },
    DropJob {
        id: String,
    },
    AccountFor {
        folder: PathBuf,
        /// The model the session would use, so a model limit can choose another.
        #[serde(default)]
        model: String,
    },
    Session {
        address: String,
        at: Option<u64>,
        back: bool,
    },
    Status,
    Configure {
        key: String,
        value: String,
    },
    Invite {
        mine: bool,
        rooms: Vec<String>,
        minutes: i64,
    },
    Join {
        code: String,
    },
    SaveCluster {
        name: String,
        computers: Vec<String>,
    },
    RemoveCluster {
        name: String,
    },
    InviteToCluster {
        name: String,
        count: usize,
        minutes: i64,
    },
    /// The long code behind a short one.
    OpenCode {
        code: String,
    },
    Peers,
    ChangePeer {
        name: String,
        change: PeerChange,
    },
    Rooms,
    SaveRoom {
        name: String,
        path: PathBuf,
    },
    RemoveRoom {
        name: String,
    },
    Ping {
        name: String,
        count: usize,
    },
    Log {
        limit: u32,
    },
    Letter {
        seq: i64,
    },
    Lock {
        caller: Caller,
        files: Vec<String>,
        why: Option<String>,
        minutes: Option<u64>,
        #[serde(default)]
        take_over: bool,
    },
    Unlock {
        caller: Caller,
        files: Option<Vec<String>>,
    },
    BeforeEdit {
        caller: Caller,
        file: String,
    },
    ClaimIssue {
        caller: Caller,
        issue: String,
        title: Option<String>,
        take_over: bool,
    },
    ReleaseIssue {
        caller: Caller,
        issue: Option<String>,
    },
    Claims,
    PlanRun {
        caller: Option<Caller>,
        plan: Box<Plan>,
    },
    Runs {
        caller: Option<Caller>,
    },
    Report {
        caller: Option<Caller>,
        report: Box<Report>,
    },
    RemoveRun {
        run: String,
    },
    Locks,
    BreakLock {
        id: String,
    },
    SetLevel {
        session: String,
        level: Level,
    },
    SetTrust {
        computer: String,
        level: Option<Level>,
    },
    Settings,
    SetCredit {
        credit: Option<Credit>,
    },
    Credits,
    AllowCredit {
        computer: String,
        credit: Credit,
        allowed: bool,
    },
    CreditFor {
        top: PathBuf,
        caller: Option<Caller>,
    },
    Overview,
    Stop,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub device: String,
    pub person: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Code {
    /// Easy to type. Missing where the two computers could not find each other by it.
    pub short: Option<String>,
    pub long: String,
}

pub type Registered = Me;
pub type Seen = Who;
pub type Receipts = Vec<Receipt>;
pub type Letters = Vec<Letter>;
pub type Overlaps = Vec<(String, String)>;
pub type Peers = Vec<PeerStatus>;
pub type Joined = Paired;
pub type Rooms = Vec<(String, PathBuf)>;
/// The kind of path, then round trips in microseconds.
pub type Pings = (String, Vec<u64>);

async fn run(node: &Node, request: Request, stop: &Notify) -> Result<Value> {
    fn json(value: impl Serialize) -> Result<Value> {
        Ok(serde_json::to_value(value)?)
    }
    match request {
        Request::Register(caller) => json(node.register(caller)?),
        Request::Unregister { session } => json(node.unregister(&session)?),
        Request::Who(caller) => json(node.who(&caller)?),
        Request::Send { caller, to, text, reply_to, urgent } => json(node.send(&caller, to, text, reply_to, urgent).await?),
        Request::Say { to, text, reply_to, urgent } => json(node.say(to, text, reply_to, urgent).await?),
        Request::Inbox { caller, limit, sent } => json(node.inbox(&caller, limit, sent)?),
        Request::MarkRead { caller, ids } => json(node.mark_read(&caller, &ids)?),
        Request::Unread { caller } => json(node.unread(&caller)?),
        Request::Collect { caller } => json(node.collect(&caller)?),
        Request::Quiet { session, minutes } => json(node.set_quiet(session.as_deref(), minutes)?),
        Request::Forget { what } => json(node.forget(&what)?),
        Request::ConfigureRoom { room, key, value } => json(node.configure_room(&room, &key, value.as_deref())?),
        Request::Announce { caller, working_on, files, name, waiting_for } => {
            json(node.announce(&caller, working_on, files, name, waiting_for)?)
        }
        Request::WrittenIn { caller, path } => json(node.written_in(&caller, path)?),
        Request::StatusLine { caller, login, line } => json(node.status_line(&caller, &login, &line)?),
        Request::AccountFor { folder, model } => json(node.account_for_model(&folder, &model)?),
        Request::Usage => json(node.usage().await?),
        Request::Machines => json(node.machines().await?),
        Request::HandWork { caller, to, with, text, room } => json(node.hand_work(caller.as_ref(), &to, &with, &text, room)?),
        Request::TakeJobs => json(node.take_jobs()?),
        Request::JobNow { id, state, note, session } => json(node.job_now(&id, &state, &note, session.as_deref())?),
        Request::DropJob { id } => json(node.drop_job(&id)?),
        Request::Session { address, at, back } => json(node.session_page(&address, at, back).await?),
        Request::Turn { caller, turn } => json(node.turned(&caller, turn)?),
        Request::Status => json(Status {
            version: env!("CARGO_PKG_VERSION").into(),
            device: node.device()?,
            person: node.person()?,
            fingerprint: node.id().fmt_short().to_string(),
        }),
        Request::Configure { key, value } => json(node.configure(&key, &value)?),
        Request::Invite { mine, rooms, minutes } => {
            let invite = node.invite(mine, rooms, minutes).await?;
            json(Code { short: node.shorten(&invite).await?, long: invite.encode()? })
        }
        Request::SaveCluster { name, computers } => json(node.save_cluster(&name, &computers)?),
        Request::RemoveCluster { name } => json(node.remove_cluster(&name)?),
        Request::InviteToCluster { name, count, minutes } => {
            let invite = node.invite_to_cluster(&name, count, minutes).await?;
            json(Code { short: node.shorten(&invite).await?, long: invite.encode()? })
        }
        Request::OpenCode { code } => json(node.open_code(&code).await?.encode()?),
        Request::Join { code } => json(node.join(&code).await?),
        Request::Peers => json(node.peers()?),
        Request::ChangePeer { name, change } => json(node.change_peer(&name, change)?),
        Request::Rooms => json(node.rooms()?),
        Request::SaveRoom { name, path } => json(node.save_room(&name, &path)?),
        Request::RemoveRoom { name } => json(node.remove_room(&name)?),
        Request::Ping { name, count } => {
            let (path, times) = node.ping(&name, count).await?;
            json((path, times.iter().map(|t| t.as_micros() as u64).collect::<Vec<_>>()))
        }
        Request::Log { limit } => json(node.log(limit)?),
        Request::Letter { seq } => json(node.letter_text(seq)?),
        Request::Lock { caller, files, why, minutes, take_over } => {
            json(node.lock_files(&caller, &files, why, minutes, take_over).await?)
        }
        Request::SetLevel { session, level } => json(node.set_level(&session, level)?),
        Request::SetTrust { computer, level } => json(node.set_trust(&computer, level)?),
        Request::Unlock { caller, files } => json(node.unlock_files(&caller, files.as_deref())?),
        Request::BeforeEdit { caller, file } => json(node.before_edit(&caller, &file).await?),
        Request::ClaimIssue { caller, issue, title, take_over } => {
            json(node.claim_issue(&caller, &issue, title, take_over).await?)
        }
        Request::ReleaseIssue { caller, issue } => json(node.release_issue(&caller, issue.as_deref())?),
        Request::Claims => json(node.claims()?),
        Request::PlanRun { caller, plan } => json(node.plan_run(caller.as_ref(), *plan).await?),
        Request::Runs { caller: Some(caller) } => json(node.runs_in(&caller)?),
        Request::Runs { caller: None } => json((String::new(), node.runs()?)),
        Request::Report { caller, report } => json(node.report(caller.as_ref(), *report).await?),
        Request::RemoveRun { run } => json(node.remove_run(&run)?),
        Request::Locks => json(node.locks()?),
        Request::BreakLock { id } => json(node.break_lock(&id)?),
        Request::Settings => json(node.settings()?),
        Request::SetCredit { credit } => json(node.set_credit(credit.as_ref())?),
        Request::Credits => json(node.credits()?),
        Request::AllowCredit { computer, credit, allowed } => json(node.allow_credit(&computer, &credit, allowed)?),
        Request::CreditFor { top, caller } => json(node.credit_for(&top, caller.as_ref())?),
        Request::Overview => json(node.overview()?),
        Request::Stop => {
            stop.notify_one();
            json(())
        }
    }
}

pub async fn serve(node: Node, home: &Home) -> Result<()> {
    let path = home.socket();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("could not open {}", path.display()))?;
    let me = rustix::process::getuid().as_raw();
    let stop = Arc::new(Notify::new());
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let stream = tokio::select! {
            stream = listener.accept() => stream?.0,
            _ = stop.notified() => break,
            _ = term.recv() => break,
            _ = tokio::signal::ctrl_c() => break,
        };
        if stream.peer_cred().map(|c| c.uid()).ok() != Some(me) {
            continue;
        }
        let (node, stop) = (node.clone(), stop.clone());
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            BufReader::new(read.take(MAX_REQUEST)).read_line(&mut line).await?;
            let answer: Result<Value, String> = match serde_json::from_str(&line) {
                Ok(request) => run(&node, request, &stop).await.map_err(|e| format!("{e:#}")),
                Err(_) => Err("kinwire was updated; run: kinwire restart".into()),
            };
            let mut out = serde_json::to_vec(&answer)?;
            out.push(b'\n');
            write.write_all(&out).await?;
            anyhow::Ok(())
        });
    }
    // Lets the answer to `stop` leave before the process ends.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_file(&path);
    node.stop().await;
    Ok(())
}

pub async fn call<T: DeserializeOwned>(home: &Home, request: &Request) -> Result<T> {
    let stream = UnixStream::connect(home.socket()).await.context("kinwire is not running")?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    write.write_all(&line).await?;
    let mut answer = String::new();
    BufReader::new(read).read_line(&mut answer).await?;
    let answer: Result<Value, String> = serde_json::from_str(&answer).context("kinwire stopped before it answered")?;
    Ok(serde_json::from_value(answer.map_err(|e| anyhow!(e))?)?)
}

pub async fn running(home: &Home) -> bool {
    UnixStream::connect(home.socket()).await.is_ok()
}

/// Files the caller left open would otherwise stay open in the background program, and whoever waits on them would hang.
fn keep_files_private() {
    let open: Vec<i32> = std::fs::read_dir("/dev/fd")
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|fd| *fd > 2)
        .collect();
    for fd in open {
        // SAFETY: only a flag is set; a number that is no longer open gives an error, which is ignored.
        let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        let _ = rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::CLOEXEC);
    }
}

/// For whatever is not the person's own doing: what they stopped on purpose stays off.
pub async fn ensure_running_unless_stopped(home: &Home) -> Result<()> {
    if home.stopped().exists() && !running(home).await {
        bail!("your user has stopped kinwire. They can start it again with: kinwire start");
    }
    ensure_running(home).await
}

/// Starts the background program if needed, with a bare environment so it keeps nothing of the session that started it.
pub async fn ensure_running(home: &Home) -> Result<()> {
    if running(home).await {
        return Ok(());
    }
    let _ = std::fs::remove_file(home.stopped());
    let log = private().create(true).append(true).open(home.log())?;
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("daemon").current_dir("/").env_clear().env("KINWIRE_HOME", home.path());
    for key in ["HOME", "PATH", "LANG", "KINWIRE_LOG"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    keep_files_private();
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log).process_group(0).spawn()?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if running(home).await {
            return Ok(());
        }
    }
    bail!("kinwire did not start; see {}", home.log().display())
}

/// Whether the first version comes after the other one. One that cannot be read counts as old, and `1.0.0-alpha` comes before
/// `1.0.0`.
pub fn is_newer(version: &str, than: &str) -> bool {
    type Parts<'a> = (Vec<u32>, bool, Vec<(bool, u32, &'a str)>);
    fn parts(version: &str) -> Option<Parts<'_>> {
        let version = version.split('+').next().unwrap_or_default();
        let (numbers, before) = version.split_once('-').map_or((version, None), |(numbers, before)| (numbers, Some(before)));
        let numbers = numbers.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>()?;
        // Numbers come before words, and both in their own order.
        let named = before.into_iter().flat_map(|b| b.split('.')).map(|part| match part.parse() {
            Ok(number) => (false, number, ""),
            Err(_) => (true, 0, part),
        });
        Some((numbers, before.is_none(), named.collect()))
    }
    match (parts(version), parts(than)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Starts the background program, or puts this version in the place of an older one. Several can be installed, such as the one
/// in the window and the one that a plugin uses, and they must not take turns.
pub async fn up_to_date(home: &Home) -> Result<()> {
    if running(home).await {
        let status: Status = call(home, &Request::Status).await?;
        if is_newer(env!("CARGO_PKG_VERSION"), &status.version) {
            stop(home).await?;
        }
    }
    ensure_running(home).await
}

pub async fn stop(home: &Home) -> Result<()> {
    if running(home).await {
        let _: Value = call(home, &Request::Stop).await?;
        for _ in 0..100 {
            if home.lock().is_ok() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bail!("kinwire did not stop in time");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn only_an_older_program_is_replaced() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.10.0") && is_newer("0.10.1", "0.10.0"));
        assert!(!is_newer("0.10.0", "0.10.0") && !is_newer("0.9.0", "0.10.0") && !is_newer("x", "0.1.0"));
        assert!(is_newer("0.10.0", "what"));
        // In the order in which they are made.
        let all = [
            "0.10.0",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.2",
            "1.0.0-alpha.10",
            "1.0.0-alphaA1",
            "1.0.0-beta",
            "1.0.0",
            "1.0.1-alpha",
        ];
        for (n, version) in all.iter().enumerate() {
            for (m, than) in all.iter().enumerate() {
                assert_eq!(is_newer(version, than), n > m, "{version} and {than}");
            }
        }
    }
}
