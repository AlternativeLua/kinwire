//! The window: `kinwire app`. It shows and changes the same things as the overview in the terminal, with the same state behind
//! it (`tui::App`), and opens sessions in terminals of its own.
//!
//! How it looks follows a few rules. Everything is grey, and what something means is said by a shape and a word. Space groups
//! things, not boxes and lines. There is one primary button at most, and an empty page says in one line what to do.

mod agents;
mod answers;
mod api;
mod appearance;
mod automations;
mod browser;
mod chat;
mod chat_view;
mod clusters;
mod code;
mod commands;
mod commit;
mod context;
mod desk;
mod dictate;
mod env;
mod github;
mod graphs;
mod history;
mod layers;
mod letters;
mod live;
mod machines;
mod menu;
mod morph;
mod motion;
mod notices;
mod overview;
mod pages;
mod panes;
mod parts;
mod picker;
mod plan;
mod presets;
#[cfg(feature = "gui-preview")]
pub mod preview;
mod reader;
mod rooms;
mod run;
mod search;
mod settings;
mod sidebar;
mod signs;
mod start;
mod suggest;
mod talk;
mod tally;
mod team;
mod terminal;
mod theme;
mod tools;
mod total;
mod web;

use crate::home::Home;
use crate::ipc::{self, Request};
use crate::tui::{self, Act, App as Brain, Event, Field, Layer, REFRESH, Row, Set, TOAST, Tab};
use anyhow::Result;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, AsyncWindowContext, Bounds, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, ListAlignment, ListState, Menu, MenuItem, OsAction,
    ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString, Styled as _, Subscription, WeakEntity, Window,
    WindowBounds, WindowOptions, actions,
    assets::{Assets, IconName, icon_assets},
    component::{
        TitleBar,
        input::{self, InputEvent, InputState},
    },
    div, point,
    prelude::FluentBuilder as _,
    px, size,
};
use parts::Mark;
use ratatui::crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyModifiers};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use terminal::Terminal;
use terminal::pty::Launch;
use theme::Look;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

actions!(kinwire, [NewSession, CloseSession, Back, Quit, Hide, HideOthers, ShowAll, Minimize, Settings]);
actions!(kinwire, [SuggestUp, SuggestDown, SuggestTake, SuggestAway, Drawer, Changes, Sidebar, Browser]);
actions!(kinwire, [Overview, Usage, Split]);

/// Goes to a conversation by its name.
#[derive(Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = kinwire, no_json)]
struct GoToTalk(String);

/// From the edge of the window to what is in the sidebar.
const SIDE_EDGE: f32 = 12.0;

/// How much is left of everything behind a dialog.
const BACK: f32 = 0.35;

const CONTEXT: &str = "Kinwire";
static LEAVING: AtomicBool = AtomicBool::new(false);

/// Whether the window closes for good. The system still tells it a few things then, and GPUI calls each of them an error.
pub fn is_leaving() -> bool {
    LEAVING.load(Ordering::Relaxed)
}

macro_rules! held {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}
/// Places the search knows by their names.
const PAGES: [(Tab, IconName); 3] =
    [(Tab::Overview, IconName::LayoutDashboard), (Tab::Usage, IconName::Gauge), (Tab::Settings, IconName::Settings)];

icon_assets!(
    MoreIcons,
    [
        CircleDot,
        ListChecks,
        MessageCircle,
        Gauge,
        Layers,
        ChartColumn,
        MousePointer2,
        Bookmark,
        Boxes,
        Server,
        ChartLine,
        SquarePen,
        ListFilter,
        Lock,
        LockOpen,
        X,
        GitBranch,
        FileDiff,
        Pencil,
        Archive,
        Paperclip,
        GitCommitHorizontal,
        Trash,
        ArrowDownLeft,
        ArrowUpRight,
        BellOff,
        CalendarDays,
        CheckCheck,
        Clock,
        CloudUpload,
        Crown,
        FilePen,
        FilePlus,
        FolderPlus,
        Hand,
        IdCard,
        KeyRound,
        TextQuote,
        CalendarClock,
        GitPullRequest,
        FolderGit2,
        CircleUserRound,
        Plug,
        BatteryCharging,
        BatteryPlus,
        BatteryWarning,
        BatteryLow,
        BatteryMedium,
        BatteryFull,
        Puzzle,
        Laptop,
        ListTodo,
        Mail,
        MessageCircleQuestionMark,
        PenLine,
        Radio,
        Repeat,
        RotateCcw,
        Send,
        SlidersHorizontal,
        Sparkles,
        SunMoon,
        Terminal,
        Timer,
        Unlink,
        UserRound,
        Users,
        WandSparkles,
        Wrench,
        Columns2,
        Brain,
        Feather,
        Gem,
        Leaf,
        Rocket,
        Zap,
        Mic,
        MemoryStick,
        HardDrive,
        Monitor,
        Activity,
        FlaskConical,
        Hammer,
        HandHelping,
        Bell,
        Eye,
        Moon
    ]
);

/// The sign of Kinwire: a K whose arms are wires to two others.
const LOGO: &str = "icons/kinwire.svg";

/// The logos of the agents, which belong to their makers. The drawings are from Lobe Icons.
fn brand(path: &str) -> Option<&'static [u8]> {
    Some(match path.strip_prefix("brands/")? {
        "claude" => include_bytes!("brands/claude.svg"),
        "codex" => include_bytes!("brands/codex.svg"),
        "grok" => include_bytes!("brands/grok.svg"),
        "antigravity" => include_bytes!("brands/antigravity.svg"),
        "ollama" => include_bytes!("brands/ollama.svg"),
        "lmstudio" => include_bytes!("brands/lmstudio.svg"),
        _ => return None,
    })
}

/// The icons of the kit, and those it does not bring along.
struct Icons;

impl gpui_kit::AssetSource for Icons {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!("logo.svg"))));
        }
        match path {
            motion::BEAD => return Ok(Some(Cow::Borrowed(include_bytes!("bead.svg")))),
            motion::CORE => return Ok(Some(Cow::Borrowed(include_bytes!("core.svg")))),
            _ => {}
        }
        if let Some(logo) = brand(path) {
            return Ok(Some(Cow::Borrowed(logo)));
        }
        match MoreIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        Assets.list(path)
    }
}

/// The way to the background program. Work runs beside the window, which never waits for it.
#[derive(Clone)]
struct Link {
    home: Home,
    tokio: Handle,
    events: UnboundedSender<Event>,
    /// Changes that must not be left half done when the person quits.
    finishing: Arc<Mutex<JoinSet<()>>>,
}

impl Link {
    fn perform(&self, act: Act, ticket: u64) {
        let (home, events, must_finish) = (self.home.clone(), self.events.clone(), act.must_finish());
        let work = async move {
            let event = tui::perform(&home, act).await.unwrap_or_else(|error| Event::Done(Err(error)));
            let _ = events.send(Event::Answer(ticket, Box::new(event)));
        };
        match must_finish {
            true => drop(self.finishing.lock().unwrap_or_else(|e| e.into_inner()).spawn_on(work, &self.tokio)),
            false => drop(self.tokio.spawn(work)),
        }
    }

    fn fetch(&self) {
        let _inside = self.tokio.enter();
        tui::fetch(&self.home, &self.events);
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Place {
    Page,
    /// Where the next conversation begins.
    New,
    Talk(String),
    Terminal(u64),
    /// Another agent, a person or a whole room, by its address.
    Agent(String),
    /// What begins by itself.
    Plans,
}

/// A session that runs in this window.
struct Open {
    id: u64,
    name: String,
    icon: &'static str,
    /// What the agent calls what it does.
    title: String,
    /// It rang while nobody looked.
    calls: bool,
    /// Why it is over, once it is.
    over: Option<String>,
    /// The agent that is made ready in it, where it is for that.
    sets_up: Option<crate::providers::Login>,
    launch: Launch,
    view: Entity<Terminal>,
    _told: Subscription,
}

/// What only this window asks. Everything else is a layer of the overview.
enum Front {
    Close(u64),
    /// Whether what Claude Code keeps of it goes as well.
    Delete(String, bool),
    /// Earlier sessions of Claude Code, and the project whose list they were chosen in.
    Forget(Vec<talk::past::Past>, Option<PathBuf>),
    /// The settled sessions of an environment, by its name.
    Clear(String, Vec<String>),
    Search(search::Palette),
    Settings(settings::Sheet),
    Commit(commit::Committing),
    Name(String, Entity<InputState>),
    Key(api::Adding),
    Clone(github::Cloning),
    Server(tools::NewServer),
    Plugin(tools::NewPlugin),
    Drop(tools::Gone),
    Cluster(clusters::Editing),
    ClusterCode(clusters::Inviting),
    Servers(clusters::Adding),
    /// Whether the browser forgets everything.
    ClearWeb,
    /// An automation that is made or changed.
    Plan(automations::Editing),
    Team(team::Setup),
    /// Whether this agent may be set up, and what that means.
    SetUp(crate::providers::Login, Vec<String>),
    /// One of the computers, by its name.
    Computer(String),
    /// What there is to say about a task, by its name.
    Job(String),
    Quit,
}

/// The fields of the form that is open.
struct Fields {
    of: String,
    lines: Vec<Entity<InputState>>,
    _changes: Vec<Subscription>,
}

pub struct Shell {
    brain: Brain,
    link: Option<Link>,
    look: Look,
    place: Place,
    /// What is open on the other side, and whether the person is on the left one.
    beside: Option<panes::Beside>,
    left: bool,
    focus: FocusHandle,
    /// The person goes through the lists with the keyboard, so the chosen row is shown.
    keys: bool,
    /// The row of the overview the keys are on, and all of them in the order they were drawn.
    at: Option<Row>,
    order: Vec<Row>,
    letters: letters::Letters,
    /// Sessions of other programs that were looked into, by their address.
    live: std::collections::HashMap<String, live::Live>,
    /// Quitting was asked for once already, over a message that was not sent.
    leaving: bool,
    scroll: [ScrollHandle; 6],
    sessions: Vec<Open>,
    next: u64,
    front: Option<Front>,
    chats: chat::Chats,
    notices: notices::Notices,
    /// What each computer is made of, and how busy each was lately.
    machines: Vec<(String, crate::wire::Machine)>,
    busy: std::collections::HashMap<String, std::collections::VecDeque<graphs::Sample>>,
    total: total::Total,
    /// Which graph the mouse is on, the computer it is of, and the look it is nearest to.
    graph_at: Option<(gpui_kit::SharedString, String, i64)>,
    measuring: bool,
    /// Counts on with every look at the background program.
    beat: usize,
    fields: Option<Fields>,
    reading: ListState,
    fetching: bool,
    /// The version of the background program, where it is another one.
    other_version: Option<String>,
    /// Whether agents find the command of this app, where that is not sure.
    command: crate::reach::Stands,
    program: PathBuf,
    path: Option<String>,
}

/// Does this in the window, for work that ran beside it. The system can hold the window for a while, for example while the
/// person drags it, and nothing can be changed in it then. So this waits, or what came in would be lost, and whoever listens
/// would take the window for closed. Nothing comes back once it really is.
async fn reach<T: 'static, R>(
    this: &WeakEntity<T>,
    cx: &mut AsyncApp,
    what: impl FnOnce(&mut T, &mut Window, &mut Context<T>) -> R,
) -> Option<R> {
    let mut what = Some(what);
    loop {
        let done = this.update_in(cx, |this, window, cx| what.take().map(|what| what(this, window, cx)));
        if let Ok(done) = done {
            return done;
        }
        this.upgrade()?;
        cx.background_executor().timer(Duration::from_millis(15)).await;
    }
}

fn key(code: KeyCode) -> Event {
    Event::Input(Input::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

impl Shell {
    fn new(link: Option<Link>, chats: chat::Chats, look: Look, program: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut brain = Brain::new();
        // Every room has a place of its own here, so none is left out.
        brain.chosen = Some(Vec::new());
        // The person goes on where they were last.
        let place = chats.talks.iter().find(|t| !t.thread.settled).map(|t| Place::Talk(t.thread.id.clone()));
        Self {
            brain,
            link,
            look,
            place: place.unwrap_or(Place::New),
            beside: None,
            left: true,
            focus: cx.focus_handle(),
            keys: false,
            at: None,
            order: Vec::new(),
            letters: letters::Letters::default(),
            live: Default::default(),
            leaving: false,
            scroll: Default::default(),
            sessions: Vec::new(),
            next: 0,
            front: None,
            chats,
            notices: Default::default(),
            machines: Vec::new(),
            busy: Default::default(),
            graph_at: None,
            total: Default::default(),
            measuring: false,
            beat: 0,
            fields: None,
            reading: ListState::new(0, ListAlignment::Bottom, px(600.0)),
            fetching: false,
            other_version: None,
            command: crate::reach::Stands::Fine,
            program,
            path: None,
        }
    }

    /// Listens to the background program for as long as the window is open.
    fn listen(&mut self, mut events: UnboundedReceiver<Event>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                if reach(&this, cx, |this, window, cx| this.event(event, window, cx)).await.is_none() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            while reach(&this, cx, |this, window, cx| this.tick(window, cx)).await.is_some() {
                cx.background_executor().timer(REFRESH).await;
            }
        })
        .detach();
        self.ask_version(window, cx);
        self.ask_path(cx);
    }

    /// Runs work of the background program and comes back with its answer.
    fn ask<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = &self.link else { return };
        let work = link.tokio.spawn(work);
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            if let Ok(answer) = work.await {
                reach(&this, cx, |this, window, cx| then(this, answer, window, cx)).await;
            }
        })
        .detach();
    }

    fn ask_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.link.as_ref().map(|l| l.home.clone()) else { return };
        let status = async move {
            // An earlier one that still runs from before an update makes way.
            ipc::up_to_date(&home).await?;
            ipc::call::<ipc::Status>(&home, &Request::Status).await
        };
        let then = |this: &mut Self, status: Result<ipc::Status>, _: &mut Window, cx: &mut Context<Self>| {
            this.other_version = status.ok().map(|s| s.version).filter(|v| v != env!("CARGO_PKG_VERSION"));
            cx.notify();
        };
        self.ask(status, then, window, cx);
    }

    /// Opened from the desktop, the window knows only the usual folders for programs. Agents need the person's own.
    fn ask_path(&mut self, cx: &mut Context<Self>) {
        use std::io::IsTerminal as _;
        if std::io::stdin().is_terminal() {
            return;
        }
        let found = cx.background_spawn(async move {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            let mut command = std::process::Command::new(shell);
            command
                .args(["-l", "-i", "-c", "echo; echo kinwire-path; /usr/bin/printenv PATH"])
                .stdin(std::process::Stdio::null());
            let out = command.stderr(std::process::Stdio::null()).output().ok()?;
            let text = String::from_utf8(out.stdout).ok()?;
            text.split_once("kinwire-path\n").map(|(_, path)| path.trim().to_string()).filter(|p| p.contains('/'))
        });
        cx.spawn(async move |this, cx| {
            let path = found.await;
            reach(&this, cx, |this, _, cx| {
                this.path = path;
                this.look_for_command(cx);
            })
            .await;
        })
        .detach();
    }

    fn whole_path(&self) -> std::ffi::OsString {
        self.path.clone().map_or_else(|| std::env::var_os("PATH").unwrap_or_default(), Into::into)
    }

    /// An app that was only put into its folder has no command yet.
    fn look_for_command(&mut self, cx: &mut Context<Self>) {
        let (exe, path) = (self.program.clone(), self.whole_path());
        if !crate::reach::in_bundle(&exe) {
            return;
        }
        let found = cx.background_spawn(async move { crate::reach::look(&exe, &path) });
        cx.spawn(async move |this, cx| {
            let stands = found.await;
            reach(&this, cx, |this, _, cx| {
                this.command = stands;
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    fn add_command(&mut self, cx: &mut Context<Self>) {
        let (exe, path, stands) = (self.program.clone(), self.whole_path(), self.command.clone());
        let added = cx.background_spawn(async move {
            let home = std::env::home_dir().ok_or_else(|| anyhow::anyhow!("no home directory"))?;
            crate::reach::add(&exe, &stands, &path, &home, &std::env::var("SHELL").unwrap_or_default())
        });
        cx.spawn(async move |this, cx| {
            let added = added.await;
            reach(&this, cx, |this, _, cx| {
                match added {
                    Ok(words) => {
                        this.command = crate::reach::Stands::Fine;
                        this.say(true, words);
                    }
                    Err(error) => this.say(false, pages::sentence(&format!("{error:#}"))),
                }
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// The same strip as for other trouble, while agents would not find Kinwire.
    fn command_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::reach::Stands;
        let (words, button) = match &self.command {
            Stands::Fine => return None,
            Stands::Away => {
                ("Move Kinwire to the Applications folder and open it there, so that agents find it".to_string(), None)
            }
            Stands::Missing => ("Agents need the command kinwire, which is not there yet".into(), Some("Add it")),
            Stands::Older(path, version) => {
                (format!("Agents use an older Kinwire, {version} in {}", start::short(path)), Some("Use this one"))
            }
        };
        let add = button.map(|label| {
            let button = parts::text_button("add-command", label).icon(IconName::Plus);
            button.on_click(cx.listener(|this, _, _, cx| this.add_command(cx)))
        });
        let away = parts::icon_button("no-command", IconName::X, "Not now").on_click(cx.listener(|this, _, _, cx| {
            this.command = Stands::Fine;
            cx.notify();
        }));
        let strip = div().flex().flex_none().items_center().gap_2().mx(px(parts::EDGE)).my_3().px_3().py_2();
        let strip = strip.rounded(theme::corner(8.0)).bg(theme::raised()).child(parts::mark(Mark::Waits));
        Some(strip.child(div().flex_1().min_w_0().child(words)).children(add).child(away).into_any_element())
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.brain.toast.as_ref().is_some_and(|(_, text, since)| text.is_empty() || since.elapsed() > TOAST) {
            self.brain.toast = None;
            cx.notify();
        }
        if self.is_reading()
            && let Some(reader) = &self.brain.session
        {
            reader.at_top(self.reading.logical_scroll_top().item_ix < 4);
        }
        self.act(|_| Vec::new(), window, cx);
        if self.shows(&Place::Page) && self.brain.tab == Tab::Overview {
            // GitHub is only asked while someone looks at issues, which are a part of this page here.
            let acts = self.on_tab(Tab::Issues, |brain| brain.with(|_| Vec::new()));
            self.perform(acts, window, cx);
        }
        self.read_letters(window, cx);
        self.follow_live(window, cx);
        self.measure(window, cx);
        if self.shows(&Place::Page) && self.brain.tab == Tab::Overview {
            self.count_total(window, cx);
        }
        if self.beat.is_multiple_of(6) {
            self.look_for_work(window, cx);
            self.gather(window, cx);
            self.answer_for_computer(cx);
        }
        self.beat += 1;
        if self.has_new_notices() {
            cx.notify();
        }
        // The time it has worked for goes on.
        let mut runs = false;
        self.on_each_side(|this| {
            runs |= this.open_talk().is_some_and(talk::Talk::runs);
            this.look_at_pull(false, cx);
        });
        self.rest_webs();
        self.run_plans(cx);
        if runs {
            cx.notify();
        }
        self.fetch();
    }

    fn fetch(&mut self) {
        if let Some(link) = self.link.as_ref().filter(|_| !self.fetching) {
            self.fetching = true;
            link.fetch();
        }
    }

    fn event(&mut self, mut event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if self.live_came(&mut event, cx) || self.letter_came(&event, window, cx) {
            return;
        }
        let mut changed = false;
        let mut page = None;
        match &event {
            Event::Data(_) => self.fetching = false,
            Event::Answer(_, inner) => match &**inner {
                Event::Page { back, .. } => page = Some((*back, self.pieces())),
                Event::Done(_) => changed = true,
                _ => changed = true,
            },
            _ => {}
        }
        let fresh = matches!(event, Event::Data(Ok(_)));
        self.tell(event, window, cx);
        if fresh {
            self.notice_news(cx);
        }
        if let Some((back, before)) = page {
            let now = self.pieces();
            match (before, back) {
                (0, _) => self.reading.reset(now),
                _ if now < before => self.reading.reset(now),
                (_, true) => self.reading.splice(0..0, now - before),
                (_, false) => self.reading.splice(before..before, now - before),
            }
        }
        if changed {
            self.fetch();
            if self.other_version.is_some() {
                self.ask_version(window, cx);
            }
        }
        cx.notify();
    }

    fn pieces(&self) -> usize {
        self.brain.session.as_ref().map_or(0, |r| r.pieces.len())
    }

    /// The overview in the terminal has more pages than there are here, and what a row does depends on its page.
    fn on_tab<R>(&mut self, tab: Tab, what: impl FnOnce(&mut Brain) -> R) -> R {
        let before = std::mem::replace(&mut self.brain.tab, tab);
        let done = what(&mut self.brain);
        self.brain.tab = before;
        done
    }

    /// Changes something and does what follows from it.
    fn act(&mut self, what: impl FnOnce(&mut Brain) -> Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.brain.with(what);
        self.perform(acts, window, cx);
    }

    /// The same for what the overview is told. It counts what it waits for by itself, so this never goes through `act`.
    fn tell(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.brain.on(event);
        self.perform(acts, window, cx);
    }

    fn perform(&mut self, acts: Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        for act in acts {
            let ticket = self.brain.ticket(&act);
            match &self.link {
                Some(link) => link.perform(act, ticket),
                #[cfg(feature = "gui-preview")]
                None => {
                    if let Some(event) = preview::answer(&act) {
                        let event = Event::Answer(ticket, Box::new(event));
                        cx.defer_in(window, move |this, window, cx| this.event(event, window, cx));
                    }
                }
                #[cfg(not(feature = "gui-preview"))]
                None => drop(act),
            }
        }
        // Writing to someone is a place here, and no dialog.
        if let Some(Layer::Write { to, .. }) = self.brain.layers.last() {
            let to = to.clone();
            self.go_to_agent(&to, window, cx);
        }
        self.show_fields(window, cx);
    }

    /// As if this key was pressed in the overview, for whoever clicks.
    fn press(&mut self, code: KeyCode, window: &mut Window, cx: &mut Context<Self>) {
        self.tell(key(code), window, cx);
        cx.notify();
    }

    fn is_reading(&self) -> bool {
        self.brain.layers.iter().any(|l| matches!(l, Layer::Session))
    }

    /// The dialog on top, if there is one.
    fn layer(&self) -> Option<&Layer> {
        self.brain.layers.last().filter(|l| !matches!(l, Layer::Session))
    }

    /// Fields for the form on top. What is typed goes to the form with every key, so nothing gets lost with them.
    fn show_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let of = match self.brain.layers.last() {
            Some(Layer::Ask { form, .. }) => format!("ask {form:?}"),
            _ => String::new(),
        };
        if self.fields.as_ref().map_or("", |f| &f.of) == of {
            return;
        }
        let had = self.fields.take().is_some();
        let (mut lines, mut changes) = (Vec::new(), Vec::new());
        match self.brain.layers.last() {
            Some(Layer::Ask { fields, .. }) => {
                for (n, field) in fields.iter().enumerate() {
                    let value: String = field.text.iter().collect();
                    let line = cx.new(|cx| InputState::new(window, cx).default_value(value));
                    changes.push(cx.subscribe_in(&line, window, move |this, line, event, window, cx| match event {
                        InputEvent::Change => {
                            let value = line.read(cx).value();
                            if let Some(Layer::Ask { fields, problem, .. }) = this.brain.layers.last_mut() {
                                problem.clear();
                                fields[n] = Field::new(fields[n].label, &value);
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => {
                            // On to what is still empty, and otherwise it is done.
                            let lines = this.fields.iter().flat_map(|f| &f.lines);
                            let empty = lines.skip(n + 1).find(|l| l.read(cx).value().trim().is_empty()).cloned();
                            match empty {
                                Some(next) => next.update(cx, |next, cx| next.focus(window, cx)),
                                None => this.submit(window, cx),
                            }
                        }
                        _ => {}
                    }));
                    lines.push(line);
                }
            }
            _ => {
                if had {
                    self.focus_back(window, cx);
                }
                return;
            }
        }
        if let Some(first) = lines.first() {
            first.update(cx, |line, cx| line.focus(window, cx));
        }
        self.fields = Some(Fields { of, lines, _changes: changes });
    }

    /// Lets the person point at a folder or a file, instead of typing where it is.
    fn choose_path(&mut self, n: usize, file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = Some(if file { "Choose file" } else { "Choose folder" }.into());
        let answer = cx.prompt_for_paths(PathPromptOptions { files: file, directories: !file, multiple: false, prompt });
        let Some((line, of)) = self.fields.as_ref().and_then(|f| Some((f.lines.get(n)?.clone(), f.of.clone()))) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            reach(&this, cx, |this, window, cx| {
                // Another form can be open by now.
                if this.fields.as_ref().is_some_and(|f| f.of == of) {
                    let path = path.display().to_string();
                    line.update(cx, |line, cx| line.set_value(path.clone(), window, cx));
                    if let Some(Layer::Ask { fields, problem, .. }) = this.brain.layers.last_mut() {
                        problem.clear();
                        fields[n] = Field::new(fields[n].label, &path);
                    }
                    cx.notify();
                }
            })
            .await;
        })
        .detach();
    }

    /// Sends the form or the message on top.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Layer::Ask { sent: None, .. }) = self.brain.layers.last() {
            self.act(|brain| brain.submit(), window, cx);
        }
        cx.notify();
    }

    fn focus_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(Front::Settings(sheet)), None) = (&self.front, self.layer()) {
            return sheet.search.clone().update(cx, |search, cx| search.focus(window, cx));
        }
        if self.front.is_some() || self.layer().is_some() {
            return window.focus(&self.focus, cx);
        }
        let terminal = match &self.place {
            Place::Terminal(id) => self.sessions.iter().find(|s| s.id == *id).map(|s| s.view.focus_handle(cx)),
            Place::New | Place::Talk(_) | Place::Agent(_) => self.chats.composer.as_ref().map(|c| c.area.focus_handle(cx)),
            Place::Page | Place::Plans => None,
        };
        window.focus(&terminal.unwrap_or_else(|| self.focus.clone()), cx);
    }

    fn go(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == Tab::Settings {
            return self.open_settings(window, cx);
        }
        self.turn_to(&Place::Page);
        self.place = Place::Page;
        self.front = None;
        self.keys = false;
        self.act(
            |brain| {
                brain.layers.retain(|l| !matches!(l, Layer::Session));
                brain.go(tab);
                Vec::new()
            },
            window,
            cx,
        );
        self.focus_back(window, cx);
        cx.notify();
    }

    fn go_to_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.turn_to(&Place::Terminal(id));
        self.place = Place::Terminal(id);
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.calls = false;
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Opens what a row stands for.
    fn open_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Row::Computer(name) => self.open_computer(&name, window, cx),
            row => self.open_row_menu(row, window, cx),
        }
    }

    /// The same as the overview in the terminal does it.
    fn open_row_menu(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        self.keys = false;
        self.on_row(row, Brain::open, window, cx);
        self.focus_front(window, cx);
        cx.notify();
    }

    /// Does something with a row, as if the person was on its page in the terminal.
    fn on_row(&mut self, row: Row, does: impl FnOnce(&mut Brain) -> Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        let tab = row.tab();
        let acts = self.on_tab(tab, |brain| {
            brain.with(|brain| {
                brain.row[tab as usize] = Some(row);
                brain.settle();
                does(brain)
            })
        });
        self.perform(acts, window, cx);
    }

    /// Dialogs without fields take the arrows and enter through the window itself.
    fn focus_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.is_none() && (self.layer().is_some() || self.is_reading()) {
            window.focus(&self.focus, cx);
        }
    }

    /// Puts a setting to one of its values.
    fn set_to(&mut self, set: Set, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, now)) = self.brain.values(&set) else { return };
        self.change(set, to as isize - now as isize, window, cx);
    }

    fn change(&mut self, set: Set, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if by == 0 {
            return;
        }
        self.on_row(Row::Set(set), |brain| brain.change(by), window, cx);
        self.focus_front(window, cx);
        cx.notify();
    }

    /// Opens what the window begins with, once there is one.
    fn begin_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.place.clone() {
            Place::Talk(id) => self.go_to_talk(&id, window, cx),
            _ => self.new_session(window, cx),
        }
    }

    /// What the person wants to see first.
    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.look.first {
            theme::First::New => self.new_session(window, cx),
            theme::First::Overview => self.go(Tab::Overview, window, cx),
            // That is where it begins anyway.
            theme::First::Last => {}
        }
    }

    fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.look = look;
        // For sessions that start from now on.
        self.chats.engine.remote = look.remote;
        self.chats.web.set_on(look.browser);
        self.chats.desk.set_on(look.computer);
        look.show(cx);
        self.on_each_side(|this| {
            if let Some(area) = this.chats.composer.as_ref().map(|c| c.area.clone()) {
                area.update(cx, |area, cx| area.set_submit_on_enter(look.enter, cx));
            }
            this.draw_again();
        });
        if let Some(Err(error)) = self.link.as_ref().map(|l| look.save(&l.home)) {
            self.brain.toast = Some((false, format!("Not kept: {error:#}"), Instant::now()));
        }
        cx.notify();
    }

    fn close_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let runs = self.sessions.iter().any(|s| s.id == id && s.over.is_none());
        match runs {
            true => {
                self.front = Some(Front::Close(id));
                window.focus(&self.focus, cx);
            }
            false => self.end_session(id, window, cx),
        }
        cx.notify();
    }

    fn end_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.sessions.iter().position(|s| s.id == id);
        self.sessions.retain(|s| s.id != id);
        if self.leave(&Place::Terminal(id), window, cx) {
            // The one that took its place, or the last.
            let next = at.and_then(|at| self.sessions.get(at).or(self.sessions.last())).map(|s| s.id);
            self.place = next.map_or(Place::New, Place::Terminal);
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Asks before running sessions or an unsent message are lost. Returns whether the window may close now.
    fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.running() > 0 && !matches!(self.front, Some(Front::Quit)) {
            self.front = Some(Front::Quit);
            window.focus(&self.focus, cx);
            return false;
        }
        let unsent = self.chats.notes.iter().find(|(_, words)| !words.is_empty()).map(|(to, _)| to.clone());
        if let Some(to) = unsent.filter(|_| !std::mem::replace(&mut self.leaving, true)) {
            let who = self.brain.data.as_ref().map_or(to.clone(), |d| tui::view::name_of(d, &to));
            self.say(false, format!("Your message to {who} is not sent. Quit again to leave without it"));
            return false;
        }
        self.brain.quit = true;
        if self.brain.quit {
            self.leave_talks();
            self.sessions.clear();
            self.chats.shells.clear();
            LEAVING.store(true, Ordering::Relaxed);
        }
        self.brain.quit
    }

    /// How many agents work here right now.
    fn running(&self) -> usize {
        self.sessions.iter().filter(|s| s.over.is_none()).count() + self.chats.talks.iter().filter(|t| t.runs()).count()
    }

    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_quit(window, cx) {
            cx.quit();
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What was opened from the settings lies on top of them.
        if self.close_picker(window, cx) || self.close_mind(window, cx) {
            return;
        }
        if std::mem::take(&mut self.notices.open) {
            return cx.notify();
        }
        // From the page of one environment to all of them.
        if let Some(Front::Settings(sheet)) = self.front.as_mut().filter(|_| self.brain.layers.is_empty())
            && sheet.room.is_some()
        {
            sheet.show_room(None);
            // What had the focus can be gone with that page.
            self.focus_back(window, cx);
            return cx.notify();
        }
        let below = matches!(self.front, Some(Front::Settings(_))) && self.layer().is_some();
        if !below && let Some(front) = self.front.take() {
            self.focus_back(window, cx);
            // Those are opened from the settings, and one goes back to where one was.
            let from = match &front {
                Front::Cluster(_) | Front::ClusterCode(_) | Front::Servers(_) => Some(settings::CLUSTERS),
                Front::Server(_) | Front::Plugin(_) => Some(settings::PLUGINS),
                Front::Key(_) => Some(settings::ACCOUNTS),
                Front::ClearWeb => Some(settings::WINDOW),
                Front::Drop(gone) => gone.page(),
                _ => None,
            };
            if let Some(page) = from {
                self.open_settings_at(page, window, cx);
            }
        } else if !self.brain.layers.is_empty() {
            self.press(KeyCode::Esc, window, cx);
        }
        cx.notify();
    }

    /// Keys on pages and in dialogs without fields. Letters that do something, as in the terminal, are left out: nothing here
    /// says so, and whoever types without looking would start things they never meant.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if !self.focus.is_focused(window) || held.platform || held.control || held.alt {
            return;
        }
        if self.chats.picker.is_some() {
            self.keys = true;
            self.picker_key(&event.keystroke.key, window, cx);
            return cx.stop_propagation();
        }
        let asks = self.layer().is_some();
        if self.front.is_some() && !(asks && matches!(self.front, Some(Front::Settings(_)))) {
            return;
        }
        if self.is_reading() && !asks {
            if event.keystroke.key == "end" {
                self.reading.scroll_to_end();
            }
            return cx.notify();
        }
        if self.place != Place::Page && !asks {
            return;
        }
        let code = match event.keystroke.key.as_str() {
            "up" | "k" => KeyCode::Up,
            "down" | "j" => KeyCode::Down,
            "enter" => KeyCode::Enter,
            "space" => KeyCode::Char(' '),
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            _ => return,
        };
        self.keys = true;
        if !asks && self.brain.tab == Tab::Overview {
            match code {
                KeyCode::Up => self.move_mark(-1),
                KeyCode::Down => self.move_mark(1),
                KeyCode::PageUp => self.move_mark(-10),
                KeyCode::PageDown => self.move_mark(10),
                KeyCode::Home => self.move_mark(isize::MIN + 1),
                KeyCode::End => self.move_mark(isize::MAX),
                _ => {
                    if let Some(row) = self.at.clone() {
                        self.open_row(row, window, cx);
                        self.keys = true;
                    }
                }
            }
            cx.stop_propagation();
            return cx.notify();
        }
        self.press(code, window, cx);
        self.focus_front(window, cx);
        cx.stop_propagation();
    }

    /// For tests, in words.
    #[cfg(feature = "gui-preview")]
    fn state(&self, cx: &App) -> String {
        let front = match &self.front {
            Some(Front::Close(id)) => format!("close {id}?"),
            Some(Front::Quit) => "quit?".into(),
            Some(Front::Delete(id, kept)) => format!("delete {id}?{}", if *kept { " everywhere" } else { "" }),
            Some(Front::Forget(all, _)) => format!("forget {:?}?", all.iter().map(|p| &p.title).collect::<Vec<_>>()),
            Some(Front::Clear(name, ids)) => format!("clear {} of {name}?", ids.len()),
            Some(Front::Name(..)) => "name?".into(),
            Some(Front::Key(adding)) => adding.state(),
            Some(Front::Clone(cloning)) => cloning.state(),
            Some(Front::Server(new)) => new.state(),
            Some(Front::Plugin(new)) => new.state(),
            Some(Front::Drop(gone)) => format!("remove {}?", gone.name()),
            Some(Front::ClearWeb) => "forget the browser?".into(),
            Some(Front::Cluster(_)) => "cluster?".into(),
            Some(Front::ClusterCode(inviting)) => inviting.state(),
            Some(Front::Servers(adding)) => adding.state(),
            Some(Front::Plan(editing)) => editing.state(),
            Some(Front::Team(_)) => "team?".into(),
            Some(Front::Job(id)) => format!("job {id}"),
            Some(Front::SetUp(login, _)) => format!("set up {}?", login.key()),
            Some(Front::Computer(name)) => format!("computer {name}"),
            Some(Front::Search(palette)) => palette.state(),
            Some(Front::Commit(c)) => c.state(),
            Some(Front::Settings(sheet)) => format!("{}, {:?}", sheet.state(), self.brain.layers.last()),
            None => format!("{:?}", self.brain.layers.last()),
        };
        let place = match self.place.clone() {
            Place::Page => self.brain.tab.name().to_string(),
            Place::Plans => "automations".into(),
            Place::Terminal(id) => format!("terminal {id}"),
            Place::New => format!(
                "new, {:?} in {:?}, led by {:?}",
                self.chats.draft.words.text, self.chats.draft.options, self.chats.draft.team
            ),
            Place::Talk(id) => match self.chats.talk(&id) {
                Some(t) => {
                    let (t, items) = (t, format!("{:?}", t.thread.items));
                    let asks = t.asks.iter().map(|a| a.title.as_str()).collect::<Vec<_>>();
                    let (runs, options) = (t.runs(), &t.thread.options);
                    let title = &t.thread.title;
                    let queue = t.queue.iter().map(|w| w.text.as_str()).collect::<Vec<_>>();
                    let pictures = t.thread.draft.images.len();
                    format!(
                        "talk {title:?}, followed: {}, runs: {runs}, asks: {asks:?}, queue: {queue:?}, pictures: {pictures}, {options:?}, {items}, led by {:?}",
                        t.remote.is_some(),
                        t.thread.team
                    )
                }
                None => "a talk that is gone".into(),
            },
            Place::Agent(to) => {
                let live = self.live.get(&to).filter(|_| self.shows_live(&to));
                let said = live.map(|l| l.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
                format!("agent {to}, {:?}, live: {said:?}", self.chats.notes.get(&to).map(|w| &w.text))
            }
        };
        let sessions = self.sessions.iter().map(|s| format!("{} {:?} {:?}", s.id, s.title, s.over)).collect::<Vec<_>>();
        let said = self.brain.toast.as_ref().map(|(_, text, _)| text);
        let talks = self.chats.talks.iter().map(|t| {
            let word = chat::Chats::state(t).map_or("", |(_, word)| word);
            let stands = [("settled", t.thread.settled), ("favourite", t.thread.favourite)];
            let stands = stands.iter().filter(|(_, is)| *is).map(|(word, _)| *word).collect::<Vec<_>>().join(" ");
            format!("{:?} {word} {stands}", t.thread.title)
        });
        let talks = talks.collect::<Vec<_>>().join(", ");
        let offers = self.chats.suggest.iter().flat_map(|s| &s.offers).map(|o| o.label.as_str()).collect::<Vec<_>>();
        let left = self.chats.uncommitted.values().flatten().flatten().map(|c| c.path.as_str()).collect::<Vec<_>>();
        let jobs = self.brain.data.iter().flat_map(|d| &d.jobs).map(|j| format!("{} to {}: {}", j.state, j.to, j.text));
        let jobs = jobs.collect::<Vec<_>>();
        let (offers, drawers) = (format!("offers: {offers:?}"), format!("drawers: {}", self.chats.drawers.len()));
        let webs = self.chats.screens.iter().filter(|(id, _)| self.chats.web_open.contains(*id));
        let webs = webs.map(|(_, (screen, _))| screen.read(cx).state()).collect::<Vec<_>>().join("; ");
        format!(
            "automations: {}\nbrowser: {webs}\n{offers}\n{drawers}\nnotices: {}\ntasks: {jobs:?}\nunread: {:?}\nbeside: {:?}\nnot committed: {left:?}\nplace: {place}\nfront: {front}\nsaid: {said:?}\ntalks: {talks}\nsessions: {}",
            self.plans_state(),
            self.notices.state(),
            self.unread_from(),
            self.beside.as_ref().map(|b| &b.place),
            sessions.join(", ")
        )
    }

    fn toggle_side(&mut self, cx: &mut Context<Self>) {
        parts::set_side(!parts::side_shown());
        cx.notify();
    }

    /// One half of the window, or all of it.
    fn one_side(&mut self, both: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let left = self.left;
        // Only what is at the left edge has to leave room for what stands at that corner.
        parts::set_corner(!both || left);
        let page = match self.place.clone() {
            Place::Terminal(id) => self.session_page(id, cx),
            Place::New => self.new_page(cx),
            Place::Talk(_) => self.talk_page(window, cx),
            Place::Agent(to) => self.agent_page(&to, cx),
            Place::Page if self.is_reading() => self.reader_page(cx),
            Place::Page => self.page(window, cx),
            Place::Plans => self.plans_page(cx),
        };
        // What comes rises a little, once for each place. The lines of a page do so one after the other, by themselves.
        let page = match &self.place {
            Place::Page if !self.is_reading() => page,
            place => {
                let id = SharedString::from(format!("come-{place:?}"));
                motion::come(div().flex().flex_col().flex_1().min_h_0().child(page), id, 0).into_any_element()
            }
        };
        div()
            .id(if left { "left-side" } else { "right-side" })
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(both, |side| {
                side.when(!left, |side| side.border_l_1().border_color(theme::line()))
                    // Before anything in it takes the press, so that it counts for this side.
                    .capture_any_mouse_down(cx.listener(move |this, _, window, cx| this.go_to_side(left, window, cx)))
            })
            .child(page)
            .into_any_element()
    }

    /// Opens a second side, or closes this one.
    fn side_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (icon, name) = match self.beside.is_some() {
            true => (IconName::X, "Close this side"),
            false => (IconName::Columns2, "Open another session beside this"),
        };
        let button = parts::morph_button(if self.left { "split" } else { "split-right" }, icon, name);
        let button = button.tooltip_with_action(name, &Split, Some(CONTEXT));
        let mut all = vec![button.on_click(cx.listener(|this, _, window, cx| this.split(window, cx))).into_any_element()];
        // Where the system draws no frame, the window has its buttons at the right, as elsewhere.
        if parts::own_frame() && (self.beside.is_none() || !self.left) {
            let smaller = parts::icon_button("minimize", IconName::Minus, "Minimize");
            let larger = parts::icon_button("maximize", IconName::Maximize, "Maximize or restore");
            let close = parts::icon_button("close-window", IconName::X, "Quit Kinwire");
            all.push(smaller.on_click(|_, window, _| window.minimize_window()).into_any_element());
            all.push(larger.on_click(|_, window, _| window.zoom_window()).into_any_element());
            all.push(close.on_click(cx.listener(|this, _, window, cx| this.quit(window, cx))).into_any_element());
        }
        all
    }

    /// The background program is from before agents could work together, which its version alone does not tell.
    fn is_behind(&self) -> bool {
        self.brain.data.as_ref().is_some_and(|d| d.speaks < crate::wire::SPEAKS)
    }

    /// Says what is wrong with the background program, and offers the way out.
    fn trouble(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (words, button, act) = match (&self.brain.problem, &self.other_version) {
            (Some(problem), _) => (crate::gui::pages::sentence(problem), "Start it", Act::Start),
            (None, Some(version)) => {
                let own = env!("CARGO_PKG_VERSION");
                (format!("Kinwire {version} still runs in the background, and this is {own}"), "Restart it", Act::Restart)
            }
            _ if self.is_behind() => {
                let words = "An older Kinwire still runs in the background. Restart it, and you can add agents to a session";
                (words.into(), "Restart it", Act::Restart)
            }
            _ => return None,
        };
        let busy = self.brain.busy().is_some();
        let press = cx.listener(move |this, _, window, cx| {
            let act = act.clone();
            this.act(|_| vec![act], window, cx);
            cx.notify();
        });
        let button = parts::text_button("repair", if busy { "One moment…" } else { button }).icon(IconName::RotateCw);
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .mx(px(parts::EDGE))
                .my_3()
                .px_3()
                .py_2()
                .rounded(theme::corner(8.0))
                .bg(theme::raised())
                .child(parts::mark(Mark::Bad))
                .child(div().flex_1().min_w_0().child(words))
                .child(button.when(!busy, |b| b.on_click(press)))
                .into_any_element(),
        )
    }

    /// What was just done, or what goes on.
    fn notice(&self) -> Option<AnyElement> {
        let (sign, text) = match (self.brain.busy(), &self.brain.toast) {
            (Some(busy), _) => (Mark::Works, format!("{busy}…")),
            (_, Some((good, text, _))) if !text.is_empty() => (if *good { Mark::Good } else { Mark::Bad }, text.clone()),
            _ => return None,
        };
        let card = div()
            .id("notice")
            .flex()
            .items_center()
            .gap_2()
            .max_w(px(520.0))
            .px_3()
            .py_2()
            .rounded(theme::corner(10.0))
            .bg(theme::floating())
            .shadow(theme::shadow())
            .child(parts::mark(sign))
            .child(div().min_w_0().child(text.clone()));
        let card = motion::come(card, SharedString::from(text), 0);
        // Below the header, as people write at the bottom.
        Some(
            div()
                .absolute()
                .top(px(parts::HEADER + 4.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(card)
                .into_any_element(),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ((_, both), here) = (self.wide(window), self.left);
        let sides: Vec<AnyElement> = match both {
            true => [true, false]
                .map(|left| {
                    parts::set_away(left != here);
                    self.on_side(left, |this| this.one_side(true, window, cx))
                })
                .into(),
            false => vec![self.one_side(false, window, cx)],
        };
        parts::set_away(false);
        // Always at the same place, whether the sidebar is there or not.
        let name = if parts::side_shown() { "Hide the sidebar" } else { "Show the sidebar" };
        let corner =
            parts::morph_button("sidebar", if parts::side_shown() { IconName::PanelLeft } else { IconName::PanelLeftOpen }, name)
                .tooltip_with_action(name, &Sidebar, Some(CONTEXT))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_side(cx)));
        let corner = div()
            .absolute()
            .left(px(parts::CORNER))
            .h(px(parts::HEADER))
            .flex()
            .items_center()
            .gap_1()
            .child(div().occlude().child(corner))
            // It goes along, as it has no other place without the sidebar.
            .when(!parts::side_shown(), |top| top.child(div().occlude().child(self.bell(cx))));
        // At the bottom, where nothing else of the window ever is.
        let trouble = self.trouble(cx).or_else(|| self.command_note(cx));
        // Tests say themselves whether there is a frame.
        if cfg!(target_os = "linux") && !cfg!(feature = "gui-preview") {
            parts::set_own_frame(matches!(window.window_decorations(), gpui_kit::Decorations::Client { .. }));
        }
        let front = self.front_layer(window, cx);
        let back = match front.len() {
            0 => 1.0,
            1 => BACK,
            // The settings step back as well then, and nobody can read two pages through each other.
            _ => 0.0,
        };
        div()
            .id("kinwire")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .capture_any_mouse_down(|event, _, _| parts::pressed(event.position))
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &Back, window, cx| this.back(window, cx)))
            .on_action(cx.listener(|this, _: &NewSession, window, cx| this.new_session(window, cx)))
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| match this.place {
                Place::Terminal(id) => this.close_session(id, window, cx),
                _ if this.beside.is_some() => this.close_side(window, cx),
                Place::New => this.quit(window, cx),
                Place::Page | Place::Plans | Place::Talk(_) | Place::Agent(_) => this.new_session(window, cx),
            }))
            .on_action(cx.listener(|this, _: &Split, window, cx| this.split(window, cx)))
            .on_action(cx.listener(|this, _: &search::Search, window, cx| this.search(window, cx)))
            .on_action(cx.listener(|this, _: &Drawer, window, cx| this.toggle_drawer(window, cx)))
            .on_action(cx.listener(|this, _: &Browser, window, cx| this.toggle_web(window, cx)))
            .on_action(cx.listener(|this, _: &Changes, _, cx| {
                if this.open_talk().is_some() {
                    this.toggle_changes(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Sidebar, _, cx| this.toggle_side(cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(window, cx)))
            .on_action(cx.listener(|this, to: &GoToTalk, window, cx| {
                if this.chats.talk(&to.0).is_some() {
                    this.go_to_talk(&to.0, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Settings, window, cx| this.go(Tab::Settings, window, cx)))
            .on_action(cx.listener(|this, _: &Overview, window, cx| this.go(Tab::Overview, window, cx)))
            .on_action(cx.listener(|this, _: &Usage, window, cx| this.go(Tab::Usage, window, cx)))
            .relative()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .font_family(theme::face())
            .font_features(theme::plain_letters())
            .text_size(theme::letters(14.0))
            .line_height(theme::letters(20.0))
            .child(motion::follow(
                div()
                    .relative()
                    .flex()
                    .size_full()
                    .child(self.side(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().flex().flex_1().min_h_0().children(sides))
                            .children(trouble),
                    )
                    .child(corner),
                "everything",
                back,
                None,
                // What is in front stands out by this, instead of by something dark between them.
                |all, t| all.opacity(t),
            ))
            .child(parts::hears_files())
            .children(front)
            .children(self.new_notices(cx))
            .children(self.notice())
    }
}

/// Whether there is a browser on this computer that the window can use.
#[cfg(feature = "gui-preview")]
pub fn has_browser() -> bool {
    web::chrome::find().is_some()
}

fn menus() -> Vec<Menu> {
    let pages = [MenuItem::action("Overview", Overview), MenuItem::action("Usage", Usage)];
    vec![
        Menu::new("Kinwire").items([
            MenuItem::action("Settings…", Settings),
            MenuItem::separator(),
            MenuItem::action("Hide Kinwire", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Kinwire", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("New Session", NewSession), MenuItem::action("Close", CloseSession)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items(pages.into_iter().chain([
            MenuItem::separator(),
            MenuItem::action("Search…", search::Search),
            MenuItem::action("Show or Hide Changes", Changes),
            MenuItem::action("Show or Hide Terminal", Drawer),
            MenuItem::action("Show or Hide Browser", Browser),
            MenuItem::action("Show or Hide Sidebar", Sidebar),
            MenuItem::action("Open or Close Second Side", Split),
        ])),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
    ]
}

fn init(look: Look, cx: &mut App) {
    gpui_kit::init(cx);
    theme::init(cx);
    parts::time_tooltips(cx);
    look.show(cx);
    let bound = Some(CONTEXT);
    // Elsewhere, programs in a terminal use ctrl with a letter themselves, and ctrl-w deletes a word in any text. With shift, the
    // window has them everywhere. First, so that tooltips name the shorter ones.
    if !cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-n", NewSession, bound),
            KeyBinding::new("ctrl-shift-k", search::Search, bound),
            KeyBinding::new("ctrl-shift-j", Drawer, bound),
            KeyBinding::new("ctrl-shift-d", Changes, bound),
            KeyBinding::new("ctrl-shift-b", Browser, bound),
            KeyBinding::new("ctrl-shift-q", Quit, bound),
            KeyBinding::new("ctrl-shift-w", CloseSession, bound),
        ]);
    }
    cx.bind_keys([
        KeyBinding::new("escape", Back, bound),
        KeyBinding::new(held!("n"), NewSession, bound),
        KeyBinding::new(held!("k"), search::Search, bound),
        KeyBinding::new(held!("j"), Drawer, bound),
        KeyBinding::new(held!("d"), Changes, bound),
        KeyBinding::new(held!("b"), Browser, bound),
        KeyBinding::new(held!("\\"), Sidebar, bound),
        KeyBinding::new(held!("q"), Quit, bound),
        KeyBinding::new(held!(","), Settings, bound),
        KeyBinding::new(held!("shift-s"), Split, bound),
        KeyBinding::new(held!("1"), Overview, bound),
        KeyBinding::new(held!("2"), Usage, bound),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-w", CloseSession, bound),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    }
    let suggest = Some("KinwireSuggest > Input");
    cx.bind_keys([
        KeyBinding::new("up", SuggestUp, suggest),
        KeyBinding::new("down", SuggestDown, suggest),
        KeyBinding::new("enter", SuggestTake, suggest),
        KeyBinding::new("tab", SuggestTake, suggest),
        KeyBinding::new("escape", SuggestAway, suggest),
    ]);
    search::bind_keys(cx);
    terminal::bind_keys(cx);
    browser::bind_keys(cx);
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| {
        if let Some(window) = cx.active_window() {
            // That window may be the one that handles the menu right now.
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.minimize_window())));
        }
    });
}

fn window_options(cx: &App) -> WindowOptions {
    let mut titlebar = TitleBar::window_options().titlebar;
    if let Some(titlebar) = &mut titlebar {
        titlebar.title = Some("Kinwire".into());
        titlebar.traffic_light_position = Some(point(px(18.0), px(19.0)));
    }
    WindowOptions {
        titlebar,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1180.0), px(760.0)), cx))),
        window_min_size: Some(size(px(820.0), px(520.0))),
        app_id: Some("kinwire".into()),
        window_background: theme::ground(),
        ..TitleBar::window_options()
    }
}

/// Opens the window, and returns when the person quits. Has to run on the main thread, as the system wants it.
pub async fn open(home: Home) -> Result<()> {
    let (events, received) = unbounded_channel();
    let finishing: Arc<Mutex<JoinSet<()>>> = Arc::default();
    let link = Link { home: home.clone(), tokio: Handle::current(), events, finishing: finishing.clone() };
    let (look, program) = (Look::load(&home), std::env::current_exe()?);
    let (news, heard) = unbounded_channel();
    let engine = chat::Engine {
        home: Some(home.clone()),
        tokio: Handle::current(),
        news,
        finishing: finishing.clone(),
        remote: look.remote,
        stand_in: None,
    };
    let (tell, told) = unbounded_channel();
    let web = web::Web::new(home.path().join("browser"), false, tell);
    web.set_on(look.browser);
    let (say, used) = unbounded_channel();
    let desk = desk::Desk::new(say);
    desk.set_on(look.computer);
    tokio::spawn({
        let (web, desk, socket) = (web.clone(), desk.clone(), web::socket(home.path()));
        async move {
            if let Err(error) = web::serve(web, desk, socket).await {
                tracing::warn!("agents cannot reach the browser: {error:#}");
            }
        }
    });
    let chats = chat::Chats::new(engine, talk::store::Store::new(&home), web.clone(), desk);
    let window = move || show(link, chats, look, program, (received, heard, told, used));
    at_length(window).await;
    web.end().await;
    let _ = std::fs::remove_file(web::socket(home.path()));
    let mut left = std::mem::take(&mut *finishing.lock().unwrap_or_else(|e| e.into_inner()));
    let _ = tokio::time::timeout(Duration::from_secs(15), async { while left.join_next().await.is_some() {} }).await;
    Ok(())
}

/// Does something long on this thread. For tokio all of it is one step, and a step gets only 128 things from its channels.
/// After that they look empty for good, so without this the window soon hears nothing any more, no answer of an agent either.
async fn at_length<T>(work: impl FnOnce() -> T) -> T {
    tokio::task::unconstrained(async { work() }).await
}

/// What comes from the background program, from the agents, from the browser, and from those who use apps.
type Hears = (
    UnboundedReceiver<Event>,
    UnboundedReceiver<chat::Heard>,
    UnboundedReceiver<(String, web::Told)>,
    UnboundedReceiver<(String, desk::Told)>,
);

/// Shows the window until the person quits.
fn show(link: Link, chats: chat::Chats, look: Look, program: PathBuf, (received, heard, told, used): Hears) {
    gpui_kit::application().with_assets(Icons).run(move |cx| {
        cx.set_app_identity("kinwire", "Kinwire");
        init(look, cx);
        theme::show_icon();
        cx.set_menus(menus());
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        // Whoever presses the notice wants to see that session.
        cx.on_system_notification_response(|answer, cx| {
            let Some(window) = cx.windows().first().copied() else { return };
            let id = answer.tag.to_string();
            cx.activate(true);
            let _ = window.update(cx, |_, window, cx| window.dispatch_action(Box::new(GoToTalk(id)), cx));
        });
        gpui_kit::open_window(window_options(cx), cx, move |window, cx| {
            let shell = cx.new(|cx| {
                let mut shell = Shell::new(Some(link), chats, look, program, cx);
                shell.listen(received, window, cx);
                shell.hear(heard, window, cx);
                shell.hear_web(told, window, cx);
                shell.hear_desk(used, window, cx);
                window.focus(&shell.focus, cx);
                shell.begin_here(window, cx);
                shell.open_first(window, cx);
                shell
            });
            let (closing, turned) = (shell.downgrade(), shell.downgrade());
            window.on_window_should_close(cx, move |window, cx| {
                closing.update(cx, |shell, cx| shell.may_quit(window, cx)).unwrap_or(true)
            });
            window
                .observe_window_appearance(move |_, cx| {
                    let _ = turned.update(cx, |shell, cx| shell.look.show(cx));
                })
                .detach();
            shell
        })
        .detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::{Icons, at_length};
    use gpui_kit::AssetSource as _;
    use std::task::{Context, Poll, Waker};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_window_that_is_open_for_long_still_hears_everything() {
        let (say, mut hears) = tokio::sync::mpsc::unbounded_channel();
        (0..1000).for_each(|n| say.send(n).unwrap());
        let mut count = || {
            let mut cx = Context::from_waker(Waker::noop());
            (0..1000).take_while(|_| matches!(hears.poll_recv(&mut cx), Poll::Ready(Some(_)))).count()
        };
        assert_eq!(at_length(&mut count).await, 1000);
        // Were this not so any more, nobody would need it.
        (0..1000).for_each(|n| say.send(n).unwrap());
        assert!(count() < 1000);
    }

    /// Every agent has its logo, except for the one that has none.
    #[test]
    fn logos_are_there_and_can_be_drawn() {
        for provider in crate::providers::ALL.iter().filter(|p| !matches!(p.id, "llamacpp" | "exo")) {
            let logo = super::brand(&format!("brands/{}", provider.id)).unwrap_or_else(|| panic!("{} has no logo", provider.id));
            assert!(usvg::Tree::from_data(logo, &usvg::Options::default()).is_ok(), "{}", provider.id);
        }
        assert!(super::brand("brands/nobody").is_none());
    }

    /// An icon that the program does not bring along would be an empty place, and nothing would say so.
    #[test]
    fn every_icon_is_there() {
        let mut found = 0;
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/gui")).unwrap() {
            let path = file.unwrap().path();
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            for part in text.split("IconName::").skip(1) {
                let name: String = part.chars().take_while(char::is_ascii_alphanumeric).collect();
                let small = |(n, c): (usize, char)| {
                    let split = n > 0 && !c.is_ascii_lowercase();
                    [split.then_some('-'), Some(c.to_ascii_lowercase())].into_iter().flatten()
                };
                let file = format!("icons/{}.svg", name.chars().enumerate().flat_map(small).collect::<String>());
                if name.starts_with(char::is_uppercase) {
                    assert!(Icons.load(&file).unwrap().is_some(), "{name} of {} is missing", path.display());
                    found += 1;
                }
            }
        }
        assert!(found > 100);
    }
}
