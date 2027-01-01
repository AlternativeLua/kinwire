use crate::guard;
use anyhow::{Context, Result, bail, ensure};
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAIN: &[u8] = b"kinwire/1";
pub const PAIR: &[u8] = b"kinwire/pair/1";
pub const MAX_TEXT: usize = 64 * 1024;
pub const MAX_FRAME: usize = 512 * 1024;
/// What this version understands. 2 has locks, 3 has quiet mode and read receipts, 4 has test runs, 5 shows
/// sessions to other computers of the same person, 6 what they used, and 7 tells how busy a computer is and takes work.
/// 9 has clusters, which only the window and the background program of one computer talk about.
pub const SPEAKS: u32 = 9;
/// The name a person is written to by, on each of their computers.
pub const HUMAN: &str = "human";
/// The agent that answers for a computer, if its person chose one: `contact@desk`, or only `desk`.
pub const CONTACT: &str = "contact";
const CODE_PREFIX: &str = "kinwire-";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Frame {
    Hello {
        agents: Vec<Agent>,
        addr: Option<EndpointAddr>,
        #[serde(default)]
        locks: Vec<Lock>,
        #[serde(default)]
        credit: Option<Credit>,
        #[serde(default)]
        speaks: u32,
        /// What it runs, as `system` names it.
        #[serde(default)]
        system: Option<String>,
        /// The rooms the other computer may use and that have a folder here.
        #[serde(default)]
        rooms: Vec<String>,
        /// Only told to other computers of the same person, as are the next three.
        #[serde(default)]
        helps: String,
        #[serde(default)]
        open: bool,
        #[serde(default)]
        idle: bool,
        #[serde(default)]
        specs: String,
        /// Likewise, the coding agents that can be chosen there.
        #[serde(default)]
        has: Vec<String>,
        /// Likewise, which of them answers for that computer.
        #[serde(default)]
        contact: String,
    },
    Message(Envelope),
    /// These messages were read. Only for computers that speak 3 or more.
    Read {
        marks: Vec<ReadMark>,
    },
    /// Asked before files are locked. Computers from before 0.2 refuse it.
    Claim(Claim),
    /// A test run the sender keeps, as it stands now. This and the next two are only for computers that speak 4 or more.
    Run(Run),
    /// All test runs the sender keeps. Others are gone.
    Runs {
        ids: Vec<String>,
    },
    /// Asks the computer that keeps a run to write down who takes a check, or how it went.
    Mark {
        run: String,
        check: u32,
        agent: String,
        state: String,
        note: Option<String>,
        commit: Option<String>,
    },
    /// A part of what was said in a session. Only answered to another computer of the same person, and only from 5 on.
    Session {
        agent: String,
        at: Option<u64>,
        back: bool,
    },
    /// Tokens and plan limits. Likewise, from 6 on.
    Usage,
    /// What the computer is made of and how busy it is. This and the next two are likewise, and from 7 on.
    Machine,
    /// Asks it to begin a session for this.
    Job(Job),
    /// How that goes.
    JobNow {
        id: String,
        state: String,
        note: String,
        agent: String,
    },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    Ok,
    Delivered,
    Stored,
    /// Not now, but the sender should keep it and try again.
    Later {
        seconds: u64,
    },
    Refused {
        reason: String,
    },
    /// The answer to a claim when someone else has the files.
    Held {
        by: Vec<Lock>,
    },
    /// It arrived, and waits until quiet mode ends. Only for computers that speak 3 or more.
    Quiet {
        minutes: u32,
    },
    Page(Page),
    Usage(Usage),
    Machine(Machine),
}

/// Work for another computer of the same person.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub id: String,
    pub room: String,
    /// The agent that hands it out, or `human`.
    pub from: String,
    pub text: String,
    /// Which coding agent is to do it, or nothing for the usual one there. Only for computers that speak 8 or more.
    #[serde(default)]
    pub with: String,
}

/// Sizes are in bytes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Machine {
    pub system: String,
    pub chip: String,
    pub cores: u32,
    pub memory: u64,
    pub disk: u64,
    /// How much of all cores is in use, in percent.
    pub busy: f32,
    pub memory_used: u64,
    pub disk_free: u64,
    pub up_seconds: u64,
    pub cards: Vec<Card>,
    /// A laptop has one.
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Battery {
    pub percent: u8,
    /// It gets its power from the wall.
    pub plugged: bool,
    pub charging: bool,
    /// Until it is empty, or full while it charges.
    pub minutes: Option<u32>,
}

/// A graphics card. One without memory of its own uses that of the computer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Card {
    pub name: String,
    pub memory: u64,
    pub memory_used: u64,
    pub busy: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub sessions: Vec<Spent>,
    pub plans: Vec<Plan>,
}

/// The tokens of one session and its helpers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Spent {
    pub agent: String,
    pub room: Option<String>,
    pub model: String,
    /// What the last answer was based on, and how much fits.
    pub context: u64,
    pub window: Option<u64>,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

/// The limits of the plan that one login has.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    pub login: String,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    /// Weekly windows that count for one model family only, when the plan has them.
    #[serde(default)]
    pub seven_day_opus: Option<Window>,
    #[serde(default)]
    pub seven_day_sonnet: Option<Window>,
    #[serde(default)]
    pub seven_day_fable: Option<Window>,
    pub seen_at: i64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Window {
    pub used_percentage: f64,
    /// In seconds.
    #[serde(default)]
    pub resets_at: i64,
}

/// A part of a session, from `start` to `end` in its file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Page {
    pub start: u64,
    pub end: u64,
    pub pieces: Vec<Piece>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Piece {
    /// `you`, `claude`, `tool`, `result`, `failed`, `other` or `summary`.
    pub who: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReadMark {
    pub id: String,
    pub by: String,
}

/// Times are lengths, not clock readings, because two computers' clocks can differ.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Lock {
    pub id: String,
    pub room: String,
    pub path: String,
    pub agent: String,
    pub why: Option<String>,
    pub age_seconds: u64,
    pub left_seconds: u64,
    /// Held by a third computer that the answering one is paired with.
    #[serde(default)]
    pub elsewhere: bool,
    /// Set where locks count per branch. Two locks on different branches do not get in each other's way.
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Claim {
    /// Of two claims made at the same moment, the lower id wins on both computers.
    pub id: String,
    pub room: String,
    pub agent: String,
    pub paths: Vec<String>,
    pub why: Option<String>,
    pub left_seconds: u64,
    /// Wants to take the files over from an agent with less say.
    #[serde(default)]
    pub over: bool,
    #[serde(default)]
    pub branch: Option<String>,
}

/// A list of checks for several computers. One computer keeps it and decides who gets which check.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: String,
    pub room: String,
    pub title: String,
    /// Who made it, on the first of `computers`.
    pub by: String,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub age_seconds: u64,
    /// The keeper first, by the names it knows them under.
    pub computers: Vec<Computer>,
    /// Which of them the reader is.
    pub you: usize,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Computer {
    pub name: String,
    pub system: Option<String>,
    /// It took part, and is not in the room any more.
    #[serde(default)]
    pub gone: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Check {
    pub text: String,
    /// `any`, `every`, a system, or `@` and the number of a computer.
    pub place: String,
    /// The number of the check that has to pass first, counted from 1.
    #[serde(default)]
    pub after: Option<u32>,
    #[serde(default)]
    pub running: Vec<Mark>,
    #[serde(default)]
    pub results: Vec<Mark>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Mark {
    pub computer: usize,
    pub agent: String,
    pub state: String,
    pub note: Option<String>,
    pub commit: Option<String>,
    pub age_seconds: u64,
}

/// How a person wants to be named in `Co-authored-by` lines.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Credit {
    pub name: String,
    pub email: String,
}

/// How much say an agent has over others. A number on the wire, so that later levels do not break older computers.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(from = "u8", into = "u8")]
pub enum Level {
    Helper,
    #[default]
    Member,
    Lead,
}

impl From<u8> for Level {
    fn from(n: u8) -> Self {
        match n {
            0 => Self::Helper,
            1 => Self::Member,
            _ => Self::Lead,
        }
    }
}

impl From<Level> for u8 {
    fn from(level: Level) -> u8 {
        level as u8
    }
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Helper => "helper",
            Self::Member => "member",
            Self::Lead => "lead",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "helper" => Ok(Self::Helper),
            "member" => Ok(Self::Member),
            "lead" => Ok(Self::Lead),
            _ => bail!("a level is lead, member or helper"),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Agent {
    pub name: String,
    pub room: Option<String>,
    pub working_on: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    /// What its own user gave it. How far that counts is up to whoever reads it.
    #[serde(default)]
    pub level: Level,
    /// Messages wait until its quiet time ends.
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub status: Status,
    /// Which coding agent it is, such as `codex`. Empty from a computer that does not say.
    #[serde(default)]
    pub program: String,
}

/// What an agent is busy with, as far as its computer can tell without asking it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Status {
    /// `works`, `waits`, `idle`, or nothing from a computer that does not say.
    pub state: String,
    pub doing: Option<String>,
    pub waits_for: Option<String>,
    /// The file it edited last in this turn, also where it says something else about its work.
    #[serde(default)]
    pub file: Option<String>,
    /// How long all of this but the file has been so.
    pub age_seconds: u64,
}

/// What Claude Code's hooks say about a session.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    Works,
    Idle,
    /// It asks its user to allow this kind of thing, or asks a question.
    Asks {
        question: bool,
    },
    /// A tool finished that was begun this many milliseconds ago.
    Went {
        began: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Envelope {
    pub id: String,
    pub thread: String,
    pub reply_to: Option<String>,
    pub hop: u32,
    pub from: String,
    /// `None` is everyone in the room.
    pub to: Option<String>,
    pub room: Option<String>,
    pub text: String,
    pub sent_at: i64,
    /// Typed by a person, says the computer it comes from.
    #[serde(default)]
    pub human: bool,
    /// Asks to get through quiet mode. The receiving side decides.
    #[serde(default)]
    pub urgent: bool,
    /// Begins an exchange, or goes on with one after the sender's user stepped in.
    #[serde(default)]
    pub fresh: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairRequest {
    pub secret: [u8; 16],
    pub device: String,
    pub person: String,
    pub addr: EndpointAddr,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairAnswer {
    Paired { device: String, person: String },
    Refused { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invite {
    pub addr: EndpointAddr,
    pub secret: [u8; 16],
    pub device: String,
    pub person: String,
    pub mine: bool,
    pub rooms: Vec<String>,
    pub expires: i64,
}

impl Invite {
    pub fn encode(&self) -> Result<String> {
        Ok(format!("{CODE_PREFIX}{}", BASE64URL_NOPAD.encode(&postcard::to_stdvec(self)?)))
    }

    pub fn decode(code: &str) -> Result<Self> {
        // Copied from a terminal, it can bring along line breaks, borders and the command itself.
        let Some((_, body)) = code.split_once(CODE_PREFIX) else {
            bail!("that is not a kinwire code");
        };
        let body: String = body.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        let bytes = BASE64URL_NOPAD.decode(body.as_bytes()).ok().context("the code is incomplete or damaged")?;
        let invite: Self = postcard::from_bytes(&bytes).ok().context("the code is incomplete, or from another version")?;
        // Whoever made the code chose these, and they are shown before anyone agrees to anything.
        ensure!(
            invite.rooms.len() <= 100 && invite.rooms.iter().all(|r| guard::is_slug(r)),
            "the code is damaged, or was made by hand"
        );
        Ok(Self { device: guard::slug(&invite.device), person: guard::person(&invite.person), ..invite })
    }
}

/// `mac`, `linux`, `wsl`, or the name of another system.
pub fn system() -> String {
    let wsl = || std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_lowercase().contains("microsoft"));
    match std::env::consts::OS {
        "macos" => "mac".into(),
        "linux" if wsl() => "wsl".into(),
        other => other.into(),
    }
}

pub fn system_name(system: &str) -> &str {
    match system {
        "mac" => "macOS",
        "linux" => "Linux",
        "wsl" => "Windows with WSL",
        other => other,
    }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system has no randomness");
    bytes
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", BASE32_NOPAD.encode(&random::<10>()).to_lowercase())
}

pub fn valid_id(id: &str) -> bool {
    (3..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
