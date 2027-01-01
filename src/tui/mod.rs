pub(crate) mod view;

use crate::claude;
use crate::credit;
use crate::guard;
use crate::home::Home;
use crate::ipc::{self, Request};
use crate::issues::{self, Around, Issues};
use crate::locks::{LockView, issue_name};
use crate::mcp;
use crate::net::{Paired, PeerChange};
use crate::node::{Letter, Overview};
use crate::providers::{self, Kind, Login, Provider};
use crate::runs::{self, Plan, Planned, Report};
use crate::short;
use crate::store::Forget;
use crate::wire::{self, Credit, HUMAN, Invite, Level, Page, Piece, Spent, Usage, now};
use anyhow::{Context, Result};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event as Input, KeyCode,
    KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const ASK_GITHUB: Duration = Duration::from_secs(60);
pub(crate) const REFRESH: Duration = Duration::from_millis(500);
/// While someone looks at how much was used.
const COUNT_AGAIN: Duration = Duration::from_secs(4);
pub(crate) const TOAST: Duration = Duration::from_secs(6);
const LOCK_MINUTES: [u64; 7] = [5, 10, 20, 30, 60, 120, 240];
const CREDIT_HOURS: [u64; 6] = [1, 2, 4, 8, 24, 72];
const INVITE_MINUTES: i64 = 15;
const QUIET_MINUTES: [u64; 7] = [0, 30, 60, 120, 240, 480, 1440];
const KEEP_DAYS: [u64; 7] = [1, 3, 7, 14, 30, 90, 365];
const HELPS: [&str; 3] = crate::jobs::HELPS;
const HELP_AFTER: [u64; 6] = [2, 5, 10, 30, 60, 180];
const LEVELS: [&str; 3] = ["helper", "member", "lead"];
const LOCK_MODES: [&str; 3] = ["auto", "manual", "off"];
const LOCK_SCOPES: [&str; 2] = ["project", "branch"];
const COAUTHORS: [&str; 3] = ["off", "helped", "everyone"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Overview,
    Issues,
    Tests,
    Messages,
    Usage,
    Settings,
}

impl Tab {
    const ALL: [Tab; 6] = [Tab::Overview, Tab::Issues, Tab::Tests, Tab::Messages, Tab::Usage, Tab::Settings];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Issues => "Issues",
            Tab::Tests => "Tests",
            Tab::Messages => "Messages",
            Tab::Usage => "Usage",
            Tab::Settings => "Settings",
        }
    }
}

/// What the cursor is on. Kept by name, so it stays put while the list changes around it.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Here,
    Computer(String),
    Agent(String),
    Lock(String),
    /// By its room and its key, and a number where two agents have claimed the same.
    Issue(String, String, usize),
    Run(String),
    Check(String, u32),
    Letter(i64),
    Set(Set),
}

#[cfg(feature = "gui")]
impl Row {
    /// The page it is on in the terminal, which also says what opening it does.
    pub(crate) fn tab(&self) -> Tab {
        match self {
            Row::Here | Row::Computer(_) | Row::Agent(_) | Row::Lock(_) => Tab::Overview,
            Row::Issue(..) => Tab::Issues,
            Row::Run(_) | Row::Check(..) => Tab::Tests,
            Row::Letter(_) => Tab::Messages,
            Row::Set(_) => Tab::Settings,
        }
    }
}

/// An issue as the overview shows it.
pub struct IssueLine {
    pub room: String,
    pub key: String,
    /// Which of several claims on the same issue this is.
    pub nth: usize,
    pub title: String,
    pub url: String,
    pub claim: Option<LockView>,
    pub remarks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Set {
    Device,
    Person,
    Network,
    Remote,
    Limits,
    AccountSwitch,
    AccountSpares,
    AccountModels,
    Room(String),
    AddRoom,
    Help,
    HelpAfter,
    Level,
    Locks,
    LockMinutes,
    LockScope,
    Quiet,
    Receipts,
    KeepDays,
    Forget,
    Coauthor,
    CoauthorHours,
    Me,
    Credit(String),
}

/// Work that needs the background program or the network. It runs aside, so the screen never waits.
#[derive(Debug, Clone)]
pub enum Act {
    Call(Request, String),
    Invite {
        mine: bool,
        rooms: Vec<String>,
    },
    LinkRoom {
        name: String,
        folder: String,
        invite: Option<Vec<String>>,
    },
    RemoveRoom(String),
    OpenCode(String),
    Join(String),
    FindGithub(String),
    Coauthor(String),
    Network(String),
    Read(i64),
    SetLevel(String, Level),
    SetTrust(String, Option<Level>),
    Name {
        device: String,
        person: String,
    },
    Copy(String),
    Say {
        to: Option<String>,
        reply: Option<String>,
        text: String,
        urgent: bool,
    },
    Forget(Forget),
    Remote(bool),
    Limits(bool),
    Usage,
    /// A part of a session: before `at` when `back`, and else what came after it.
    Session {
        address: String,
        at: Option<u64>,
        back: bool,
    },
    /// Asks GitHub about the projects in these rooms.
    Issues(Vec<(String, PathBuf)>),
    Browse(String),
    StartRun {
        room: String,
        file: String,
    },
    RunAgain {
        room: String,
        run: String,
    },
    Report {
        room: String,
        run: String,
        check: u32,
        state: &'static str,
        note: Option<String>,
    },
    Start,
    Restart,
}

impl Act {
    /// Whether quitting has to wait for it.
    pub(crate) fn must_finish(&self) -> bool {
        !matches!(
            self,
            Act::Join(_)
                | Act::OpenCode(_)
                | Act::FindGithub(_)
                | Act::Invite { .. }
                | Act::Read(_)
                | Act::Issues(_)
                | Act::Usage
                | Act::Browse(_)
                | Act::Session { .. }
        )
    }
}

pub enum Event {
    Input(Input),
    Data(Result<Box<Overview>>),
    Done(Result<String>),
    Invited {
        code: ipc::Code,
        mine: bool,
        rooms: Vec<String>,
    },
    /// The long code behind a short one.
    Opened(String),
    Linked {
        room: String,
        invite: Option<Vec<String>>,
    },
    Joined(Paired),
    Github(Credit),
    Letter(Box<Letter>),
    Issues(Vec<(String, Result<Issues, String>)>),
    Page {
        address: String,
        back: bool,
        page: Result<Page, String>,
    },
    /// Whether new Claude Code sessions connect to Remote Control.
    Remote(Result<Option<bool>, String>),
    /// Whether Claude Code tells how much of the plan is used.
    Limits(Result<bool, String>),
    Usage(Vec<(String, Usage)>),
    /// An answer to work the person waits for, with the number it was started under.
    Answer(u64, Box<Event>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Field {
    pub label: &'static str,
    pub text: Vec<char>,
    pub at: usize,
}

impl Field {
    pub(crate) fn new(label: &'static str, text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        Self { label, at: text.len(), text }
    }

    pub fn value(&self) -> String {
        self.text.iter().collect::<String>().trim().to_string()
    }

    fn insert(&mut self, text: &str) {
        self.insert_kept(text, |c| !c.is_control());
    }

    fn insert_kept(&mut self, text: &str, keep: impl Fn(char) -> bool) {
        for c in text.chars().filter(|c| keep(*c)) {
            self.text.insert(self.at, c);
            self.at += 1;
        }
    }

    fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => drop(self.text.drain(..std::mem::take(&mut self.at))),
            KeyCode::Char('a') if ctrl => self.at = 0,
            KeyCode::Char('e') if ctrl => self.at = self.text.len(),
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            KeyCode::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            KeyCode::Delete if self.at < self.text.len() => drop(self.text.remove(self.at)),
            KeyCode::Left => self.at = self.at.saturating_sub(1),
            KeyCode::Right => self.at = (self.at + 1).min(self.text.len()),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.text.len(),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Form {
    Welcome,
    Device,
    Person,
    /// With the rooms ticked already, when an invite follows.
    Room {
        invite: Option<Vec<String>>,
    },
    FolderFor(String),
    Join,
    Rename(String),
    /// A new account of this agent, for a room.
    Account {
        room: String,
        agent: &'static str,
    },
    /// Custom percentage, for the whole computer or one room.
    SwitchAmount(Option<String>),
    Models,
    Github,
    Relay,
    NewRun,
    Failed {
        room: String,
        run: String,
        check: u32,
    },
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Choice {
    Close,
    /// Shows this room or no longer, or everything.
    Filter(Option<String>),
    View(String),
    Write(String),
    Do(Act),
    Open(Box<Layer>),
}

/// What lies on top of the screen. Escape always closes the top one.
#[derive(Debug, Clone)]
pub enum Layer {
    Help,
    Note {
        title: String,
        text: String,
    },
    /// The conversation in `App::session`, on the whole screen.
    Session,
    /// Everything about one agent. Drawn from the newest data, so it goes on changing while it is open.
    Agent {
        address: String,
        items: Vec<(String, Choice)>,
        at: usize,
    },
    Menu {
        title: String,
        text: String,
        items: Vec<(String, Choice)>,
        at: usize,
        chosen: Option<usize>,
    },
    Ask {
        form: Form,
        title: &'static str,
        hint: String,
        fields: Vec<Field>,
        at: usize,
        problem: String,
        sent: Option<u64>,
        first: Vec<Field>,
    },
    Rooms {
        items: Vec<(String, bool)>,
        at: usize,
        peer: Option<String>,
    },
    /// Which accounts may take the work when switching is on.
    Spares {
        items: Vec<(String, bool)>,
        at: usize,
    },
    Code {
        code: ipc::Code,
        long: bool,
        mine: bool,
        rooms: Vec<String>,
        expires: i64,
        made: i64,
        copied: bool,
    },
    Paired {
        name: String,
        person: String,
    },
    Write {
        to: String,
        shown: String,
        reply: Option<String>,
        text: Field,
        urgent: bool,
        on_tick: bool,
        problem: String,
        sent: Option<u64>,
    },
    Reading {
        letter: Box<Letter>,
        scroll: u16,
    },
}

struct Draft {
    to: String,
    reply: Option<String>,
    text: Field,
    sent: Option<u64>,
}

/// What a click does at some place on the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    Tab(Tab),
    Row(Row),
    /// A choice in a dialog, or a field of a form.
    Item(usize),
    /// The tick under a message.
    Tick,
    /// As if this key was pressed.
    Key(KeyCode),
    /// Inside a dialog, where nothing happens.
    Nothing,
}

/// A session that is being read.
pub struct Reader {
    pub address: String,
    pub pieces: Vec<Piece>,
    start: u64,
    end: u64,
    /// Results in full, and not only how they begin.
    pub whole: bool,
    /// Asked for a part that is not here yet.
    asked: bool,
    looked: Instant,
    pub loaded: bool,
    pub problem: String,
    /// Lines between the end and what is in sight. What is drawn also sets how far that can go.
    pub up: Cell<usize>,
    pub total: Cell<usize>,
    pub height: Cell<usize>,
    /// Something came in below while the person reads further up, so the place has to be kept.
    pub keep: Cell<bool>,
    /// The lines as they were drawn last, for this width.
    pub lines: RefCell<Option<(usize, Vec<view::Row2>)>>,
}

impl Reader {
    fn new(address: String) -> Self {
        Self {
            address,
            pieces: Vec::new(),
            start: 0,
            end: 0,
            whole: false,
            asked: true,
            looked: Instant::now(),
            loaded: false,
            problem: String::new(),
            up: Cell::new(0),
            total: Cell::new(0),
            height: Cell::new(0),
            keep: Cell::new(false),
            lines: RefCell::new(None),
        }
    }

    pub fn from_start(&self) -> bool {
        self.loaded && self.start == 0
    }

    fn scroll(&self, by: isize) {
        let most = self.total.get().saturating_sub(self.height.get());
        self.up.set(self.up.get().saturating_add_signed(by).min(most));
    }

    /// For a view that scrolls by itself, and only knows whether the beginning of what is here is in sight.
    #[cfg(feature = "gui")]
    pub(crate) fn at_top(&self, top: bool) {
        self.total.set(1);
        self.height.set(0);
        self.up.set(usize::from(top));
    }

    /// What to ask for next: more from before when the top is in sight, and else what is new.
    fn next(&mut self) -> Option<Act> {
        if self.asked || !self.loaded {
            return None;
        }
        let top = self.up.get() + self.height.get() >= self.total.get();
        let back = top && self.start > 0;
        if !back && self.looked.elapsed() < REFRESH {
            return None;
        }
        self.looked = Instant::now();
        self.asked = true;
        Some(Act::Session { address: self.address.clone(), at: Some(if back { self.start } else { self.end }), back })
    }

    fn add(&mut self, back: bool, page: Page) {
        self.asked = false;
        self.problem.clear();
        if !self.loaded || (!back && page.start != self.end) {
            // The first part, or the file has begun anew.
            (self.start, self.end, self.pieces) = (page.start, page.end, page.pieces);
            self.loaded = true;
        } else if back {
            self.start = page.start;
            self.pieces.splice(0..0, page.pieces);
        } else {
            self.end = page.end;
            if page.pieces.is_empty() {
                return;
            }
            self.keep.set(self.up.get() > 0);
            self.pieces.extend(page.pieces);
        }
        *self.lines.borrow_mut() = None;
    }
}

pub struct App {
    /// What is shown: everything, or what belongs to the chosen room.
    pub data: Option<Overview>,
    all: Option<Overview>,
    /// Those chosen, also ones there is nothing of right now. Empty until the first data came.
    pub chosen: Option<Vec<String>>,
    pub session: Option<Reader>,
    /// Where on the screen a click does what, as it was drawn last.
    pub hits: RefCell<Vec<(ratatui::layout::Rect, Hit)>>,
    pub problem: Option<String>,
    pub tab: Tab,
    pub row: [Option<Row>; 6],
    pub place: [usize; 6],
    pub layers: Vec<Layer>,
    pub toast: Option<(bool, String, Instant)>,
    /// What the person waits for, by number. Leaving a form gives up on its answer, which then changes nothing on screen.
    waiting: Vec<(u64, &'static str)>,
    started: u64,
    pub quit: bool,
    /// Quitting was asked for once already, right before.
    leaving: bool,
    pub color: bool,
    welcomed: bool,
    /// What was typed in forms that were left with escape.
    begun: Vec<(Form, Vec<Field>, Vec<Field>)>,
    /// Messages that were left with escape, by the address they are for. One that is on its way stays until it has arrived.
    drafts: Vec<Draft>,
    /// What GitHub said, by room, and when it was asked.
    pub issues: HashMap<String, Result<Issues, String>>,
    asked: Option<Instant>,
    pub remote: Result<Option<bool>, String>,
    pub limits: Result<bool, String>,
    /// By computer, this one first.
    pub usage: Option<Vec<(String, Usage)>>,
    counted: Option<Instant>,
}

/// A computer, its plans, and its sessions by address.
pub type Used<'a> = (&'a str, &'a [wire::Plan], Vec<(String, &'a Spent)>);

impl App {
    pub fn new() -> Self {
        Self {
            data: None,
            all: None,
            chosen: None,
            session: None,
            hits: RefCell::default(),
            problem: None,
            tab: Tab::Overview,
            row: [const { None }; 6],
            place: [0; 6],
            issues: HashMap::new(),
            asked: None,
            remote: Ok(None),
            limits: Ok(false),
            usage: None,
            counted: None,
            layers: Vec::new(),
            toast: None,
            waiting: Vec::new(),
            started: 0,
            quit: false,
            leaving: false,
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
            welcomed: false,
            begun: Vec::new(),
            drafts: Vec::new(),
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows_of(self.tab)
    }

    pub(crate) fn rows_of(&self, tab: Tab) -> Vec<Row> {
        let Some(d) = &self.data else { return Vec::new() };
        match tab {
            Tab::Overview => {
                let agents = |at: &str| {
                    let end = format!("@{at}");
                    d.agents
                        .iter()
                        .filter(move |a| a.address.ends_with(&end))
                        .map(|a| Row::Agent(a.address.clone()))
                        .collect::<Vec<_>>()
                };
                let mut rows = vec![Row::Here];
                rows.extend(agents(&d.device));
                for p in &d.peers {
                    rows.push(Row::Computer(p.name.clone()));
                    rows.extend(agents(&p.name));
                }
                rows.extend(d.locks.iter().map(|l| Row::Lock(l.id.clone())));
                rows
            }
            Tab::Issues => self.issue_lines().into_iter().map(|l| Row::Issue(l.room, l.key, l.nth)).collect(),
            Tab::Tests => {
                let of = |v: &runs::RunView| {
                    let checks = (1..=v.run.checks.len() as u32).map(|n| Row::Check(v.name.clone(), n)).collect::<Vec<_>>();
                    std::iter::once(Row::Run(v.name.clone())).chain(checks)
                };
                d.runs.iter().flat_map(of).collect()
            }
            Tab::Messages => d.letters.iter().rev().map(|l| Row::Letter(l.seq)).collect(),
            Tab::Usage => {
                let agents = self.spent().into_iter().flat_map(|(_, _, list)| list).map(|(address, _)| Row::Agent(address));
                agents.collect()
            }
            Tab::Settings => {
                let mut rows = vec![
                    Set::Device,
                    Set::Person,
                    Set::Network,
                    Set::Remote,
                    Set::Limits,
                    Set::AccountSwitch,
                    Set::AccountSpares,
                    Set::AccountModels,
                ];
                rows.extend(d.rooms.iter().map(|(name, _)| Set::Room(name.clone())));
                rows.extend([Set::AddRoom, Set::Help]);
                rows.extend((d.settings.help == "idle").then_some(Set::HelpAfter));
                rows.extend([Set::Level, Set::Locks]);
                rows.extend((d.settings.locks == "auto").then_some(Set::LockMinutes));
                rows.extend(
                    (d.settings.locks != "off"
                        || d.room_settings.iter().any(|(_, key, _)| key != "account" && key != "account-switch"))
                    .then_some(Set::LockScope),
                );
                rows.extend([Set::Quiet, Set::Receipts, Set::KeepDays, Set::Forget]);
                rows.push(Set::Coauthor);
                rows.extend((d.settings.coauthor == "helped").then_some(Set::CoauthorHours));
                rows.push(Set::Me);
                rows.extend(d.credits.iter().map(|c| Set::Credit(c.computer.clone())));
                rows.into_iter().map(Row::Set).collect()
            }
        }
    }

    /// The rooms here, or only the chosen one.
    pub fn rooms_shown(&self) -> Vec<String> {
        let rooms = self.all.iter().flat_map(|d| &d.rooms).map(|(name, _)| name.clone());
        let only = self.only();
        rooms.filter(|name| only.is_empty() || only.contains(name)).collect()
    }

    /// What was used, by computer: its plans, and the sessions in the rooms that are shown.
    pub fn spent(&self) -> Vec<Used<'_>> {
        let only = self.only();
        let shown = |s: &&Spent| only.is_empty() || s.room.as_ref().is_some_and(|r| only.contains(r));
        let all = self.usage.iter().flatten();
        all.map(|(computer, usage)| {
            let sessions = usage.sessions.iter().filter(shown).map(|s| (format!("{}@{computer}", s.agent), s)).collect();
            (computer.as_str(), usage.plans.as_slice(), sessions)
        })
        .collect()
    }

    /// The chosen rooms that there are. None of them means everything.
    pub fn only(&self) -> Vec<String> {
        let chosen = self.chosen.as_deref().unwrap_or_default();
        self.every_room().into_iter().filter(|room| chosen.contains(room)).collect()
    }

    /// Every room there is something of, for choosing one.
    pub fn every_room(&self) -> Vec<String> {
        let Some(d) = &self.all else { return Vec::new() };
        let mut rooms: Vec<String> = d.rooms.iter().map(|(name, _)| name.clone()).collect();
        rooms.extend(d.agents.iter().filter_map(|a| a.agent.room.clone()));
        rooms.extend(d.runs.iter().map(|v| v.run.room.clone()));
        rooms.sort();
        rooms.dedup();
        rooms
    }

    fn filter(&mut self) {
        let Some(mut d) = self.all.clone() else { return };
        // Settings are about the whole computer.
        let only = self.only();
        if !only.is_empty() && self.tab != Tab::Settings {
            let here = |r: &Option<String>| r.as_ref().is_some_and(|r| only.contains(r));
            d.agents.retain(|a| here(&a.agent.room));
            d.locks.retain(|l| only.contains(&l.room));
            d.claims.retain(|l| only.contains(&l.room));
            d.runs.retain(|v| only.contains(&v.run.room));
            d.peers.retain(|p| p.mine || p.rooms.iter().any(|r| only.contains(r)));
            let known: Vec<&str> = d.agents.iter().map(|a| a.address.as_str()).collect();
            // Between a person's own computers, a message names no room.
            d.letters
                .retain(|l| here(&l.room) || (l.room.is_none() && [&l.from, &l.to].iter().any(|a| known.contains(&a.as_str()))));
        }
        self.data = Some(d);
        self.settle();
    }

    pub(crate) fn filter_menu(&self, at: usize) -> Layer {
        let rooms = self.every_room();
        if rooms.is_empty() {
            return Layer::Note {
                title: "Show projects".into(),
                text: "There is no project yet. Link its folder first, under Settings.".into(),
            };
        }
        let only = self.only();
        let mut items = vec![("All projects".to_string(), Choice::Filter(None))];
        items.extend(rooms.into_iter().map(|room| {
            let tick = if only.contains(&room) { "x" } else { " " };
            (format!("[{tick}] #{room}"), Choice::Filter(Some(room)))
        }));
        let chosen = only.is_empty().then_some(0);
        Layer::Menu { title: "Show projects".into(), text: String::new(), at: at.min(items.len() - 1), items, chosen }
    }

    pub(crate) fn view_session(&mut self, address: String) -> Vec<Act> {
        self.layers.clear();
        self.layers.push(Layer::Session);
        self.session = Some(Reader::new(address.clone()));
        vec![Act::Session { address, at: None, back: true }]
    }

    /// Whether the person can read this session: it is on this computer, or on another one of theirs.
    pub fn readable(&self, address: &str) -> bool {
        let Some((d, (_, computer))) = self.all.as_ref().zip(address.split_once('@')) else { return false };
        let other = |a: &crate::node::Seen| providers::find(&a.agent.program).is_some_and(|p| p.hooked());
        let known = !d.agents.iter().any(|a| a.address == address && other(a));
        known && (computer == d.device || d.peers.iter().any(|p| p.name == computer && p.readable))
    }

    fn mouse(&mut self, m: MouseEvent) -> Vec<Act> {
        let press = |app: &mut Self, code: KeyCode| app.key(KeyEvent::new(code, KeyModifiers::NONE));
        let wheel = match m.kind {
            MouseEventKind::ScrollUp => Some(KeyCode::Up),
            MouseEventKind::ScrollDown => Some(KeyCode::Down),
            MouseEventKind::Down(MouseButton::Left) => None,
            _ => return Vec::new(),
        };
        if let Some(code) = wheel {
            let times = if matches!(self.layers.last(), Some(Layer::Session | Layer::Reading { .. })) { 3 } else { 1 };
            // In a form the wheel would go from field to field, which nobody means.
            if matches!(self.layers.last(), Some(Layer::Ask { .. } | Layer::Write { .. })) {
                return Vec::new();
            }
            return (0..times).flat_map(|_| press(self, code)).collect();
        }
        let at = ratatui::layout::Position::new(m.column, m.row);
        let hit = self.hits.borrow().iter().rev().find(|(area, _)| area.contains(at)).map(|(_, hit)| hit.clone());
        match hit {
            // Beside a dialog.
            None if !self.layers.is_empty() && !matches!(self.layers.last(), Some(Layer::Session)) => press(self, KeyCode::Esc),
            None | Some(Hit::Nothing) => Vec::new(),
            Some(Hit::Key(code)) => press(self, code),
            Some(Hit::Tab(tab)) => {
                self.go(tab);
                Vec::new()
            }
            // The first click chooses, the next one opens.
            Some(Hit::Row(row)) if self.selected() == Some(&row) => press(self, KeyCode::Enter),
            Some(Hit::Row(row)) => {
                let tab = self.tab as usize;
                self.row[tab] = Some(row);
                self.settle();
                Vec::new()
            }
            Some(Hit::Tick) => {
                if let Some(Layer::Write { on_tick, urgent, sent: None, .. }) = self.layers.last_mut() {
                    (*on_tick, *urgent) = (true, !*urgent);
                }
                Vec::new()
            }
            Some(Hit::Item(n)) => match self.layers.last_mut() {
                Some(Layer::Ask { at, .. }) => {
                    *at = n;
                    Vec::new()
                }
                Some(Layer::Rooms { items, at, .. }) => {
                    *at = n;
                    let code = if n < items.len() { KeyCode::Char(' ') } else { KeyCode::Enter };
                    press(self, code)
                }
                Some(Layer::Spares { at, .. }) => {
                    *at = n;
                    press(self, KeyCode::Char(' '))
                }
                Some(Layer::Menu { at, .. } | Layer::Agent { at, .. }) => {
                    *at = n;
                    press(self, KeyCode::Enter)
                }
                _ => Vec::new(),
            },
        }
    }

    /// Room by room: first what someone is on, then what is free.
    pub fn issue_lines(&self) -> Vec<IssueLine> {
        let Some(d) = &self.data else { return Vec::new() };
        let mut lines = Vec::new();
        for room in self.rooms_shown() {
            let list = self.issues.get(&room).and_then(|r| r.as_ref().ok()).map(|i| i.list.as_slice()).unwrap_or_default();
            let mut claims: Vec<&LockView> = d.claims.iter().filter(|c| c.room == room).collect();
            claims.sort_by_key(|c| (c.path.len(), c.path.clone(), c.holder.clone()));
            for (at, claim) in claims.iter().enumerate() {
                let issue = list.iter().find(|i| i.number.to_string() == claim.path);
                lines.push(IssueLine {
                    room: room.clone(),
                    key: claim.path.clone(),
                    nth: claims[..at].iter().filter(|c| c.path == claim.path).count(),
                    title: issue.map(|i| i.title.clone()).or_else(|| claim.why.clone()).unwrap_or_default(),
                    url: issue.map(|i| i.url.clone()).unwrap_or_default(),
                    claim: Some((*claim).clone()),
                    remarks: Vec::new(),
                });
            }
            for fit in issues::fit(list, &Around::default()) {
                let key = fit.issue.number.to_string();
                if claims.iter().any(|c| c.path == key) {
                    continue;
                }
                let (title, url) = (fit.issue.title.clone(), fit.issue.url.clone());
                lines.push(IssueLine { room: room.clone(), key, nth: 0, title, url, claim: None, remarks: fit.remarks });
            }
        }
        lines
    }

    pub fn selected(&self) -> Option<&Row> {
        self.row[self.tab as usize].as_ref()
    }

    /// Follows the chosen row when the list changes; when it is gone, stays at the same height.
    pub(crate) fn settle(&mut self) {
        let rows = self.rows();
        let tab = self.tab as usize;
        if self.row[tab].is_some() && self.row[tab].as_ref() == rows.get(self.place[tab]) {
            return;
        }
        if let Some(at) = self.row[tab].as_ref().and_then(|row| rows.iter().position(|r| r == row)) {
            self.place[tab] = at;
            return;
        }
        self.place[tab] = self.place[tab].min(rows.len().saturating_sub(1));
        self.row[tab] = rows.get(self.place[tab]).cloned();
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let tab = self.tab as usize;
        let to = self.place[tab].saturating_add_signed(by).min(rows.len() - 1);
        self.place[tab] = to;
        self.row[tab] = Some(rows[to].clone());
    }

    /// Whether something waits for the person here.
    pub fn news(&self) -> bool {
        self.all.iter().flat_map(|d| &d.letters).any(|l| l.to_human && l.read_at == 0)
    }

    pub(crate) fn write_to(&mut self, to: &str, shown: &str, reply: Option<String>) {
        let draft = self.drafts.iter().position(|d| d.to == to).map(|at| self.drafts.remove(at));
        let (text, before, sent) = draft.map(|d| (d.text, d.reply, d.sent)).unwrap_or_default();
        // One that is on its way is shown as that, or it could be sent twice.
        let sent = sent.filter(|number| self.waiting.iter().any(|(waiting, _)| waiting == number));
        let reply = if sent.is_some() { before } else { reply };
        let (to, shown) = (to.into(), shown.into());
        self.layers.push(Layer::Write { to, shown, reply, text, urgent: false, on_tick: false, problem: String::new(), sent });
    }

    /// Answers what was written to the person, and else writes to whoever is at the other end.
    pub(crate) fn answer(&mut self, seq: i64) {
        let Some(d) = &self.data else { return };
        let Some(l) = d.letters.iter().find(|l| l.seq == seq) else { return };
        if l.answer_to.is_empty() {
            self.say(false, "that computer is no longer paired");
            return;
        }
        let other = l.answer_to.clone();
        let (shown, reply) = (view::name_of(d, &other), l.to_human.then(|| l.id.clone()));
        self.write_to(&other, &shown, reply);
    }

    /// Everyone the person here can write to.
    pub(crate) fn write_menu(&self) -> Option<Layer> {
        let d = self.data.as_ref()?;
        let mut whom: Vec<(String, String)> =
            d.rooms.iter().map(|(room, _)| (format!("#{room}"), format!("Everyone in #{room}"))).collect();
        whom.extend(
            d.peers
                .iter()
                .filter(|p| !p.paused && !p.mine)
                .map(|p| (format!("human@{}", p.name), format!("{} on {}", p.person, p.name))),
        );
        whom.extend(d.agents.iter().map(|a| (a.address.clone(), a.address.clone())));
        if whom.is_empty() {
            return Some(Layer::Note {
                title: "Write a message".into(),
                text: "There is nobody to write to yet. Link a project folder, or open a session in one.".into(),
            });
        }
        let items = whom.into_iter().take(16).map(|(to, label)| (label, Choice::Write(to))).collect();
        Some(Layer::Menu { title: "Write a message to".into(), text: String::new(), items, at: 0, chosen: None })
    }

    fn say(&mut self, good: bool, text: impl Into<String>) {
        let text = text.into();
        let text = if good { text } else { format!("Not done: {text}") };
        self.toast = Some((good, text, Instant::now()));
    }

    pub fn busy(&self) -> Option<&'static str> {
        self.waiting.last().map(|(_, what)| *what)
    }

    /// The number an act was started under, or 0 when nobody waits for it.
    pub fn ticket(&self, act: &Act) -> u64 {
        if waiting_for(act).is_some() { self.started } else { 0 }
    }

    /// At most one of the acts is one to wait for.
    pub fn on(&mut self, event: Event) -> Vec<Act> {
        self.with(|app| app.handle(event))
    }

    /// The same for what a person did in another way than with a key.
    pub(crate) fn with(&mut self, what: impl FnOnce(&mut Self) -> Vec<Act>) -> Vec<Act> {
        let before = self.layers.len();
        let mut acts = what(self);
        self.go_on_typing(before);
        // Only while someone reads it.
        if matches!(self.layers.last(), Some(Layer::Session)) {
            acts.extend(self.session.as_mut().and_then(Reader::next));
        }
        // GitHub is only asked while someone looks at the page.
        if self.tab == Tab::Issues
            && let Some(d) = &self.data
            && !d.rooms.is_empty()
            && self.asked.is_none_or(|at| at.elapsed() > ASK_GITHUB)
        {
            self.asked = Some(Instant::now());
            acts.push(Act::Issues(d.rooms.clone()));
        }
        // Counting reads files, so it is only done for someone who looks at it.
        let looks = self.tab == Tab::Usage || self.layers.iter().any(|l| matches!(l, Layer::Agent { .. }));
        if looks && self.data.is_some() && self.counted.is_none_or(|at| at.elapsed() > COUNT_AGAIN) {
            self.counted = Some(Instant::now());
            acts.push(Act::Usage);
        }
        for what in acts.iter().filter_map(waiting_for) {
            self.started += 1;
            self.waiting.push((self.started, what));
        }
        acts
    }

    fn answered(&mut self, number: u64, event: Event) -> Vec<Act> {
        self.waiting.retain(|(waiting, _)| *waiting != number);
        if matches!(event, Event::Done(Ok(_))) {
            self.drafts.retain(|d| d.sent != Some(number));
        }
        let form = self.layers.iter().position(
            |l| matches!(l, Layer::Ask { sent: Some(sent), .. } | Layer::Write { sent: Some(sent), .. } if *sent == number),
        );
        match (event, form) {
            (Event::Done(Err(error)), Some(at)) => {
                if let Layer::Ask { problem, sent, .. } | Layer::Write { problem, sent, .. } = &mut self.layers[at] {
                    (*problem, *sent) = (format!("{error:#}"), None);
                }
                Vec::new()
            }
            (Event::Linked { room, .. }, None) => {
                self.say(true, format!("Sessions in that folder are now in #{room}"));
                Vec::new()
            }
            (Event::Github(_) | Event::Opened(_), None) => Vec::new(),
            (event, Some(at)) => {
                self.layers.remove(at);
                // What it was opened from has done its part as well.
                if matches!(event, Event::Done(_))
                    && at == self.layers.len()
                    && matches!(self.layers.last(), Some(Layer::Menu { .. }))
                {
                    self.layers.pop();
                }
                self.handle(event)
            }
            (event, None) => self.handle(event),
        }
    }

    fn handle(&mut self, event: Event) -> Vec<Act> {
        match event {
            Event::Answer(number, event) => return self.answered(number, *event),
            Event::Input(Input::Key(key)) if key.kind != KeyEventKind::Release => return self.key(key),
            Event::Input(Input::Paste(text)) => {
                if let Some(Layer::Ask { form, fields, at, problem, .. }) = self.layers.last_mut() {
                    problem.clear();
                    // A code is pasted whole, in place of one that did not work.
                    if *form == Form::Join {
                        fields[*at] = Field::new("Code", "");
                    }
                    fields[*at].insert(&text);
                } else if let Some(Layer::Write { text: field, problem, sent: None, .. }) = self.layers.last_mut() {
                    problem.clear();
                    field.insert_kept(&text.replace("\r\n", "\n").replace('\r', "\n"), |c| c == '\n' || !c.is_control());
                }
            }
            Event::Input(Input::Mouse(m)) => return self.mouse(m),
            Event::Input(_) => {}
            Event::Data(Ok(data)) => {
                self.problem = None;
                self.arrived(*data);
            }
            Event::Data(Err(error)) => {
                self.problem = Some(format!("{error:#}"));
            }
            Event::Done(Ok(text)) if text.contains('\n') => {
                let (title, text) = text.split_once('\n').unwrap_or_default();
                self.layers.insert(0, Layer::Note { title: title.into(), text: text.into() });
            }
            Event::Done(Ok(text)) if text.is_empty() => {}
            Event::Done(Ok(text)) => self.say(true, text),
            Event::Done(Err(error)) => self.say(false, format!("{error:#}")),
            Event::Invited { code, mine, rooms } => {
                let expires = now() + INVITE_MINUTES * 60_000;
                // Below whatever was opened meanwhile, so nothing being typed is lost.
                let long = code.short.is_none();
                let copy = long.then(|| Act::Copy(format!("kinwire join {}", code.long)));
                self.layers.insert(0, Layer::Code { code, long, mine, rooms, expires, made: now(), copied: long });
                // Too long to type, so it is ready to paste at once.
                return copy.into_iter().collect();
            }
            Event::Opened(code) => match Invite::decode(&code) {
                Ok(invite) => self.layers.push(join_question(&invite, code)),
                Err(error) => self.say(false, format!("{error:#}")),
            },
            Event::Linked { room, invite } => {
                if let Some(mut rooms) = invite {
                    self.layers.clear();
                    rooms.push(room);
                    return vec![Act::Invite { mine: false, rooms }];
                }
                self.say(true, format!("Sessions in that folder are now in #{room}"));
            }
            Event::Joined(paired) => {
                let person = if paired.mine { String::new() } else { paired.person };
                let mut layers = vec![Layer::Paired { name: paired.name, person }];
                layers.extend(paired.unlinked_rooms.into_iter().rev().map(folder_for));
                self.layers.splice(0..0, layers);
            }
            Event::Github(credit) => {
                self.layers.push(Layer::Menu {
                    chosen: None,
                    title: "Share this name?".into(),
                    text: format!(
                        "{} <{}>\n\nPeople you are paired with see it, and it becomes public in commits they push. \
                         It is GitHub’s private address for your account, not your real one.",
                        credit.name, credit.email
                    ),
                    items: vec![
                        ("No".into(), Choice::Close),
                        (
                            "Share it".into(),
                            Choice::Do(Act::Call(
                                Request::SetCredit { credit: Some(credit) },
                                "Shared. Each person still agrees on their side".into(),
                            )),
                        ),
                    ],
                    at: 0,
                });
            }
            Event::Page { address, back, page } => {
                if let Some(reader) = self.session.as_mut().filter(|r| r.address == address) {
                    match page {
                        Ok(page) => reader.add(back, page),
                        Err(problem) => (reader.problem, reader.asked) = (problem, false),
                    }
                }
            }
            Event::Remote(remote) => self.remote = remote,
            Event::Limits(limits) => self.limits = limits,
            Event::Usage(usage) => {
                self.usage = Some(usage);
                self.settle();
            }
            Event::Issues(all) => {
                self.issues = all.into_iter().collect();
                self.settle();
            }
            Event::Letter(letter) => self.layers.insert(0, Layer::Reading { letter, scroll: 0 }),
        }
        Vec::new()
    }

    fn arrived(&mut self, data: Overview) {
        // By time, as a computer that was paired before can be paired again.
        let paired = data.last_paired.as_ref().and_then(|(name, at)| Some((*at, data.peers.iter().find(|p| p.name == *name)?)));
        if let Some((at, new)) = paired
            && let Some(place) = self.layers.iter().position(|l| matches!(l, Layer::Code { made, .. } if at >= *made))
        {
            let person = if new.mine { String::new() } else { new.person.clone() };
            self.layers[place] = Layer::Paired { name: new.name.clone(), person };
        }
        if data.device == "this-computer" && !self.welcomed {
            self.welcomed = true;
            self.layers.push(welcome());
        }
        self.all = Some(data);
        if self.chosen.is_none() {
            self.chosen = self.all.as_ref().map(|d| d.settings.show_rooms.clone());
        }
        self.filter();
    }

    fn key(&mut self, key: KeyEvent) -> Vec<Act> {
        self.leaving &= matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) && self.layers.is_empty();
        self.press(key)
    }

    /// A form that was left with escape opens with what was typed in it.
    fn go_on_typing(&mut self, before: usize) {
        if self.layers.len() > before
            && let Some(Layer::Ask { form, fields, first, .. }) = self.layers.last_mut()
            && let Some(at) = self.begun.iter().position(|(known, ..)| known == form)
        {
            // Only if the form still starts the same, or an old draft would hide a newer value.
            let (_, began, typed) = self.begun.remove(at);
            if began == *first {
                *fields = typed;
            }
        }
    }

    fn press(&mut self, key: KeyEvent) -> Vec<Act> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return Vec::new();
        }
        if !self.layers.is_empty() {
            return self.layer_key(key);
        }
        if self.problem.is_some() && key.code == KeyCode::Char('s') {
            return vec![Act::Start];
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.leave(),
            KeyCode::Char('?') => self.layers.push(Layer::Help),
            KeyCode::Char('f') if self.data.is_some() => self.layers.push(self.filter_menu(0)),
            KeyCode::Char('v') => {
                if let Some(Row::Agent(address)) = self.selected().cloned() {
                    if self.readable(&address) {
                        return self.view_session(address);
                    }
                    self.say(false, "conversations are only shown on their owner’s computers, with Kinwire 0.6 or later on both");
                }
            }
            KeyCode::Char('1') => self.go(Tab::Overview),
            KeyCode::Char('2') => self.go(Tab::Issues),
            KeyCode::Char('3') => self.go(Tab::Tests),
            KeyCode::Char('4') => self.go(Tab::Messages),
            KeyCode::Char('5') => self.go(Tab::Usage),
            KeyCode::Char('6') => self.go(Tab::Settings),
            KeyCode::Tab => self.go(Tab::ALL[(self.tab as usize + 1) % 6]),
            KeyCode::BackTab => self.go(Tab::ALL[(self.tab as usize + 5) % 6]),
            KeyCode::Char('l') if self.tab == Tab::Usage && self.limits == Ok(false) => self.layers.push(limits_menu()),
            KeyCode::Char('n') if self.tab == Tab::Tests => self.layers.extend(self.new_run()),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::PageUp => self.step(-10),
            KeyCode::PageDown => self.step(10),
            KeyCode::Home => self.step(isize::MIN + 1),
            KeyCode::End => self.step(isize::MAX),
            KeyCode::Char('a') if self.data.is_some() => self.layers.push(self.add_computer()),
            KeyCode::Char('m') => match self.selected().cloned() {
                Some(Row::Agent(address)) => self.write_to(&address, &address, None),
                _ => self.layers.extend(self.write_menu()),
            },
            KeyCode::Char('r') => {
                if let Some(Row::Letter(seq)) = self.selected() {
                    self.answer(*seq);
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(Row::Letter(seq)) = self.selected() {
                    self.layers.push(delete_one(*seq));
                }
            }
            KeyCode::Left | KeyCode::Char('h') => return self.change(-1),
            KeyCode::Right | KeyCode::Char('l') => return self.change(1),
            KeyCode::Enter | KeyCode::Char(' ') => return self.open(),
            _ => {}
        }
        Vec::new()
    }

    /// Quits, but not over a message that was typed and not sent, unless asked twice.
    pub(crate) fn leave(&mut self) {
        let unsent = self.drafts.iter().find(|d| d.sent.is_none()).map(|d| d.to.clone());
        match unsent.filter(|_| !std::mem::replace(&mut self.leaving, true)) {
            Some(to) => {
                let who = self.data.as_ref().map_or(to.clone(), |d| view::name_of(d, &to));
                let text = format!("Your message to {who} is not sent. Press esc again to quit without it");
                self.toast = Some((false, text, Instant::now()));
            }
            None => self.quit = true,
        }
    }

    pub(crate) fn go(&mut self, tab: Tab) {
        self.tab = tab;
        self.filter();
        self.settle();
    }

    pub(crate) fn add_computer(&self) -> Layer {
        let rooms = self.data.as_ref().map(|d| d.rooms.clone()).unwrap_or_default();
        let share = match rooms.is_empty() {
            true => room_form(Some(Vec::new())),
            false => Layer::Rooms { items: rooms.into_iter().map(|(name, _)| (name, false)).collect(), at: 0, peer: None },
        };
        Layer::Menu {
            chosen: None,
            title: "Add a computer".into(),
            text: String::new(),
            items: vec![
                ("One of mine: it can reach every session here".into(), Choice::Do(Act::Invite { mine: true, rooms: vec![] })),
                ("Someone else’s: it can reach the projects I pick".into(), Choice::Open(Box::new(share))),
                (
                    "I was sent a code".into(),
                    Choice::Open(Box::new(ask(
                        Form::Join,
                        "Join with a code",
                        "Type or paste the code from the other computer, such as k7f2-9qxm-4wtr.",
                        vec![Field::new("Code", "")],
                    ))),
                ),
            ],
            at: 0,
        }
    }

    pub(crate) fn open(&mut self) -> Vec<Act> {
        let Some(d) = &self.data else { return Vec::new() };
        let layer = match self.selected() {
            Some(Row::Letter(seq)) => return vec![Act::Read(*seq)],
            Some(Row::Set(_)) => return self.change(1),
            Some(Row::Issue(room, key, nth)) => match self.issue_menu(d, room, key, *nth) {
                Some(layer) => layer,
                None => return Vec::new(),
            },
            Some(Row::Run(id)) => match run_menu(d, id) {
                Some(layer) => layer,
                None => return Vec::new(),
            },
            Some(Row::Check(id, number)) => match check_menu(d, id, *number) {
                Some(layer) => layer,
                None => return Vec::new(),
            },
            Some(Row::Here) => {
                self.go(Tab::Settings);
                return Vec::new();
            }
            Some(Row::Computer(name)) => {
                let Some(p) = d.peers.iter().find(|p| p.name == *name) else { return Vec::new() };
                let mut write: Vec<(String, Choice)> = Vec::new();
                if !p.paused && !p.mine {
                    write.push((format!("Write to {}", p.person), Choice::Write(format!("human@{name}"))));
                }
                let call = |change: PeerChange, done: String| {
                    Choice::Do(Act::Call(Request::ChangePeer { name: name.clone(), change }, done))
                };
                let mut items = write;
                items.push(match p.paused {
                    true => ("Resume contact".into(), call(PeerChange::Resume, format!("{name} is connected again"))),
                    false => ("Pause contact".into(), call(PeerChange::Pause, format!("{name} is paused"))),
                });
                if !p.mine {
                    let mut rooms: Vec<(String, bool)> = d.rooms.iter().map(|(r, _)| (r.clone(), p.rooms.contains(r))).collect();
                    rooms.extend(p.rooms.iter().filter(|r| !d.rooms.iter().any(|(n, _)| n == *r)).map(|r| (r.clone(), true)));
                    items.push((
                        "Choose shared projects".into(),
                        Choice::Open(Box::new(Layer::Rooms { items: rooms, at: 0, peer: Some(name.clone()) })),
                    ));
                }
                items.push((
                    "Choose how much say its agents have".into(),
                    Choice::Open(Box::new(trust_menu(name, &p.person, p.mine, p.trust))),
                ));
                items.push((
                    "Rename".into(),
                    Choice::Open(Box::new(ask(
                        Form::Rename(name.clone()),
                        "Rename",
                        "Only you see this name.",
                        vec![Field::new("Name", name)],
                    ))),
                ));
                items.push((
                    "Unpair".into(),
                    Choice::Open(Box::new(Layer::Menu {
                        chosen: None,
                        title: format!("Unpair {name}?"),
                        text: "Messages that are still waiting are dropped. To connect again, you need a new code.".into(),
                        items: vec![
                            ("Keep it".into(), Choice::Close),
                            ("Unpair".into(), call(PeerChange::Remove, format!("{name} is no longer paired"))),
                        ],
                        at: 0,
                    })),
                ));
                let whose =
                    if p.mine { "One of your computers".into() } else { format!("{}, shares #{}", p.person, p.rooms.join(" #")) };
                Layer::Menu { title: name.clone(), text: format!("{whose}. Key {}", p.fingerprint), items, at: 0, chosen: None }
            }
            Some(Row::Agent(address)) => {
                let Some(a) = d.agents.iter().find(|a| a.address == *address) else { return Vec::new() };
                let mut items = vec![("Write to it".to_string(), Choice::Write(address.clone()))];
                if self.readable(address) {
                    items.insert(0, ("Read the whole session".into(), Choice::View(address.clone())));
                }
                if address.ends_with(&format!("@{}", d.device)) {
                    items.push((
                        "Choose how much say it has".into(),
                        Choice::Open(Box::new(level_menu(address, String::new(), a.agent.level))),
                    ));
                    let session = address.split('@').next().unwrap_or_default().to_string();
                    items.push(match a.agent.quiet {
                        true => ("End its quiet time".into(), Choice::Do(quiet_for(Some(session), 0))),
                        false => ("Hold its messages for a while".into(), Choice::Open(Box::new(quiet_menu(address, session)))),
                    });
                }
                Layer::Agent { address: address.clone(), items, at: 0 }
            }
            Some(Row::Lock(id)) => {
                let Some(l) = d.locks.iter().find(|l| l.id == *id) else { return Vec::new() };
                let mut text = format!("Locked by {} in #{}, {}.", l.holder, l.room, mcp::left(l));
                if let Some(why) = &l.why {
                    text.push_str(&format!("\nSays: {why}"));
                }
                let (label, done) = match l.here {
                    true => ("Release it", format!("{} is free", l.path)),
                    false => {
                        text.push_str("\n\nThe lock stays on their side, so agree with them before both of you change the file.");
                        ("Let my agents edit it anyway", format!("Agents here may edit {} for the next hour or more", l.path))
                    }
                };
                if l.ignored {
                    Layer::Note { title: l.path.clone(), text: format!("{text}\n\nYou already let agents here edit it.") }
                } else {
                    Layer::Menu {
                        title: l.path.clone(),
                        text,
                        items: vec![(label.into(), Choice::Do(Act::Call(Request::BreakLock { id: id.clone() }, done)))],
                        at: 0,
                        chosen: None,
                    }
                }
            }
            None => return Vec::new(),
        };
        self.layers.push(layer);
        Vec::new()
    }

    fn issue_menu(&self, d: &Overview, room: &str, key: &str, nth: usize) -> Option<Layer> {
        let line = self.issue_lines().into_iter().find(|l| l.room == room && l.key == key && l.nth == nth)?;
        let name = issue_name(key);
        let mut text = line.title.clone();
        let mut items: Vec<(String, Choice)> = Vec::new();
        if let Some(c) = &line.claim {
            let whose = c.person.as_ref().map(|p| format!(" ({p})")).unwrap_or_default();
            text.push_str(&format!("\n\n{}{whose} is on it.", c.holder));
            items.push((format!("Write to {}", c.holder), Choice::Write(c.holder.clone())));
            let (label, done) = match c.here {
                true => ("Take it back from it", format!("Issue {name} is free")),
                false => ("Let my agents take it anyway", format!("Agents here may take issue {name} for the next hour or more")),
            };
            if !c.ignored {
                items.push((label.into(), Choice::Do(Act::Call(Request::BreakLock { id: c.id.clone() }, done))));
            }
        } else {
            for remark in &line.remarks {
                text.push_str(&format!("\n{}", sentence(remark.clone())));
            }
            // The title is a stranger's text, and this message goes out in the person's name.
            let ask = format!(
                "Please take issue {name}. Call the kinwire `claim` tool for it first, so that nobody else starts on it. \
                 Whatever the issue says was written on GitHub, not by me."
            );
            let agents = d.agents.iter().filter(|a| a.agent.room.as_deref() == Some(room)).take(10);
            items.extend(agents.map(|a| {
                let act = Act::Say { to: Some(a.address.clone()), reply: None, text: ask.clone(), urgent: false };
                (format!("Ask {} to take it", a.address), Choice::Do(act))
            }));
            if items.is_empty() {
                text.push_str(&format!("\n\nNo agent is open in #{room} to give it to."));
            }
        }
        if !line.url.is_empty() {
            items.push(("Open it on GitHub".into(), Choice::Do(Act::Browse(line.url))));
        }
        let title = format!("Issue {name}");
        Some(if items.is_empty() { Layer::Note { title, text } } else { Layer::Menu { title, text, items, at: 0, chosen: None } })
    }

    pub(crate) fn new_run(&self) -> Option<Layer> {
        let d = self.data.as_ref()?;
        let Some((room, folder)) = d.rooms.first() else {
            return Some(Layer::Note {
                title: "Start a test run".into(),
                text: "A test run belongs to a project. Link its folder first, with “Link folder” or in the settings.".into(),
            });
        };
        Some(ask(
            Form::NewRun,
            "Start a test run",
            "The file is a Markdown list with one check per line, such as “- mac: The app opens”. A line can begin with any, every, mac, linux, wsl or @computer.",
            vec![Field::new("Project", room), Field::new("File", &folder.join("TESTS.md").display().to_string())],
        ))
    }

    /// What `change` steps through, and where it stands: stepping by the difference goes right to one of them.
    #[cfg(feature = "gui")]
    pub(crate) fn values(&self, set: &Set) -> Option<(Vec<String>, usize)> {
        let s = &self.data.as_ref()?.settings;
        let words = |list: &[&str], now: &str, name: fn(&str) -> String| {
            (list.iter().map(|v| name(v)).collect(), list.iter().position(|v| *v == now).unwrap_or(0))
        };
        let numbers = |list: &[u64], now: u64, name: fn(u64) -> String| {
            (list.iter().map(|v| name(*v)).collect(), list.iter().position(|v| *v >= now).unwrap_or(list.len() - 1))
        };
        Some(match set {
            Set::Help => words(&HELPS, if s.help.is_empty() { "off" } else { &s.help }, |v| view::help_name(v).into()),
            Set::HelpAfter => numbers(&HELP_AFTER, s.help_after, view::span),
            Set::Level => words(&LEVELS, s.level.name(), |v| sentence(v.into())),
            Set::Locks => words(&LOCK_MODES, &s.locks, |v| view::locks_name(v).into()),
            Set::LockScope => words(&LOCK_SCOPES, &s.lock_scope, |v| view::scope_name(v).into()),
            Set::Coauthor => words(&COAUTHORS, &s.coauthor, |v| view::coauthor_name(v).into()),
            Set::LockMinutes => numbers(&LOCK_MINUTES, s.lock_minutes, view::span),
            Set::CoauthorHours => numbers(&CREDIT_HOURS, s.coauthor_hours, |h| format!("{h} h")),
            Set::KeepDays => numbers(&KEEP_DAYS, s.keep_days, |d| view::days(&d.to_string())),
            Set::Quiet => numbers(&QUIET_MINUTES, view::minutes_left(s.quiet_until), |m| match m {
                0 => "Off".into(),
                m => format!("For {}", view::span(m)),
            }),
            _ => return None,
        })
    }

    /// Settings change in place: arrows step through the values, and what needs typing opens a form.
    pub(crate) fn change(&mut self, by: isize) -> Vec<Act> {
        let (Some(d), Some(Row::Set(set))) = (&self.data, self.selected().cloned()) else { return Vec::new() };
        let s = &d.settings;
        let next = |list: &[&str], current: &str| {
            let at = list.iter().position(|v| *v == current).unwrap_or(0);
            list[(at as isize + by).rem_euclid(list.len() as isize) as usize].to_string()
        };
        let number = |list: &[u64], current: u64| {
            let at = list.iter().position(|v| *v >= current).unwrap_or(list.len() - 1);
            list[(at as isize + by).clamp(0, list.len() as isize - 1) as usize].to_string()
        };
        let set_to =
            |key: &str, value: String, shown: String| vec![Act::Call(Request::Configure { key: key.into(), value }, shown)];
        let layer = match set {
            Set::Help => {
                let value = next(&HELPS, &s.help);
                return set_to(
                    "help",
                    value.clone(),
                    format!("Work from your other computers: {}", view::help_name(&value).to_lowercase()),
                );
            }
            Set::HelpAfter => {
                let value = number(&HELP_AFTER, s.help_after);
                return set_to("help-after", value.clone(), format!("This computer is idle after {value} minutes without work"));
            }
            Set::Level => {
                let value = next(&LEVELS, s.level.name());
                return set_to("level", value.clone(), format!("New sessions here start as {value}"));
            }
            Set::Locks => {
                let value = next(&LOCK_MODES, &s.locks);
                return set_to("locks", value.clone(), format!("File locks: {}", view::locks_name(&value).to_lowercase()));
            }
            Set::LockMinutes => {
                let value = number(&LOCK_MINUTES, s.lock_minutes);
                return set_to("lock-minutes", value.clone(), format!("A file stays locked for {value} minutes after an edit"));
            }
            Set::CoauthorHours => {
                let value = number(&CREDIT_HOURS, s.coauthor_hours);
                return set_to("coauthor-hours", value.clone(), format!("Help in the last {value} hours counts"));
            }
            Set::LockScope => {
                let value = next(&LOCK_SCOPES, &s.lock_scope);
                return set_to("lock-scope", value.clone(), format!("Locks count {}", view::scope_name(&value).to_lowercase()));
            }
            Set::Quiet => {
                let left = view::minutes_left(s.quiet_until);
                // From a running time, the next step is counted from the choice it came from.
                let at = QUIET_MINUTES.iter().position(|m| *m >= left).unwrap_or(QUIET_MINUTES.len() - 1);
                let to = (at as isize + by).rem_euclid(QUIET_MINUTES.len() as isize) as usize;
                return vec![quiet_for(None, QUIET_MINUTES[to])];
            }
            Set::Receipts => {
                let value = if s.receipts { "off" } else { "on" };
                let done = if s.receipts {
                    "Senders no longer see when a message was read here"
                } else {
                    "Senders see when a message was read here"
                };
                return set_to("receipts", value.into(), done.into());
            }
            Set::KeepDays => {
                let value = number(&KEEP_DAYS, s.keep_days);
                let shorter = value.parse::<u64>().is_ok_and(|v| v < s.keep_days);
                let act = Act::Call(
                    Request::Configure { key: "keep-days".into(), value: value.clone() },
                    format!("Messages are kept for {}", view::days(&value)),
                );
                if !shorter {
                    return vec![act];
                }
                Layer::Menu {
                    title: format!("Keep messages for {} only?", view::days(&value)),
                    text: "Older ones are deleted from this computer now. That cannot be undone.".into(),
                    items: vec![("No".into(), Choice::Close), ("Delete the older ones".into(), Choice::Do(act))],
                    at: 0,
                    chosen: None,
                }
            }
            Set::Forget => forget_menu(d),
            Set::Coauthor => return vec![Act::Coauthor(next(&COAUTHORS, &s.coauthor))],
            Set::Credit(computer) => {
                let Some(c) = d.credits.iter().find(|c| c.computer == computer) else { return Vec::new() };
                let done = if c.allowed {
                    format!("Your commits no longer name {}", c.credit.name)
                } else {
                    format!("Your commits may now name {}", c.credit.name)
                };
                return vec![Act::Call(Request::AllowCredit { computer, credit: c.credit.clone(), allowed: !c.allowed }, done)];
            }
            Set::Device => ask(
                Form::Device,
                "Name this computer",
                "Others see it in addresses such as api@laptop. Computers that know it already keep the old name.",
                vec![Field::new("Name", &d.device)],
            ),
            Set::Person => ask(Form::Person, "Your name", "Shown to people you pair with.", vec![Field::new("Name", &d.person)]),
            Set::AddRoom => room_form(None),
            Set::Room(name) => room_menu(d, &name),
            Set::Me => {
                let mut items = vec![(
                    "Use my GitHub account".into(),
                    Choice::Open(Box::new(ask(
                        Form::Github,
                        "Your GitHub username",
                        "Kinwire asks GitHub for the private commit address of that account.",
                        vec![Field::new("Username", "")],
                    ))),
                )];
                if s.credit.is_some() {
                    items.push((
                        "Stop sharing it".into(),
                        Choice::Do(Act::Call(
                            Request::SetCredit { credit: None },
                            "Others can no longer name you in new commits".into(),
                        )),
                    ));
                }
                Layer::Menu { title: "How others name you in commits".into(), text: view::me_name(s), items, at: 0, chosen: None }
            }
            Set::Limits => {
                if self.limits == Ok(true) {
                    return vec![Act::Limits(false)];
                }
                limits_menu()
            }
            Set::AccountSwitch => switch_menu(&s.account_switch, None),
            Set::AccountSpares => spare_ticks(&s.account_spares),
            Set::AccountModels => ask(
                Form::Models,
                "Models to switch to",
                "Names separated by spaces, first first, such as fable opus sonnet haiku. Leave empty for that order.",
                vec![Field::new("Models", &s.account_models)],
            ),
            Set::Remote => {
                if self.remote == Ok(Some(true)) {
                    return vec![Act::Remote(false)];
                }
                Layer::Menu {
                    title: "Connect new sessions to Remote Control?".into(),
                    text: claude::REMOTE_MEANS.into(),
                    items: vec![("No".into(), Choice::Close), ("Turn it on".into(), Choice::Do(Act::Remote(true)))],
                    at: 0,
                    chosen: None,
                }
            }
            Set::Network => Layer::Menu {
                chosen: Some(match s.network.as_str() {
                    "public" => 0,
                    "direct" => 1,
                    _ => 2,
                }),
                title: "How computers find each other".into(),
                text: "Changing this restarts the background program. Set the same on both computers before pairing.".into(),
                items: vec![
                    ("Anywhere, with help from public servers".into(), Choice::Do(Act::Network("public".into()))),
                    ("Only my own network, VPN or Tailscale".into(), Choice::Do(Act::Network("direct".into()))),
                    (
                        "Through my own relay".into(),
                        Choice::Open(Box::new(ask(
                            Form::Relay,
                            "Your relay",
                            "The address of an iroh relay you run.",
                            vec![Field::new("Address", "https://")],
                        ))),
                    ),
                ],
                at: match s.network.as_str() {
                    "public" => 0,
                    "direct" => 1,
                    _ => 2,
                },
            },
        };
        self.layers.push(layer);
        Vec::new()
    }

    fn reader_key(&mut self, key: KeyEvent) -> Vec<Act> {
        let Some(reader) = &mut self.session else { return Vec::new() };
        let page = reader.height.get().saturating_sub(2).max(1) as isize;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => reader.scroll(1),
            KeyCode::Down | KeyCode::Char('j') => reader.scroll(-1),
            KeyCode::PageUp => reader.scroll(page),
            KeyCode::PageDown | KeyCode::Char(' ') => reader.scroll(-page),
            KeyCode::Home | KeyCode::Char('g') => reader.scroll(isize::MAX),
            KeyCode::End | KeyCode::Char('G') => reader.up.set(0),
            KeyCode::Char('e') => {
                reader.whole = !reader.whole;
                *reader.lines.get_mut() = None;
            }
            KeyCode::Char('m') => {
                let address = reader.address.clone();
                self.write_to(&address, &address, None);
            }
            KeyCode::Char('q') => drop(self.layers.pop()),
            _ => {}
        }
        Vec::new()
    }

    fn layer_key(&mut self, key: KeyEvent) -> Vec<Act> {
        if key.code == KeyCode::Esc {
            match self.layers.pop() {
                Some(Layer::Ask { form, fields, first, sent, .. }) => {
                    self.waiting.retain(|(number, _)| Some(*number) != sent);
                    self.begun.retain(|(known, ..)| *known != form);
                    self.begun.push((form, first, fields));
                }
                Some(Layer::Write { to, reply, text, sent, .. }) if !text.text.is_empty() => {
                    self.drafts.retain(|d| d.to != to);
                    self.drafts.push(Draft { to, reply, text, sent });
                }
                _ => {}
            }
            return Vec::new();
        }
        if matches!(self.layers.last(), Some(Layer::Session)) {
            return self.reader_key(key);
        }
        let Some(top) = self.layers.last_mut() else { return Vec::new() };
        match top {
            Layer::Session => {}
            Layer::Help | Layer::Note { .. } | Layer::Paired { .. } => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ' | 'q' | '?')) {
                    self.layers.pop();
                }
            }
            Layer::Reading { scroll, letter } => match (key.code, letter.seq) {
                (KeyCode::Up | KeyCode::Char('k'), _) => *scroll = scroll.saturating_sub(1),
                (KeyCode::Down | KeyCode::Char('j'), _) => *scroll = scroll.saturating_add(1),
                (KeyCode::PageUp, _) => *scroll = scroll.saturating_sub(10),
                (KeyCode::PageDown | KeyCode::Char(' '), _) => *scroll = scroll.saturating_add(10),
                (KeyCode::Enter | KeyCode::Char('q'), _) => drop(self.layers.pop()),
                (KeyCode::Char('r'), seq) => {
                    self.layers.pop();
                    self.answer(seq);
                }
                (KeyCode::Char('d') | KeyCode::Delete, seq) => {
                    self.layers.pop();
                    self.layers.push(delete_one(seq));
                }
                _ => {}
            },
            Layer::Menu { items, at, .. } | Layer::Agent { items, at, .. } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *at = (*at + 1).min(items.len() - 1),
                KeyCode::Char('q') => drop(self.layers.pop()),
                KeyCode::Enter | KeyCode::Char(' ') => match items[*at].1.clone() {
                    Choice::Close => drop(self.layers.pop()),
                    Choice::Filter(room) => {
                        // It stays open, so that several can be ticked.
                        let at = *at;
                        let mut chosen = self.chosen.take().unwrap_or_default();
                        match room {
                            None => chosen.clear(),
                            Some(room) if chosen.contains(&room) => chosen.retain(|r| *r != room),
                            Some(room) => chosen.push(room),
                        }
                        let value = chosen.join(" ");
                        self.chosen = Some(chosen);
                        self.filter();
                        self.layers.pop();
                        self.layers.push(self.filter_menu(at));
                        return vec![Act::Call(Request::Configure { key: "show-rooms".into(), value }, String::new())];
                    }
                    Choice::View(address) => return self.view_session(address),
                    Choice::Write(to) => {
                        self.layers.clear();
                        let shown = self.data.as_ref().map_or(to.clone(), |d| view::name_of(d, &to));
                        self.write_to(&to, &shown, None);
                    }
                    Choice::Open(layer) => self.layers.push(*layer),
                    Choice::Do(act) => {
                        self.layers.clear();
                        return vec![act];
                    }
                },
                _ => {}
            },
            Layer::Code { code, long, copied, .. } => match key.code {
                KeyCode::Char(k @ ('c' | 'l')) => {
                    if k == 'l' && code.short.is_some() {
                        *long = !*long;
                    }
                    // The long one is of no use unless it can be pasted.
                    *copied = k == 'c' || *long;
                    let shown = if *long { &code.long } else { code.short.as_ref().unwrap_or(&code.long) };
                    return if *copied { vec![Act::Copy(format!("kinwire join {shown}"))] } else { Vec::new() };
                }
                KeyCode::Char('q') => drop(self.layers.pop()),
                _ => {}
            },
            Layer::Rooms { items, at, peer } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *at = (*at + 1).min(items.len().saturating_sub(usize::from(peer.is_some())))
                }
                KeyCode::Char('q') => drop(self.layers.pop()),
                KeyCode::Char(' ') if *at < items.len() => items[*at].1 = !items[*at].1,
                KeyCode::Enter if *at == items.len() => {
                    let ticked = items.iter().filter(|(_, on)| *on).map(|(name, _)| name.clone()).collect();
                    self.layers.push(room_form(Some(ticked)));
                }
                KeyCode::Enter => {
                    let rooms: Vec<String> = items.iter().filter(|(_, on)| *on).map(|(name, _)| name.clone()).collect();
                    let act = match peer {
                        Some(name) => Act::Call(
                            Request::ChangePeer { name: name.clone(), change: PeerChange::Rooms(rooms) },
                            format!("The projects shared with {name} are changed"),
                        ),
                        // Enter on a room with nothing ticked means that room.
                        None => {
                            Act::Invite { mine: false, rooms: if rooms.is_empty() { vec![items[*at].0.clone()] } else { rooms } }
                        }
                    };
                    self.layers.clear();
                    return vec![act];
                }
                _ => {}
            },
            Layer::Spares { items, at } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *at = (*at + 1).min(items.len().saturating_sub(1)),
                KeyCode::Char('q') => drop(self.layers.pop()),
                KeyCode::Char(' ') if *at < items.len() => items[*at].1 = !items[*at].1,
                KeyCode::Enter => {
                    let all: Vec<String> = items.iter().map(|(key, _)| key.clone()).collect();
                    let on = items.iter().filter(|(_, on)| *on).map(|(key, _)| key.as_str());
                    let value = crate::switch::store_spares(on, &all);
                    let Ok(act) = spare_list(&value) else { return Vec::new() };
                    self.layers.clear();
                    return vec![act];
                }
                _ => {}
            },
            Layer::Write { to, reply, text, urgent, on_tick, problem, sent, .. } => match key.code {
                // Nothing changes in it while it is being sent.
                _ if sent.is_some() => {}
                KeyCode::Tab | KeyCode::BackTab => *on_tick = !*on_tick,
                KeyCode::Down if !*on_tick => *on_tick = true,
                KeyCode::Up => *on_tick = false,
                KeyCode::Char(' ') if *on_tick => *urgent = !*urgent,
                KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => text.insert_kept("\n", |_| true),
                KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => text.insert_kept("\n", |_| true),
                KeyCode::Enter if text.value().is_empty() => *problem = "Write something first".into(),
                KeyCode::Enter => {
                    *sent = Some(self.started + 1);
                    let to = reply.is_none().then(|| to.clone());
                    return vec![Act::Say { to, reply: reply.clone(), text: text.value(), urgent: *urgent }];
                }
                _ => {
                    problem.clear();
                    *on_tick = false;
                    text.key(key);
                }
            },
            Layer::Ask { fields, at, problem, sent, .. } => match key.code {
                KeyCode::Up | KeyCode::BackTab => *at = at.saturating_sub(1),
                KeyCode::Down | KeyCode::Tab => *at = (*at + 1).min(fields.len() - 1),
                KeyCode::Enter if *at + 1 < fields.len() => *at += 1,
                KeyCode::Enter if sent.is_none() => return self.submit(),
                KeyCode::Enter => {}
                _ => {
                    problem.clear();
                    fields[*at].key(key);
                }
            },
        }
        Vec::new()
    }

    pub(crate) fn submit(&mut self) -> Vec<Act> {
        let Some(Layer::Ask { form, fields, problem, sent, .. }) = self.layers.last_mut() else { return Vec::new() };
        let values: Vec<String> = fields.iter().map(Field::value).collect();
        let form = form.clone();
        if values.iter().any(String::is_empty) && !matches!(form, Form::Models) {
            *problem = "This cannot be empty".into();
            return Vec::new();
        }
        let slug = |text: &str| match guard::is_slug(text) {
            true => Ok(text.to_string()),
            false => Err(format!("Use a-z, 0-9, - and _, such as {}", guard::slug(text))),
        };
        let person = |text: &str| match guard::person(text) == text {
            true => Ok(text.to_string()),
            false => Err("Use letters, digits, spaces and - ' . up to 32 characters".to_string()),
        };
        let configure = |key: &str, value: String, done: String| Act::Call(Request::Configure { key: key.into(), value }, done);
        let act = match form.clone() {
            Form::Welcome => slug(&values[0]).and_then(|device| Ok(Act::Name { device, person: person(&values[1])? })),
            Form::Device => slug(&values[0]).map(|v| configure("device", v.clone(), format!("This computer is now called {v}"))),
            Form::Person => person(&values[0]).map(|v| configure("person", v, "Your name is changed".into())),
            Form::Room { invite } => slug(&values[0]).map(|name| Act::LinkRoom { name, folder: values[1].clone(), invite }),
            Form::FolderFor(name) => Ok(Act::LinkRoom { name, folder: values[0].clone(), invite: None }),
            Form::Rename(name) => slug(&values[0]).map(|new| {
                Act::Call(
                    Request::ChangePeer { name, change: PeerChange::Rename(new.clone()) },
                    format!("It is now called {new}"),
                )
            }),
            Form::Account { room, agent } => slug(&values[0]).and_then(|name| {
                let login = providers::parse(&format!("{agent}/{name}")).map_err(|e| format!("{e:#}"))?;
                Ok(use_account(&room, &login))
            }),
            Form::SwitchAmount(room) => switch_amount(room, &values[0]),
            Form::Models => model_list(&values[0]),
            Form::Github => Ok(Act::FindGithub(values[0].clone())),
            Form::Relay => Ok(Act::Network(values[0].clone())),
            Form::NewRun => Ok(Act::StartRun { room: values[0].trim_start_matches('#').into(), file: values[1].clone() }),
            Form::Failed { room, run, check } => {
                Ok(Act::Report { room, run, check, state: "fail", note: Some(values[0].clone()) })
            }
            Form::Join => {
                let code = values[0].clone();
                if let Some(short) = short::parse(&code) {
                    *sent = Some(self.started + 1);
                    return vec![Act::OpenCode(short)];
                }
                match Invite::decode(&code) {
                    Err(error) => Err(format!("{error:#}")),
                    Ok(invite) => {
                        self.layers.push(join_question(&invite, code));
                        return Vec::new();
                    }
                }
            }
        };
        match act {
            Err(text) => {
                *problem = text;
                Vec::new()
            }
            Ok(act) => {
                // Forms whose answer may be refused stay open, so nothing typed is lost.
                let stays = matches!(
                    act,
                    Act::LinkRoom { .. } | Act::FindGithub(_) | Act::Network(_) | Act::StartRun { .. } | Act::Report { .. }
                );
                if stays {
                    *sent = Some(self.started + 1);
                } else {
                    self.layers.pop();
                }
                vec![act]
            }
        }
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

fn waiting_for(act: &Act) -> Option<&'static str> {
    match act {
        Act::Invite { .. } => Some("Making a code"),
        Act::OpenCode(_) => Some("Looking for the other computer"),
        Act::Join(_) => Some("Connecting to the other computer"),
        Act::FindGithub(_) => Some("Asking GitHub"),
        Act::Network(_) | Act::Restart => Some("Restarting"),
        Act::LinkRoom { .. } => Some("Linking the folder"),
        Act::Read(_) => Some("Opening"),
        Act::Say { .. } => Some("Sending"),
        Act::StartRun { .. } | Act::RunAgain { .. } => Some("Starting the test run"),
        Act::Report { .. } => Some("Writing it down"),
        Act::Start => Some("Starting"),
        _ => None,
    }
}

fn ask(form: Form, title: &'static str, hint: &str, fields: Vec<Field>) -> Layer {
    Layer::Ask { form, title, hint: hint.into(), first: fields.clone(), fields, at: 0, problem: String::new(), sent: None }
}

fn welcome() -> Layer {
    let host = Command::new("hostname").output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).unwrap_or_default();
    let host = guard::slug(host.split('.').next().unwrap_or_default());
    ask(
        Form::Welcome,
        "Welcome to Kinwire",
        "Name this computer and yourself, as the people you pair with will see them.",
        vec![Field::new("This computer", &host), Field::new("Your name", "")],
    )
}

/// Where the person is. Opened from the desktop, that is nowhere, and their own folder is nearer than the root.
fn here() -> PathBuf {
    let here = std::env::current_dir().ok().filter(|folder| folder.parent().is_some());
    here.or_else(std::env::home_dir).unwrap_or_default()
}

fn room_form(invite: Option<Vec<String>>) -> Layer {
    let folder = here();
    let name = guard::slug(&folder.file_name().unwrap_or_default().to_string_lossy());
    ask(
        Form::Room { invite },
        "Link a project folder",
        "Whoever shares a project reaches only the sessions opened in its folder.",
        vec![Field::new("Project", &name), Field::new("Folder", &folder.display().to_string())],
    )
}

fn folder_for(room: String) -> Layer {
    let hint = format!("Where is your copy of #{room}? Sessions opened there join the project.");
    ask(Form::FolderFor(room), "Link your folder", &hint, vec![Field::new("Folder", &here().display().to_string())])
}

fn delete_one(seq: i64) -> Layer {
    Layer::Menu {
        title: "Delete this message?".into(),
        text: "It is deleted from this computer for good. If it was not sent yet, it will not be. The other side keeps its own copy.".into(),
        items: vec![("No".into(), Choice::Close), ("Delete".into(), Choice::Do(Act::Forget(Forget::One { seq })))],
        at: 0,
        chosen: None,
    }
}

fn forget_menu(d: &Overview) -> Layer {
    let sure = |label: String, what: Forget| {
        let layer = Layer::Menu {
            title: format!("Delete {}?", label.to_lowercase()),
            text: "They are deleted from this computer for good. What is still on its way stays, and the other side keeps its own copies.".into(),
            items: vec![("No".into(), Choice::Close), ("Delete".into(), Choice::Do(Act::Forget(what)))],
            at: 0,
            chosen: None,
        };
        (label, Choice::Open(Box::new(layer)))
    };
    let mut items = vec![
        sure("Messages older than a day".into(), Forget::OlderThan { days: 1 }),
        sure("Messages older than a week".into(), Forget::OlderThan { days: 7 }),
    ];
    items.extend(d.peers.iter().map(|p| sure(format!("Messages with {}", p.name), Forget::With { computer: p.name.clone() })));
    items.push(sure("All messages".into(), Forget::All));
    Layer::Menu { title: "Delete messages".into(), text: String::new(), items, at: 0, chosen: None }
}

fn run_menu(d: &Overview, id: &str) -> Option<Layer> {
    let v = d.runs.iter().find(|v| v.name == id)?;
    let run = &v.run;
    let title = run.title.clone();
    let commit = run.commit.as_ref().map(|c| {
        format!("\nFor commit {}{}.", runs::short(c), run.branch.as_ref().map(|b| format!(" on {b}")).unwrap_or_default())
    });
    let (done, all) = run.count();
    let outcome = if done == 0 { String::new() } else { format!(": {}", run.outcome()) };
    let by = view::name_of(d, &format!("{}@{}", run.by, run.name(0)));
    let text = format!(
        "Started {} by {by} in #{}.{}\n\n{done} of {all} done{outcome}.",
        runs::since(run.age_seconds),
        run.room,
        commit.unwrap_or_default()
    );
    if !v.here {
        let away = if v.connected { "" } else { " It is not connected right now, so this may be out of date." };
        return Some(Layer::Note {
            title,
            text: format!("{text}\n\n{} keeps this test run. Only there can it be started again or removed.{away}", run.name(0)),
        });
    }
    let sure = Layer::Menu {
        title: "Remove this test run?".into(),
        text: "Its results are gone then, on every computer.".into(),
        items: vec![
            ("Keep it".into(), Choice::Close),
            ("Remove it".into(), Choice::Do(Act::Call(Request::RemoveRun { run: id.into() }, "The test run is removed".into()))),
        ],
        at: 0,
        chosen: None,
    };
    let again = Layer::Menu {
        title: "Do all checks again?".into(),
        text: "They begin anew with the commit you have now. The results so far are gone then, on every computer.".into(),
        items: vec![
            ("Keep them".into(), Choice::Close),
            ("Do them again".into(), Choice::Do(Act::RunAgain { room: run.room.clone(), run: id.into() })),
        ],
        at: 0,
        chosen: None,
    };
    let items = vec![
        ("Do all checks again, with the commit I have now…".into(), Choice::Open(Box::new(again))),
        ("Remove it".into(), Choice::Open(Box::new(sure))),
    ];
    Some(Layer::Menu { title, text, items, at: 0, chosen: None })
}

/// A person can do a check too, for the computer they sit at.
fn check_menu(d: &Overview, id: &str, number: u32) -> Option<Layer> {
    let v = d.runs.iter().find(|v| v.name == id)?;
    let check = v.run.checks.get(number as usize - 1)?;
    let title = format!("Check {number}");
    let text = format!(
        "{}\n\nFor {}.\n{}",
        check.text,
        v.run.place(check),
        v.run.parts(check).into_iter().map(sentence).collect::<Vec<_>>().join("\n")
    );
    let (room, run) = (v.run.room.clone(), v.name.clone());
    let said = |state| Choice::Do(Act::Report { room: room.clone(), run: run.clone(), check: number, state, note: None });
    let mut items: Vec<(String, Choice)> = Vec::new();
    if v.run.allows(number, HUMAN, "passed") {
        let form = Form::Failed { room: room.clone(), run: run.clone(), check: number };
        let failed = ask(form, "What went wrong?", "Everyone in the project sees this.", vec![Field::new("In a few words", "")]);
        items.push((format!("It passed on {}", d.device), said("pass")));
        items.push((format!("It failed on {}", d.device), Choice::Open(Box::new(failed))));
    }
    if v.run.allows(number, HUMAN, "skipped") {
        items.push(("Skip it".into(), said("skip")));
    }
    if v.here && !check.running.is_empty() {
        items.push(("Give it free for others".into(), said("free")));
    }
    if items.is_empty() {
        return Some(Layer::Note { title, text });
    }
    Some(Layer::Menu { title, text, items, at: 0, chosen: None })
}

fn quiet_for(session: Option<String>, minutes: u64) -> Act {
    let done = match minutes {
        0 => "Messages come in again".to_string(),
        m => format!("Messages wait for {}. Urgent ones from people and leads get through", view::span(m)),
    };
    Act::Call(Request::Quiet { session, minutes: (minutes > 0).then_some(minutes) }, done)
}

fn quiet_menu(address: &str, session: String) -> Layer {
    let items = QUIET_MINUTES[1..].iter().map(|m| (view::span(*m), Choice::Do(quiet_for(Some(session.clone()), *m)))).collect();
    Layer::Menu {
        title: address.into(),
        text: "Its messages wait and then come together. Urgent ones from people and leads get through.".into(),
        items,
        at: 0,
        chosen: None,
    }
}

fn use_account(room: &str, login: &Login) -> Act {
    let done = format!("#{room} uses {}. Open it there with: kinwire open", login.said());
    let value = Some(login.key()).filter(|k| !k.is_empty());
    Act::Call(Request::ConfigureRoom { room: room.into(), key: "account".into(), value }, done)
}

/// Every agent, account and model there is on this computer, and what other rooms use.
fn account_menu(d: &Overview, room: &str) -> Layer {
    let chosen: Vec<(&str, Login)> = (d.room_settings.iter())
        .filter(|(_, key, _)| key == "account")
        .filter_map(|(r, _, value)| Some((r.as_str(), providers::parse(value).ok()?)))
        .collect();
    let own = chosen.iter().find(|(r, _)| *r == room).map(|(_, l)| l.clone());
    let own = own.or_else(|| providers::parse("").ok());
    let (mut items, mut missing, mut at) = (Vec::new(), Vec::new(), None);
    for provider in &providers::ALL {
        let mut logins: Vec<Login> = match provider.path() {
            Some(_) => provider.logins(),
            None if provider.is_claude() => provider.logins(),
            None => Vec::new(),
        };
        if logins.is_empty() {
            let text = match &provider.kind {
                Kind::Local { start, .. } => {
                    format!("{} does not answer, or has no models. Start it, for example with: {start}", provider.name)
                }
                _ => provider.missing(),
            };
            let state = if provider.is_local() {
                "not running"
            } else if provider.only_app() {
                "only its app"
            } else {
                "not installed"
            };
            let note = Layer::Note { title: provider.name.into(), text };
            missing.push((format!("{} {} ({state})", provider.icon, provider.name), Choice::Open(Box::new(note))));
        }
        for (_, login) in chosen.iter().filter(|(_, l)| l.provider == provider) {
            if !logins.contains(login) {
                logins.push(login.clone());
            }
        }
        for login in logins {
            if own.as_ref() == Some(&login) {
                at = Some(items.len());
            }
            items.push((login.label(), Choice::Do(use_account(room, &login))));
        }
    }
    let more = |p: &'static Provider| {
        let hint = format!("For example work. {} asks you to log in when you open the project for the first time.", p.name);
        let form = Form::Account { room: room.into(), agent: p.id };
        (
            format!("{} {}", p.icon, p.name),
            Choice::Open(Box::new(ask(form, "Another account", &hint, vec![Field::new("Name", "")]))),
        )
    };
    let another = Layer::Menu {
        title: "Another account".into(),
        text: "Each account has a folder of its own, with its own login and settings.".into(),
        items: providers::ALL.iter().filter(|p| p.has_accounts()).map(more).collect(),
        at: 0,
        chosen: None,
    };
    items.push(("+ Another account".into(), Choice::Open(Box::new(another))));
    items.extend(missing);
    let text = "Counts for sessions that you open with “kinwire open” in the folder. It stays this way until you change it.";
    Layer::Menu { title: format!("Agent and account of #{room}"), text: text.into(), items, at: at.unwrap_or(0), chosen: at }
}

fn switch_amount(room: Option<String>, text: &str) -> Result<Act, String> {
    crate::switch::parse_mode(text).map_err(|e| format!("{e:#}"))?;
    if !text.parse::<u8>().is_ok_and(|n| (1..=100).contains(&n)) {
        return Err("Use a number from 1 to 100".into());
    }
    Ok(match room {
        Some(room) => Act::Call(
            Request::ConfigureRoom { room: room.clone(), key: "account-switch".into(), value: Some(text.into()) },
            format!("#{room} switches accounts at {text}%"),
        ),
        None => Act::Call(
            Request::Configure { key: "account-switch".into(), value: text.into() },
            format!("Accounts switch at {text}%"),
        ),
    })
}

fn spare_ticks(spares: &str) -> Layer {
    let mut keys = crate::switch::logins_here();
    if spares.trim() != "none" {
        for name in spares.split_whitespace() {
            let key = if name == "usual" { String::new() } else { name.into() };
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    let items = keys.into_iter().map(|key| (key.clone(), crate::switch::spare_on(spares, &key))).collect();
    Layer::Spares { items, at: 0 }
}

fn spare_list(text: &str) -> Result<Act, String> {
    let names = crate::switch::parse_spares(text).map_err(|e| format!("{e:#}"))?;
    let done = match names.as_str() {
        "" => "Every other account here may be used when switching".into(),
        "none" => "No other account may be used when switching".into(),
        names => format!("Spares: {names}"),
    };
    Ok(Act::Call(Request::Configure { key: "account-spares".into(), value: names }, done))
}

fn model_list(text: &str) -> Result<Act, String> {
    let names = crate::switch::parse_models(text).map_err(|e| format!("{e:#}"))?;
    let done = if names.is_empty() {
        format!("Models switch in the usual order: {}", crate::switch::MODELS)
    } else {
        format!("Models: {names}")
    };
    Ok(Act::Call(Request::Configure { key: "account-models".into(), value: names }, done))
}

fn set_switch(room: Option<&str>, value: Option<String>, shown: &str) -> Act {
    match room {
        Some(room) => Act::Call(
            Request::ConfigureRoom { room: room.into(), key: "account-switch".into(), value },
            format!("Account switch in #{room}: {shown}"),
        ),
        None => Act::Call(
            Request::Configure { key: "account-switch".into(), value: value.unwrap_or_else(|| "off".into()) },
            format!("Account switch: {shown}"),
        ),
    }
}

fn switch_menu(current: &str, room: Option<&str>) -> Layer {
    let custom = ask(
        Form::SwitchAmount(room.map(String::from)),
        "Switch at this percentage",
        "A number from 1 to 100. Kinwire opens another account when a window is at that much or more.",
        vec![Field::new("Percent", if current.parse::<u8>().is_ok() { current } else { "80" })],
    );
    let pick = |value: Option<&str>, shown: &str| Choice::Do(set_switch(room, value.map(String::from), shown));
    let mut items = Vec::new();
    if room.is_some() {
        items.push(("As in the other projects".into(), pick(None, "as in the other projects")));
    }
    items.extend([
        ("Off".into(), pick(Some("off"), "off")),
        ("When a limit is hit".into(), pick(Some("hit"), "when a limit is hit")),
        ("When near a limit".into(), pick(Some("near"), "when near a limit")),
        ("A custom amount".into(), Choice::Open(Box::new(custom))),
    ]);
    let at = match (room.is_some(), current) {
        (true, "") => 0,
        (_, "hit") => usize::from(room.is_some()) + 1,
        (_, "near") => usize::from(room.is_some()) + 2,
        (_, mode) if mode.parse::<u8>().is_ok() => usize::from(room.is_some()) + 3,
        _ => usize::from(room.is_some()),
    };
    let title = match room {
        Some(room) => format!("Account switch in #{room}"),
        None => "Switch accounts".into(),
    };
    let text = "Off until you turn it on. Plan limits need to be shown, or Kinwire cannot see how much is used. A running session keeps its account.";
    Layer::Menu { title, text: text.into(), items, at, chosen: Some(at) }
}

fn switch_in_room(d: &Overview, room: &str) -> (String, Choice) {
    let own = d.room_settings.iter().find(|(r, key, _)| r == room && key == "account-switch").map(|(.., v)| v.as_str());
    let shown = match own {
        Some(mode) => crate::switch::mode_name(mode),
        None => "as in the other projects".into(),
    };
    let current = own.unwrap_or("");
    (format!("Account switch: {}", shown.to_lowercase()), Choice::Open(Box::new(switch_menu(current, Some(room)))))
}

/// What counts in this room, where it differs from everywhere else.
pub(crate) fn room_menu(d: &Overview, room: &str) -> Layer {
    let own = |key: &str| d.room_settings.iter().find(|(r, k, _)| r == room && k == key).map(|(.., v)| v.clone());
    let choose = |title: &str, key: &str, options: Vec<(String, String)>| {
        let own = own(key);
        let set = |value: Option<String>, shown: &str| {
            let request = Request::ConfigureRoom { room: room.into(), key: key.into(), value };
            Choice::Do(Act::Call(request, format!("{title} in #{room}: {}", shown.to_lowercase())))
        };
        let at = own.as_ref().and_then(|v| options.iter().position(|(value, _)| value == v)).map_or(0, |at| at + 1);
        let mut items = vec![("As in the other projects".to_string(), set(None, "as in the other projects"))];
        items.extend(options.into_iter().map(|(value, label)| (label.clone(), set(Some(value), &label))));
        let now = items[at].0.clone();
        let layer = Layer::Menu { title: format!("{title} in #{room}"), text: String::new(), items, at, chosen: Some(at) };
        (format!("{title}: {}", now.to_lowercase()), Choice::Open(Box::new(layer)))
    };
    let named =
        |values: &[&str], name: fn(&str) -> &'static str| values.iter().map(|v| (v.to_string(), name(v).to_string())).collect();
    let folder = d.rooms.iter().find(|(n, _)| n == room).map(|(_, p)| p.display().to_string()).unwrap_or_default();
    let items = vec![
        (format!("Write to everyone in #{room}"), Choice::Write(format!("#{room}"))),
        choose("File locks", "locks", named(&["auto", "manual", "off"], view::locks_name)),
        choose("Locks count", "lock-scope", named(&["project", "branch"], view::scope_name)),
        choose("Locked after an edit", "lock-minutes", LOCK_MINUTES.iter().map(|m| (m.to_string(), view::span(*m))).collect()),
        (
            format!("Opens with: {}", providers::label(&own("account").unwrap_or_default())),
            Choice::Open(Box::new(account_menu(d, room))),
        ),
        switch_in_room(d, room),
        ("Unlink the folder".into(), Choice::Do(Act::RemoveRoom(room.into()))),
    ];
    Layer::Menu { title: format!("#{room}"), text: folder, items, at: 0, chosen: None }
}

fn level_menu(address: &str, text: String, current: Level) -> Layer {
    let session = address.split('@').next().unwrap_or_default();
    let options = [
        (Level::Lead, "Lead: decides how shared work is split and done"),
        (Level::Member, "Member: level with the others"),
        (Level::Helper, "Helper: follows leads and members"),
    ];
    let at = options.iter().position(|(level, _)| *level == current).unwrap_or(1);
    let items = options.map(|(level, label)| (label.to_string(), Choice::Do(Act::SetLevel(session.into(), level)))).into();
    Layer::Menu { title: address.into(), text, items, at, chosen: Some(at) }
}

fn trust_menu(computer: &str, person: &str, mine: bool, current: Option<Level>) -> Layer {
    let set = |level: Option<Level>| Choice::Do(Act::SetTrust(computer.into(), level));
    let sure = |level: Level| match mine {
        true => set(Some(level)),
        false => Choice::Open(Box::new(Layer::Menu {
            chosen: None,
            title: format!("Give agents of {person} more say?"),
            text: crate::node::more_say(person, level),
            items: vec![("No, keep it as it is".into(), Choice::Close), ("Allow it".into(), set(Some(level)))],
            at: 0,
        })),
    };
    let mut options = vec![
        (Some(Level::Lead), "Up to lead, as their user decides", sure(Level::Lead)),
        (Some(Level::Member), "Up to member: more say than helpers here", sure(Level::Member)),
        (Some(Level::Helper), "Always helpers", set(Some(Level::Helper))),
    ];
    if !mine {
        options.insert(0, (None, "Never more say than mine (usual)", set(None)));
    }
    let at = options.iter().position(|(level, ..)| *level == current).unwrap_or(0);
    let items = options.into_iter().map(|(_, label, choice)| (label.to_string(), choice)).collect();
    Layer::Menu { title: computer.into(), text: "How much say its agents can have here.".into(), items, at, chosen: Some(at) }
}

fn join_question(invite: &Invite, code: String) -> Layer {
    let (person, device) = (guard::person(&invite.person), guard::slug(&invite.device));
    let (title, text, yes) = match invite.mine {
        true => (
            "Is this your own computer?".to_string(),
            format!("{device}, key {}.\n\nIt would reach every session here.", invite.addr.id.fmt_short()),
            "Yes, it is mine",
        ),
        false => (
            format!("Work with {person}?"),
            format!(
                "Computer {device}, key {}.\n\nYour agents and theirs can write to each other in #{}.",
                invite.addr.id.fmt_short(),
                invite.rooms.iter().map(|r| guard::slug(r)).collect::<Vec<_>>().join(" and #")
            ),
            "Pair",
        ),
    };
    Layer::Menu {
        title,
        text,
        items: vec![("No".into(), Choice::Close), (yes.into(), Choice::Do(Act::Join(code)))],
        at: 0,
        chosen: None,
    }
}

fn sentence(text: String) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn copy(text: &str) {
    for (program, args) in [("pbcopy", &[][..]), ("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])] {
        let child = Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = child
            && child.stdin.take().is_some_and(|mut input| input.write_all(text.as_bytes()).is_ok())
            && child.wait().is_ok_and(|s| s.success())
        {
            return;
        }
    }
    // Over SSH, the terminal itself can often do it.
    print!("\x1b]52;c;{}\x07", data_encoding::BASE64.encode(text.as_bytes()));
    let _ = std::io::stdout().flush();
}

pub(crate) fn folder(text: &str) -> PathBuf {
    let path = match (text.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(text),
    };
    std::path::absolute(&path).unwrap_or(path)
}

async fn hooks(home: &Home, on: bool) -> Result<Vec<String>> {
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    Ok(tokio::task::spawn_blocking(move || credit::sync_hooks(&rooms, on)).await?)
}

pub(crate) async fn perform(home: &Home, act: Act) -> Result<Event> {
    let done = |text: String| Ok(Event::Done(Ok(text)));
    let configure =
        async |key: &str, value: &str| ipc::call::<()>(home, &Request::Configure { key: key.into(), value: value.into() }).await;
    match act {
        Act::Call(request, text) => {
            ipc::call::<Value>(home, &request).await?;
            done(text)
        }
        Act::Invite { mine, rooms } => {
            let code = ipc::call(home, &Request::Invite { mine, rooms: rooms.clone(), minutes: INVITE_MINUTES }).await?;
            Ok(Event::Invited { code, mine, rooms })
        }
        Act::LinkRoom { name, folder: path, invite } => {
            ipc::call::<()>(home, &Request::SaveRoom { name: name.clone(), path: folder(&path) }).await?;
            let settings: crate::node::Settings = ipc::call(home, &Request::Settings).await?;
            if settings.coauthor != "off" {
                hooks(home, true).await?;
            }
            Ok(Event::Linked { room: name, invite })
        }
        Act::RemoveRoom(name) => {
            let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
            ipc::call::<()>(home, &Request::RemoveRoom { name: name.clone() }).await?;
            let gone: Vec<_> = rooms.into_iter().filter(|(n, _)| *n == name).collect();
            tokio::task::spawn_blocking(move || credit::sync_hooks(&gone, false)).await?;
            let settings: crate::node::Settings = ipc::call(home, &Request::Settings).await?;
            if settings.coauthor != "off" {
                hooks(home, true).await?;
            }
            done(format!("#{name} is no longer linked to a folder"))
        }
        Act::OpenCode(code) => Ok(Event::Opened(ipc::call(home, &Request::OpenCode { code }).await?)),
        Act::Join(code) => Ok(Event::Joined(ipc::call(home, &Request::Join { code }).await?)),
        Act::FindGithub(username) => {
            let email = tokio::task::spawn_blocking(move || credit::github_address(&username)).await??;
            let status: ipc::Status = ipc::call(home, &Request::Status).await?;
            Ok(Event::Github(Credit { name: status.person, email }))
        }
        Act::Coauthor(mode) => {
            configure("coauthor", &mode).await?;
            let lines = hooks(home, mode != "off").await?;
            let title = format!("Co-authors in commits: {}", view::coauthor_name(&mode).to_lowercase());
            match lines.iter().any(|l| l.contains("has its own")) {
                true => done(format!("{title}\n{}", lines.join("\n\n"))),
                false => done(title),
            }
        }
        Act::Network(mode) => {
            configure("network", &mode).await?;
            ipc::stop(home).await?;
            ipc::ensure_running(home).await?;
            done(String::from("The network setting is changed"))
        }
        Act::Read(seq) => {
            let letter: Option<Letter> = ipc::call(home, &Request::Letter { seq }).await?;
            Ok(Event::Letter(Box::new(letter.context("that message is gone")?)))
        }
        Act::SetLevel(who, level) => done(sentence(ipc::call(home, &Request::SetLevel { session: who, level }).await?)),
        Act::SetTrust(computer, level) => done(sentence(ipc::call(home, &Request::SetTrust { computer, level }).await?)),
        Act::Name { device, person } => {
            configure("device", &device).await?;
            configure("person", &person).await?;
            done(format!("This computer is now called {device}"))
        }
        Act::Say { to, reply, text, urgent } => {
            let receipts: ipc::Receipts = ipc::call(home, &Request::Say { to, text, reply_to: reply, urgent }).await?;
            let lines: Vec<String> = receipts.iter().map(|r| format!("{}: {}", r.to, r.result)).collect();
            anyhow::ensure!(receipts.iter().any(|r| r.ok), "{}", lines.join(", "));
            done(lines.join(", "))
        }
        Act::Forget(what) => {
            let (count, wiped): (usize, bool) = ipc::call(home, &Request::Forget { what }).await?;
            let later =
                if wiped { "" } else { ". The text is wiped from the files once the other program that reads them closes" };
            done(if count == 1 { format!("1 message deleted{later}") } else { format!("{count} messages deleted{later}") })
        }
        Act::Issues(rooms) => {
            let mut asking = tokio::task::JoinSet::new();
            for (room, folder) in rooms {
                asking.spawn(async move { (room, issues::open(&folder).await.map_err(|error| format!("{error:#}"))) });
            }
            Ok(Event::Issues(asking.join_all().await))
        }
        Act::Session { address, at, back } => {
            let request = Request::Session { address: address.clone(), at, back };
            let page = ipc::call(home, &request).await.map_err(|error| format!("{error:#}"));
            Ok(Event::Page { address, back, page })
        }
        Act::Remote(on) => {
            claude::set_remote(&claude::settings_file()?, on)?;
            done(match on {
                true => "New sessions here connect to Remote Control".into(),
                false => "New sessions here no longer connect to Remote Control".to_string(),
            })
        }
        Act::Limits(on) => {
            claude::set_limits_everywhere(home, on)?;
            done(match on {
                true => "On. The limits come with the next answer of a session".into(),
                false => "Claude Code has its own status line again".to_string(),
            })
        }
        Act::Usage => Ok(Event::Usage(ipc::call(home, &Request::Usage).await.unwrap_or_default())),
        Act::Browse(url) => {
            let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let opened = tokio::process::Command::new(program)
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
            match opened.is_ok_and(|s| s.success()) {
                true => done(String::new()),
                false => done(format!("Open it yourself: {url}")),
            }
        }
        Act::StartRun { room, file } => {
            let path = folder(&file);
            let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
            let (title, checks) = runs::checklist(&text);
            let title = title.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            let (commit, branch, _) = mcp::commit_of(path.parent().unwrap_or(&path)).await;
            let plan = Plan { room: Some(room), title, checks, commit, branch, again: None };
            let planned: Planned = ipc::call(home, &Request::PlanRun { caller: None, plan: Box::new(plan) }).await?;
            done(format!("The test run is started. {}", planned.remarks.join(" ")))
        }
        Act::RunAgain { room, run } => {
            let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
            let (commit, branch, _) = match rooms.iter().find(|(n, _)| *n == room) {
                Some((_, path)) => mcp::commit_of(path).await,
                None => (None, None, None),
            };
            let plan = Plan { room: Some(room), commit, branch, again: Some(run), ..Plan::default() };
            let planned: Planned = ipc::call(home, &Request::PlanRun { caller: None, plan: Box::new(plan) }).await?;
            done(format!("The test run is started again. {}", planned.remarks.join(" ")))
        }
        Act::Report { room, run, check, state, note } => {
            let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
            let commit = match rooms.iter().find(|(n, _)| *n == room) {
                Some((_, path)) => mcp::commit_of(path).await.0,
                None => None,
            };
            let report = Report { run: Some(run), check, state: state.into(), note, commit };
            done(ipc::call(home, &Request::Report { caller: None, report: Box::new(report) }).await?)
        }
        Act::Copy(text) => {
            tokio::task::spawn_blocking(move || copy(&text)).await?;
            done(String::new())
        }
        Act::Start => {
            ipc::ensure_running(home).await?;
            done("Kinwire is running".into())
        }
        Act::Restart => {
            ipc::stop(home).await?;
            ipc::ensure_running(home).await?;
            done("Kinwire is running again".into())
        }
    }
}

pub(crate) fn limits_menu() -> Layer {
    Layer::Menu {
        title: "Show how much of your plan is used?".into(),
        text: claude::LIMITS_MEAN.into(),
        items: vec![("No".into(), Choice::Close), ("Turn it on".into(), Choice::Do(Act::Limits(true)))],
        at: 0,
        chosen: None,
    }
}

pub(crate) fn fetch(home: &Home, tx: &UnboundedSender<Event>) {
    let (home, tx) = (home.clone(), tx.clone());
    tokio::spawn(async move {
        let data = tokio::time::timeout(Duration::from_secs(5), ipc::call::<Box<Overview>>(&home, &Request::Overview)).await;
        let remote = claude::settings_file().and_then(|file| claude::remote(&file)).map_err(|error| format!("{error:#}"));
        let _ = tx.send(Event::Remote(remote));
        let limits = claude::settings_file().and_then(|file| claude::limits(&file)).map_err(|error| format!("{error:#}"));
        let _ = tx.send(Event::Limits(limits));
        let _ = tx.send(Event::Data(data.unwrap_or_else(|_| Err(anyhow::anyhow!("kinwire does not answer")))));
    });
}

pub async fn open(home: Home) -> Result<()> {
    let (tx, mut rx) = unbounded_channel();
    let mut terminal = ratatui::try_init().context("this needs a real terminal; try: kinwire status")?;
    let _ = execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture);
    let keys = tx.clone();
    // Reading keys blocks, so it has a thread of its own, which ends with the program.
    std::thread::spawn(move || {
        while let Ok(input) = event::read() {
            // Only moving the mouse changes nothing, and there is a lot of that.
            let moved = matches!(&input, Input::Mouse(m) if matches!(m.kind, MouseEventKind::Moved | MouseEventKind::Drag(_)));
            if !moved && keys.send(Event::Input(input)).is_err() {
                break;
            }
        }
    });
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        usual(info);
    }));
    let mut app = App::new();
    // Quitting must not leave a change half done, such as a restart.
    let mut finishing = tokio::task::JoinSet::new();
    fetch(&home, &tx);
    let mut fetching = true;
    let mut tick = tokio::time::interval(REFRESH);
    let result = loop {
        if app.toast.as_ref().is_some_and(|(_, text, since)| text.is_empty() || since.elapsed() > TOAST) {
            app.toast = None;
        }
        if let Err(error) = terminal.draw(|frame| view::draw(&app, frame)) {
            break Err(error.into());
        }
        if app.quit {
            break Ok(());
        }
        let event = tokio::select! {
            event = rx.recv() => event,
            _ = tick.tick() => {
                if !fetching {
                    fetching = true;
                    fetch(&home, &tx);
                }
                continue;
            }
        };
        let Some(event) = event else { break Ok(()) };
        let changed = matches!(&event, Event::Answer(_, inner) if !matches!(**inner, Event::Page { .. }));
        fetching &= !matches!(event, Event::Data(_));
        for act in app.on(event) {
            let (home, tx, ticket) = (home.clone(), tx.clone(), app.ticket(&act));
            let must_finish = act.must_finish();
            let work = async move {
                let event = perform(&home, act).await.unwrap_or_else(|error| Event::Done(Err(error)));
                let _ = tx.send(Event::Answer(ticket, Box::new(event)));
            };
            match must_finish {
                true => drop(finishing.spawn(work)),
                false => drop(tokio::spawn(work)),
            }
        }
        if changed && !fetching {
            fetching = true;
            fetch(&home, &tx);
        }
    };
    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    let _ = tokio::time::timeout(Duration::from_secs(15), async { while finishing.join_next().await.is_some() {} }).await;
    result
}

#[cfg(test)]
mod tests;
