//! What happens with conversations: starting them, sending, answering, and going on with one from yesterday.

use super::notices;
use super::parts::Mark;
use super::start::{arguments, converses};
use super::suggest::{Suggest, suggest};
use super::talk::process;
use super::talk::store::{self, Last, Store};
use super::talk::{
    Change, Command, Item, Mode, Model, News, Options, Order, Reply, State, Step, Talk, Talks, Thread, Wants, Words,
};
use super::talk::{antigravity, claude::Claude, codex::Codex, git, grok};
use super::talk::{claude, title_of};
use super::terminal::pty::{Launch, NOT_PASSED_ON};
use super::terminal::{Terminal, Told};
use super::{Front, Place, Shell, motion, reach};
use crate::home::Home;
use crate::ipc::{self, Request};
use crate::node::Opening;
use crate::providers::{self, Kind, Login};
use crate::{guard, launch, wire};
use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, Context, Entity, Focusable as _, FollowMode, ImageFormat, ListAlignment,
    ListState, PathPromptOptions, Subscription, Window,
    component::input::{InputEvent, InputState, TextareaState},
    px,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::task::JoinSet;

/// From which conversation, from which of its programs, and what.
pub type Heard = (String, u64, News);

/// Starts the programs behind conversations.
#[derive(Clone)]
pub struct Engine {
    pub home: Option<Home>,
    pub tokio: Handle,
    pub news: UnboundedSender<Heard>,
    /// They are told to end when the person quits, and get a moment for it.
    pub finishing: Arc<Mutex<JoinSet<()>>>,
    /// Whether new sessions can be followed from the Claude app.
    pub remote: bool,
    /// Instead of any agent, for trying the window.
    pub stand_in: Option<PathBuf>,
}

impl Engine {
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.finishing.lock().unwrap_or_else(|e| e.into_inner()).spawn_on(work, &self.tokio);
    }

    fn command(&self, login: &Login) -> anyhow::Result<(std::process::Command, Option<String>)> {
        match (&self.stand_in, &self.home) {
            (Some(program), _) => Ok((std::process::Command::new(program), None)),
            (None, Some(home)) => launch::quietly(home, login),
            (None, None) => anyhow::bail!("there is no Kinwire here"),
        }
    }
}

/// The next conversation, before anything was said in it.
#[derive(Default)]
pub struct Draft {
    pub folder: Option<PathBuf>,
    /// Another agent than the project's own.
    pub login: Option<Login>,
    pub options: Options,
    pub worktree: bool,
    pub words: Words,
    pub team: super::talk::Team,
    /// Its worktree is being made.
    pub making: bool,
}

/// Where the person writes.
pub struct Composer {
    pub of: String,
    pub area: Entity<TextareaState>,
    _changes: Subscription,
}

/// Added to the place of a step to name the line it is folded into, as both can be unfolded.
pub const LOOKED: usize = 1 << 32;

/// A line of the conversation as it is drawn, by the places of its items.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Thought(usize),
    You(usize),
    Said(usize),
    Step(usize),
    /// Several steps in a row that only looked at things.
    Looked {
        from: usize,
        to: usize,
        open: bool,
    },
    Note(usize),
    /// Everything on the way to the answer, folded or not, and the end that says how long it took.
    Fold {
        end: usize,
        open: bool,
    },
    Changes {
        from: usize,
        to: usize,
    },
    /// Below an answer: what one can do with it.
    Foot {
        said: usize,
        end: usize,
    },
    Works,
}

impl Row {
    /// The same line keeps its name, also when it is unfolded or others come before it.
    pub fn name(&self) -> (&'static str, usize) {
        match self {
            Row::You(n) => ("you", *n),
            Row::Said(n) => ("said", *n),
            Row::Thought(n) => ("thought", *n),
            Row::Step(n) => ("step", *n),
            Row::Looked { from, .. } => ("looked", *from),
            Row::Note(n) => ("note", *n),
            Row::Fold { end, .. } => ("fold", *end),
            Row::Changes { from, .. } => ("changes", *from),
            Row::Foot { said, .. } => ("foot", *said),
            Row::Works => ("works", 0),
        }
    }
}

/// Whether a step only looked at something, and is done with it.
fn only_looked(item: &Item) -> bool {
    matches!(item, Item::Step(s) if s.state == State::Done && (s.verb == "Read" || s.verb.starts_with("Searched")))
}

/// What several of those were, in words.
pub fn looked_at(items: &[Item]) -> String {
    let steps = |is: fn(&Step) -> bool| items.iter().filter(|i| matches!(i, Item::Step(s) if is(s))).count();
    let (read, searched) = (steps(|s| s.verb == "Read"), steps(|s| s.verb != "Read"));
    let read = (read > 0).then(|| if read == 1 { "read 1 file".to_string() } else { format!("read {read} files") });
    let searched =
        (searched > 0).then(|| if searched == 1 { "searched once".into() } else { format!("searched {searched} times") });
    let words = read.into_iter().chain(searched).collect::<Vec<_>>().join(", ");
    super::pages::sentence(&words)
}

/// How many commands and thoughts of an ended turn stay in sight.
const IN_SIGHT: usize = 6;

/// The conversation as it is drawn. What an ended turn did on its way is folded, so that its answer is what one sees. With
/// `details`, its last commands and thoughts stay.
pub fn rows(items: &[Item], runs: bool, open: &HashSet<usize>, details: bool) -> Vec<Row> {
    let row = |n: usize| match &items[n] {
        Item::You { .. } => Row::You(n),
        Item::Said { .. } => Row::Said(n),
        Item::Step(_) => Row::Step(n),
        Item::Thought { .. } => Row::Thought(n),
        Item::Note { .. } => Row::Note(n),
        Item::End { .. } => Row::Works,
    };
    // Three or more in a row that only looked are one line, or they would push everything else away.
    let on_the_way = |range: std::ops::Range<usize>, out: &mut Vec<Row>| {
        let mut n = range.start;
        while n < range.end {
            let to = (n..range.end).find(|m| !only_looked(&items[*m])).unwrap_or(range.end);
            if to - n < 3 {
                out.extend((n..to.max(n + 1)).map(row));
                n = to.max(n + 1);
                continue;
            }
            // Known by its first step, which has no output of its own to show while it is a part of this.
            let is_open = open.contains(&(n + LOOKED));
            out.push(Row::Looked { from: n, to, open: is_open });
            if is_open {
                out.extend((n..to).map(row));
            }
            n = to;
        }
    };
    let mut out = Vec::new();
    let mut from = 0;
    while from < items.len() {
        let end = (from..items.len()).find(|n| matches!(items[*n], Item::End { .. }));
        let to = end.unwrap_or(items.len());
        // What was asked stays in sight.
        let asked = (from..to).take_while(|n| matches!(items[*n], Item::You { .. })).count();
        out.extend((from..from + asked).map(row));
        let last = (from..to).rev().find(|n| matches!(items[*n], Item::Step(_)));
        let after = match (end, last) {
            (Some(end), Some(last)) => {
                let is_open = open.contains(&end);
                out.push(Row::Fold { end, open: is_open });
                if is_open {
                    on_the_way(from + asked..last + 1, &mut out);
                } else if details {
                    let told = |n: &usize| match &items[*n] {
                        Item::Step(s) => s.verb == "Ran",
                        item => matches!(item, Item::Thought { .. }),
                    };
                    let all: Vec<usize> = (from + asked..last + 1).filter(told).collect();
                    out.extend(all[all.len().saturating_sub(IN_SIGHT)..].iter().map(|n| row(*n)));
                }
                last + 1
            }
            _ => from + asked,
        };
        on_the_way(after..to, &mut out);
        if end.is_some() && items[from..to].iter().any(|i| matches!(i, Item::Step(s) if !s.changes.is_empty())) {
            out.push(Row::Changes { from, to });
        }
        if let Some(end) = end
            && let Some(said) = (after..to).rev().find(|n| matches!(items[*n], Item::Said { .. }))
        {
            out.push(Row::Foot { said, end });
        }
        from = to + 1;
    }
    if runs {
        out.push(Row::Works);
    }
    out
}

/// What is drawn of the open conversation.
pub struct Shown {
    pub of: String,
    pub rows: Vec<Row>,
    pub list: ListState,
    /// The ends of turns whose way is unfolded, and the steps whose output is shown.
    pub open: HashSet<usize>,
    /// The lines that were not there before, and since when they are.
    pub came: HashMap<(&'static str, usize), Instant>,
    /// What was picked so far, for each question.
    pub picks: Vec<Vec<usize>>,
}

impl Default for Shown {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(600.0));
        list.set_follow_mode(FollowMode::Tail);
        Self { of: String::new(), rows: Vec::new(), list, open: HashSet::new(), came: HashMap::new(), picks: Vec::new() }
    }
}

pub struct Chats {
    pub engine: Engine,
    pub store: Store,
    pub talks: Vec<Talk>,
    pub draft: Draft,
    /// By login. Agents say it when they start.
    pub models: HashMap<String, Vec<Model>>,
    pub commands: HashMap<String, Vec<Command>>,
    /// The files of a project, for whoever writes about one.
    pub files: HashMap<PathBuf, Arc<Vec<String>>>,
    pub suggest: Option<Suggest>,
    pub offered: gpui_kit::ScrollHandle,
    /// The menu for the model, and where the press was that closed it.
    pub picker: Option<super::picker::Picker>,
    pub picked: Option<gpui_kit::Point<gpui_kit::Pixels>>,
    /// What the agent has in mind is shown, on this side of the window.
    pub mind: Option<bool>,
    /// Messages to other agents that were begun, by whom they are for.
    pub notes: HashMap<String, Words>,
    /// What is not committed, by where it was looked at.
    pub uncommitted: HashMap<PathBuf, Result<Vec<Change>, String>>,
    /// Which of the two the panel shows.
    pub all_changes: bool,
    /// Or the pull request instead of both, where there is one.
    pub shows_pull: bool,
    pub pulls: HashMap<PathBuf, super::github::Known>,
    /// Who is signed in to GitHub, once that was asked.
    pub github: Option<super::github::Signed>,
    pub plans: super::automations::Plans,
    /// Teams that were kept under a name.
    pub presets: Vec<super::presets::Preset>,
    /// Kubernetes and Slurm, and how those and exo stood when somebody looked last.
    pub servers: Vec<crate::servers::Server>,
    pub clusters: super::clusters::Found,
    /// The browser, those pages of it that are drawn here, and for which sessions it is open.
    pub web: super::web::Web,
    /// The apps of this computer, and which session may use which.
    pub desk: super::desk::Desk,
    pub screens: HashMap<String, (Entity<super::browser::Screen>, Subscription)>,
    pub web_open: HashSet<String>,
    /// Sessions whose agent has used it, so that it only opens by itself the first time.
    pub seen_web: HashSet<String>,
    /// The servers and plugins of one login.
    pub tools: super::tools::Tools,
    /// Conversations whose terminal is open, and the terminals there are.
    pub drawers: HashSet<String>,
    pub shells: HashMap<String, (Entity<Terminal>, Subscription)>,
    asked_models: HashSet<String>,
    /// Every login there is on this computer, once they are known.
    pub logins: Option<Vec<Login>>,
    pub branches: HashMap<PathBuf, String>,
    pub composer: Option<Composer>,
    pub shown: Shown,
    /// Whether what a conversation changed is shown beside it.
    pub changes: bool,
    /// What the person folded in the sidebar, and which long lists they opened.
    pub folded: BTreeSet<String>,
    /// Sessions that other programs began, once they were looked for.
    pub past: Option<Vec<super::talk::past::Past>>,
    /// Whether the person chose the mode themselves, and did not only leave it as it was.
    pub chose_mode: bool,
    /// When a session was begun last to answer for this computer.
    pub answered: Option<std::time::Instant>,
    /// How the agents on this computer stand, once they were looked at.
    pub agents: Option<Vec<(Login, super::agents::Standing)>>,
    /// What was chosen for single rooms.
    pub rooms: HashMap<String, super::rooms::Kept>,
}

impl Chats {
    pub fn new(engine: Engine, store: Store, web: super::web::Web, desk: super::desk::Desk) -> Self {
        let last = store.last();
        let mut options = last.options;
        // Going on without ever being asked is something to choose each time.
        if options.mode == Mode::Full || !last.chose_mode {
            options.mode = Mode::default();
        }
        let draft = Draft { folder: last.folder, options, worktree: last.worktree, ..Draft::default() };
        let talks = store.all().into_iter().map(Talk::kept).collect();
        let (rooms, plans) = (store.rooms(), super::automations::Plans::new(store.automations()));
        let (presets, servers) = (store.presets(), store.servers());
        Self {
            presets,
            servers,
            clusters: Default::default(),
            engine,
            store,
            talks,
            draft,
            models: HashMap::new(),
            commands: HashMap::new(),
            files: HashMap::new(),
            suggest: None,
            offered: gpui_kit::ScrollHandle::new(),
            picker: None,
            picked: None,
            mind: None,
            notes: HashMap::new(),
            uncommitted: HashMap::new(),
            all_changes: false,
            shows_pull: false,
            pulls: HashMap::new(),
            github: None,
            plans,
            web,
            desk,
            screens: HashMap::new(),
            web_open: HashSet::new(),
            seen_web: HashSet::new(),
            tools: Default::default(),
            drawers: HashSet::new(),
            shells: HashMap::new(),
            asked_models: HashSet::new(),
            logins: None,
            branches: HashMap::new(),
            composer: None,
            shown: Shown::default(),
            changes: false,
            folded: last.folded,
            past: None,
            chose_mode: last.chose_mode,
            agents: None,
            answered: None,
            rooms,
        }
    }

    pub fn talk(&self, id: &str) -> Option<&Talk> {
        self.talks.iter().find(|t| t.thread.id == id)
    }

    pub fn talk_mut(&mut self, id: &str) -> Option<&mut Talk> {
        self.talks.iter_mut().find(|t| t.thread.id == id)
    }

    /// How a conversation stands, in a sign and a word. Without one, its age says enough.
    pub fn state(talk: &Talk) -> Option<(Mark, &'static str)> {
        let failed = || talk.thread.items.iter().rev().take(2).any(|i| matches!(i, Item::Note { bad: true, .. }));
        match (talk.asks.is_empty(), talk.runs(), talk.thread.news) {
            (false, ..) => Some((Mark::Waits, "Needs you")),
            (_, true, _) => Some((Mark::Works, "Working")),
            (_, _, true) if failed() => Some((Mark::Bad, "Failed")),
            (_, _, true) => Some((Mark::Good, "Done")),
            _ => None,
        }
    }
}

impl Shell {
    /// The conversation the person looks at.
    pub(super) fn open_talk(&self) -> Option<&Talk> {
        match &self.place {
            Place::Talk(id) => self.chats.talk(id),
            _ => None,
        }
    }

    /// Remembers what was chosen, for the next session and the next time the window opens.
    pub(super) fn keep_last(&mut self) {
        let draft = &self.chats.draft;
        let (folder, options, worktree) = (draft.folder.clone(), draft.options.clone(), draft.worktree);
        let chose_mode = self.chats.chose_mode;
        let last = Last { folder, options, worktree, folded: self.chats.folded.clone(), chose_mode };
        if let Err(error) = self.chats.store.set_last(&last) {
            self.say(false, format!("What you chose was not kept: {error:#}"));
        }
    }

    pub(super) fn save(&mut self, id: &str) {
        let Some(talk) = self.chats.talk(id) else { return };
        if let Err(error) = self.chats.store.save(&talk.thread) {
            self.say(false, format!("This conversation was not kept: {error:#}"));
        }
    }

    pub(super) fn say(&mut self, good: bool, text: String) {
        self.brain.toast = Some((good, text, Instant::now()));
    }

    pub(super) fn hear(&mut self, mut news: UnboundedReceiver<Heard>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some((id, run, news)) = news.recv().await {
                if reach(&this, cx, |this, _, cx| this.heard(&id, run, news, cx)).await.is_none() {
                    break;
                }
            }
        })
        .detach();
        self.look_at_branches(cx);
    }

    fn heard(&mut self, id: &str, run: u64, news: News, cx: &mut Context<Self>) {
        if let News::Models(models) = news {
            // Those that only were asked for models have the login in place of a conversation.
            let login = self.chats.talk(id).map_or_else(|| id.to_string(), |t| t.thread.login.clone());
            self.chats.models.insert(login, models);
            return cx.notify();
        }
        if let News::Limit(line) = &news {
            self.told_limit(id, run, line, cx);
        }
        if let News::Switch(open) = news {
            return self.took_switch(id, run, open, cx);
        }
        if let News::Commands(commands) = news {
            // A real session has those of the person as well, so what it says counts more.
            let talk = self.chats.talk(id).map(|t| t.thread.login.clone());
            match talk {
                Some(login) => drop(self.chats.commands.insert(login, commands)),
                None => drop(self.chats.commands.entry(id.into()).or_insert(commands)),
            }
            return self.offer_again(cx);
        }
        let looks = self.shows(&Place::Talk(id.into()));
        let Some(talk) = self.chats.talk_mut(id).filter(|t| t.run == run) else { return };
        if let News::Ask(ask) = &news
            && talk.thread.contact
            && super::answers::only_writes(&ask.raw)
            && let Some(orders) = &talk.orders
        {
            // That is what it was chosen for.
            return drop(orders.send(Order::Answer(ask.clone(), Reply::Yes)));
        }
        let asked = talk.asks.len();
        let keep = matches!(news, News::Session(_) | News::Login(_) | News::Closed { .. });
        let ended = talk.heard(news);
        let (begun, asks) = (keep && talk.runs(), talk.asks.len() > asked);
        if ended || begun || asks {
            self.report_job(id, ended, asks);
        }
        self.notify_away(id, ended, asked, cx);
        let Some(talk) = self.chats.talk_mut(id) else { return };
        if looks {
            talk.thread.news = false;
        }
        if ended || keep {
            self.save(id);
        }
        if ended {
            self.plan_ended(id);
            self.look_at_branches(cx);
            let next = self.chats.talk_mut(id).filter(|t| !t.queue.is_empty()).map(|t| t.queue.remove(0));
            if let Some(words) = next {
                self.deliver(id, &words, cx);
            }
            if looks {
                self.on_each_side(|this| this.look_at_changes(cx));
            }
        }
        if looks {
            self.on_each_side(Self::draw_again);
        }
        cx.notify();
    }

    /// Tells the person through the system, if they are in another program, that a session needs them or is done.
    pub(super) fn notify_away(&mut self, id: &str, ended: bool, asked: usize, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk(id) else { return };
        let asks = talk.asks.len() > asked;
        if !(asks || ended && talk.queue.is_empty()) {
            return;
        }
        let body = match talk.asks.last().filter(|_| asks) {
            Some(ask) => format!("{} {}", ask.title, ask.detail.lines().next().unwrap_or_default()),
            None => Chats::state(talk).map_or("Done", |(_, word)| word).to_string(),
        };
        let bad = !asks && matches!(Chats::state(talk), Some((Mark::Bad, _)));
        let (title, kind) = (talk.thread.title.clone(), if asks { notices::Kind::Needs } else { notices::Kind::Done });
        self.tell_person_of(kind, &title, body.trim(), Some(Place::Talk(id.into())), bad, cx);
    }

    pub(super) fn dictate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_back(window, cx);
        // Where it writes has to be there before the system asks for it.
        cx.defer_in(window, |this, _, cx| {
            if !super::dictate::begin() {
                this.say(
                    false,
                    "The system did not begin to listen. Turn on Dictation in the system settings, under Keyboard".into(),
                );
                cx.notify();
            }
        });
    }

    /// Reads which files the project has, for an @ in a message.
    fn look_at_files(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.writing_in() else { return };
        let folder = place.clone();
        let found = cx.background_spawn(async move { git::files(&folder) });
        cx.spawn(async move |this, cx| {
            let files = Arc::new(found.await);
            reach(&this, cx, |this, _, cx| {
                this.chats.files.insert(place, files);
                this.offer_again(cx);
            })
            .await;
        })
        .detach();
    }

    /// The folder that what is written now is about.
    fn writing_in(&self) -> Option<PathBuf> {
        match &self.place {
            Place::New => self.chats.draft.folder.clone(),
            _ => self.open_talk().map(|t| t.thread.place().to_path_buf()),
        }
    }

    /// What is written and not sent, where the person is.
    pub(super) fn words(&mut self) -> Option<&mut Words> {
        match self.place.clone() {
            Place::New => Some(&mut self.chats.draft.words),
            Place::Talk(id) => self.chats.talk_mut(&id).map(|t| &mut t.thread.draft),
            Place::Agent(to) => Some(self.chats.notes.entry(to).or_default()),
            _ => None,
        }
    }

    fn offer(&mut self, text: &str, cursor: usize) {
        if matches!(self.place, Place::Agent(_)) {
            return;
        }
        let login = match self.open_talk() {
            Some(talk) => talk.thread.login.clone(),
            None => self.draft_login().key(),
        };
        let commands = self.chats.commands.get(&login).map(Vec::as_slice).unwrap_or_default();
        let files = self.writing_in().and_then(|p| self.chats.files.get(&p)).cloned().unwrap_or_default();
        let own = self.own_commands();
        self.chats.suggest = suggest(text, cursor, &own, |name, wanted| self.after_command(name, wanted), commands, &files);
        self.chats.offered.scroll_to_item(0);
    }

    /// What there is to offer can come after the word was typed.
    fn offer_again(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.chats.composer.as_ref().filter(|_| self.chats.suggest.is_none()) else { return };
        let area = composer.area.read(cx);
        let (text, cursor) = (area.value().to_string(), area.cursor());
        self.offer(&text, cursor);
        cx.notify();
    }

    pub(super) fn move_offer(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.chats.suggest {
            s.at = (s.at as isize + by).rem_euclid(s.offers.len() as isize) as usize;
            self.chats.offered.scroll_to_item(s.at);
            cx.notify();
        }
    }

    /// Puts what is offered in the place of the word.
    pub(super) fn take_offer(&mut self, which: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(s), Some(composer)) = (self.chats.suggest.take(), &self.chats.composer) else { return };
        let Some(offer) = s.offers.get(which.unwrap_or(s.at)) else { return };
        if offer.runs {
            self.run_command(offer.text.trim_end(), window, cx);
            // Only to where one writes, if that is still what is open.
            return if self.front.is_none() {
                self.focus_back(window, cx)
            };
        }
        let area = composer.area.clone();
        let text = area.update(cx, |area, cx| {
            area.set_selected_range(s.word.clone(), cx);
            area.replace(offer.text.clone(), window, cx);
            area.value().to_string()
        });
        if let Some(words) = self.words() {
            words.text = text;
        }
        // One of them can have more to choose from.
        self.offer_again(cx);
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Takes pictures along with the message, and names every other file in it.
    pub(super) fn attach(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        /// More than a model takes.
        const MOST: u64 = 5 * 1024 * 1024;
        let place = self.writing_in();
        let mut named = String::new();
        for path in paths {
            let size = path.metadata().map_or(0, |m| m.len());
            if claude::picture(&path).is_none() {
                // Either way to the project can go through a link.
                let real = path.canonicalize().unwrap_or_else(|_| path.clone());
                let near = place.as_ref().and_then(|p| {
                    let inside = real.strip_prefix(p.canonicalize().ok()?).ok()?;
                    (!inside.as_os_str().is_empty()).then(|| inside.to_path_buf())
                });
                let near = near.unwrap_or(path).display().to_string();
                // Otherwise it would end at the first space.
                let near = if near.contains(char::is_whitespace) { format!("\"{near}\"") } else { near };
                named.push_str(&format!("@{near} "));
            } else if size > MOST {
                self.say(false, format!("{} is larger than 5 MB", super::start::name_of(&path)));
            } else if let Some(words) = self.words().filter(|w| !w.images.contains(&path)) {
                words.images.push(path);
            }
        }
        self.put_in_message(&named, window, cx);
    }

    /// Writes this into the message, where the cursor is.
    pub(super) fn put_in_message(&mut self, more: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = self.chats.composer.as_ref().filter(|_| !more.is_empty()) {
            let text = composer.area.clone().update(cx, |area, cx| {
                area.insert(more.to_string(), window, cx);
                area.value().to_string()
            });
            if let Some(words) = self.words() {
                words.text = text;
            }
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Files from another program were let go over the page.
    pub(super) fn dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        match &paths[..] {
            [folder] if self.place == Place::New && folder.is_dir() => {
                self.set_project(Some(folder.clone()), cx);
                self.focus_back(window, cx);
            }
            _ => self.attach(paths, window, cx),
        }
    }

    /// Whether what is pasted was a picture or files. Text goes its usual way.
    pub(super) fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut paths = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let ending = match image.format {
                        ImageFormat::Png => "png",
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        _ => continue,
                    };
                    match self.chats.store.keep_picture(&image.bytes, ending) {
                        Ok(path) => paths.push(path),
                        Err(error) => self.say(false, format!("The picture was not kept: {error:#}")),
                    }
                }
                ClipboardEntry::ExternalPaths(list) => paths.extend(list.paths().iter().cloned()),
                ClipboardEntry::String(_) => {}
            }
        }
        let some = !paths.is_empty();
        if some {
            self.attach(paths, window, cx);
        }
        some
    }

    pub(super) fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Add to message".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            reach(&this, cx, |this, window, cx| this.attach(paths, window, cx)).await;
        })
        .detach();
    }

    /// A terminal of the person's own shell for a conversation. It stays while it is out of sight.
    pub(super) fn open_shell(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chats.shells.contains_key(id) {
            let Some(folder) = self.chats.talk(id).map(|t| t.thread.place().to_path_buf()) else { return };
            let own = std::env::var_os("SHELL").filter(|_| self.chats.engine.stand_in.is_none());
            let args = if own.is_some() { vec!["-l".into()] } else { Vec::new() };
            let launch = Launch { program: own.map_or("/bin/sh".into(), PathBuf::from), args, folder, path: self.path.clone() };
            let view = cx.new(|cx| Terminal::new(launch, window, cx));
            let key = id.to_string();
            let told = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                if let Told::Ended { problem, .. } = event {
                    if let Some(problem) = problem {
                        this.say(false, problem.clone());
                    }
                    this.chats.shells.remove(&key);
                    this.chats.drawers.remove(&key);
                    this.focus_back(window, cx);
                    cx.notify();
                }
            });
            self.chats.shells.insert(id.into(), (view, told));
        }
        if let Some((view, _)) = self.chats.shells.get(id) {
            window.focus(&view.focus_handle(cx), cx);
        }
    }

    /// Works out the rows anew, and tells the list only about those that are others than before.
    pub(super) fn draw_again(&mut self) {
        let Some(talk) = self.open_talk() else { return };
        let id = talk.thread.id.clone();
        let first = self.chats.shown.of != id;
        if first {
            self.chats.shown = Shown { of: id.clone(), ..Shown::default() };
        }
        let Some(talk) = self.chats.talk(&id) else { return };
        let new = rows(&talk.thread.items, talk.runs(), &self.chats.shown.open, self.look.details);
        let shown = &mut self.chats.shown;
        let same = new.iter().zip(&shown.rows).take_while(|(a, b)| a == b).count();
        if (same, new.len()) != (shown.rows.len(), shown.rows.len()) {
            shown.list.splice(same..shown.rows.len(), new.len() - same);
        }
        shown.came.retain(|_, since| motion::is_new(*since));
        // What was said before the conversation was opened is simply there.
        if !first {
            let before: HashSet<_> = shown.rows[same..].iter().map(Row::name).collect();
            let new = new[same..].iter().map(Row::name).filter(|name| !before.contains(name));
            shown.came.extend(new.map(|name| (name, Instant::now())));
        }
        // The last ones can have grown.
        shown.list.remeasure_items(same.saturating_sub(4)..new.len());
        shown.rows = new;
    }

    fn look_at_branches(&mut self, cx: &mut Context<Self>) {
        let mut places: Vec<PathBuf> = self.chats.talks.iter().map(|t| t.thread.place().to_path_buf()).collect();
        places.extend(self.chats.draft.folder.clone());
        places.sort();
        places.dedup();
        let found = cx.background_spawn(async move {
            places.into_iter().filter_map(|p| store::branch(&p).map(|b| (p, b))).collect::<HashMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let branches = found.await;
            reach(&this, cx, |this, _, cx| {
                this.chats.branches = branches;
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    pub(super) fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = match &self.place {
            Place::Talk(id) => self.chats.talk(id).map(|t| t.thread.folder.clone()),
            Place::Terminal(id) => self.sessions.iter().find(|s| s.id == *id).map(|s| s.launch.folder.clone()),
            _ => None,
        };
        let only = self.brain.only();
        let rooms = self.rooms();
        let first = rooms.iter().find(|(name, _)| only.contains(name)).or(rooms.first()).map(|(_, path)| path.clone());
        let known = self.chats.draft.folder.take().filter(|f| f.is_dir());
        self.chats.draft.folder = here.filter(|f| f.is_dir()).or(known).or(first);
        self.front = None;
        self.brain.layers.clear();
        self.turn_to(&Place::New);
        self.place = Place::New;
        self.take_team();
        self.write_here(window, cx);
        self.look_at_branches(cx);
        self.ask_models(cx);
        self.look_for_logins(cx);
        cx.notify();
    }

    /// Those a session can be begun with.
    pub(super) fn look_for_logins(&mut self, cx: &mut Context<Self>) {
        // Asks the programs that run models here, which can take a moment.
        let found = cx.background_spawn(async {
            let installed = providers::ALL.iter().filter(|p| p.path().is_some());
            installed.flat_map(|p| p.logins()).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let logins = found.await;
            reach(&this, cx, |this, _, cx| {
                this.chats.logins = Some(logins);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// A new conversation that begins with these words, below whatever was begun there already.
    pub(super) fn write_about(&mut self, folder: Option<PathBuf>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let draft = std::mem::take(&mut self.chats.draft.words);
        self.chats.draft.words = Words::joined([draft, text.into()]);
        self.chats.composer = None;
        self.new_session(window, cx);
        if folder.is_some() {
            self.set_project(folder, cx);
        }
    }

    /// The agent of the next conversation.
    pub(super) fn draft_login(&self) -> Login {
        let draft = &self.chats.draft;
        draft.login.clone().unwrap_or_else(|| self.login_of(draft.folder.as_deref()))
    }

    /// Starts the agent for a moment to hear which models it has. That costs nothing, and no session comes of it.
    pub(super) fn ask_models(&mut self, cx: &mut Context<Self>) {
        let login = self.draft_login();
        let key = login.key();
        let known = self.chats.models.contains_key(&key) || !super::start::tells_models(&login);
        if known || !self.chats.asked_models.insert(key.clone()) {
            return;
        }
        let engine = self.chats.engine.clone();
        let path = self.path.clone();
        engine.clone().spawn(async move {
            let prepared = tokio::task::spawn_blocking(move || {
                let (mut command, _) = engine.command(&login)?;
                let talks: Box<dyn Talks> = match login.provider.is_claude() {
                    true => {
                        command.args(claude::only_asks());
                        Box::new(Claude::new(PathBuf::new()))
                    }
                    false => {
                        command.arg("app-server");
                        Box::new(Codex::only_asks())
                    }
                };
                place(&mut command, &std::env::temp_dir(), path.as_deref());
                anyhow::Ok((command, talks, engine))
            });
            let Ok(Ok((command, talks, engine))) = prepared.await else { return };
            let (orders, received) = process::orders();
            // Dropped with the answer, which ends the program.
            let orders = Mutex::new(Some(orders));
            let tell = move |news: News| {
                let last = matches!(news, News::Models(_));
                if last || matches!(news, News::Commands(_)) {
                    let _ = engine.news.send((key.clone(), 0, news));
                }
                if last {
                    orders.lock().unwrap_or_else(|e| e.into_inner()).take();
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(20), process::run(command, talks, received, tell)).await;
        });
        cx.notify();
    }

    pub(super) fn go_to_talk(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = Place::Talk(id.into());
        self.was_seen(&place);
        self.turn_to(&place);
        self.place = place;
        self.front = None;
        self.brain.layers.clear();
        if let Some(talk) = self.chats.talk_mut(id)
            && std::mem::take(&mut talk.thread.news)
        {
            self.save(id);
        }
        self.write_here(window, cx);
        self.draw_again();
        cx.notify();
    }

    /// The place to write for what is open, with what was begun there.
    pub(super) fn write_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.chats.picker, self.chats.mind) = (None, None);
        let (of, text) = match &self.place {
            Place::New => ("new".to_string(), self.chats.draft.words.text.clone()),
            Place::Talk(id) => (id.clone(), self.chats.talk(id).map(|t| t.thread.draft.text.clone()).unwrap_or_default()),
            Place::Agent(to) => (format!("to {to}"), self.chats.notes.get(to).map(|w| w.text.clone()).unwrap_or_default()),
            _ => return,
        };
        let hint = match &self.place {
            Place::Agent(to) => {
                let name = self.brain.data.as_ref().map_or(to.clone(), |d| crate::tui::view::name_of(d, to));
                format!("Write to {name}")
            }
            _ => "Ask for anything, or type / for commands".into(),
        };
        self.look_at_files(cx);
        self.chats.suggest = None;
        if self.chats.composer.as_ref().is_none_or(|c| c.of != of) {
            let area = cx.new(|cx| {
                let area = TextareaState::new(window, cx).auto_grow(2, 12).submit_on_enter(super::theme::look().enter);
                area.placeholder(hint).default_value(text)
            });
            let whose = of.clone();
            let changes = cx.subscribe_in(&area, window, move |this, area, event, window, cx| match event {
                InputEvent::Change => {
                    let (text, cursor) = (area.read(cx).value().to_string(), area.read(cx).cursor());
                    let here = this.chats.composer.as_ref().is_some_and(|c| c.of == whose);
                    this.on_side(if here { this.left } else { !this.left }, |this| {
                        this.offer(&text, cursor);
                        if let Some(words) = this.words() {
                            words.text = text;
                        }
                    });
                    cx.notify();
                }
                // With the keys one can come here from the other side.
                InputEvent::Focus if this.chats.composer.as_ref().is_some_and(|c| c.of != whose) => {
                    this.go_to_side(!this.left, window, cx);
                }
                // With Cmd, or Ctrl elsewhere, it always sends.
                InputEvent::PressEnter { secondary, shift } if *secondary || super::theme::look().enter && !shift => {
                    this.send(window, cx)
                }
                InputEvent::Blur => this.save(&whose),
                _ => {}
            });
            self.chats.composer = Some(Composer { of, area, _changes: changes });
        }
        self.focus_back(window, cx);
    }

    pub(super) fn empty_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = &self.chats.composer {
            composer.area.clone().update(cx, |area, cx| area.set_value("", window, cx));
        }
    }

    /// Sends what was written: to begin, to answer what it asks, for later while it works, or as the next message.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chats.suggest = None;
        let text = if matches!(self.place, Place::Agent(_)) { None } else { self.words().map(|w| w.text.trim().to_string()) };
        if text.is_some_and(|text| self.run_command(&text, window, cx)) {
            return;
        }
        match self.place.clone() {
            Place::New => self.begin(window, cx),
            Place::Agent(to) => {
                self.send_letter(&to, window, cx);
                self.empty_composer(window, cx);
            }
            Place::Talk(id) => {
                let Some(talk) = self.chats.talk_mut(&id) else { return };
                if talk.thread.draft.is_empty() {
                    return;
                }
                let words = std::mem::take(&mut talk.thread.draft);
                let words = Words { text: words.text.trim().into(), ..words };
                let text = words.text.clone();
                match talk.asks.first().map(|a| a.wants.clone()) {
                    Some(Wants::Answers(questions)) if questions.len() == 1 => self.reply(Reply::Answers(vec![text]), cx),
                    Some(_) => self.reply(Reply::No(text), cx),
                    None if talk.runs() => talk.queue.push(words),
                    None => self.deliver(&id, &words, cx),
                }
                self.empty_composer(window, cx);
                self.draw_again();
                self.chats.shown.list.scroll_to_end();
            }
            _ => {}
        }
        cx.notify();
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let login = self.draft_login();
        let draft = &mut self.chats.draft;
        let (Some(folder), words) = (draft.folder.clone(), draft.words.clone()) else {
            self.say(false, "Choose a project first, below the message".into());
            return cx.notify();
        };
        let words = Words { text: words.text.trim().into(), ..words };
        if draft.making {
            return;
        }
        if !converses(&login) {
            let with = draft.login.clone();
            let args = arguments(with.as_ref(), &[]);
            let launch = Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
            return self.open_session(launch, login.provider.icon, window, cx);
        }
        if words.is_empty() {
            return;
        }
        self.keep_last();
        if self.begin_there(&words, window, cx) {
            return cx.notify();
        }
        let draft = &mut self.chats.draft;
        let mut options = draft.options.clone();
        if login.provider.is_local() {
            (options.model, options.effort, options.window) = Default::default();
        }
        let (id, team) = (wire::new_id("t"), draft.team.clone());
        let thread = Thread {
            id,
            folder: folder.clone(),
            login: login.key(),
            options,
            team,
            fixed: draft.login.is_some(),
            ..Thread::default()
        };
        // The project's own account can be another one by now, for example when a limit was reached.
        let ask = draft.login.is_none();
        if !draft.worktree {
            return self.begun(thread, ask, &words, window, cx);
        }
        draft.making = true;
        let short: String = guard::slug(&title_of(&words.text)).chars().take(24).collect();
        let name = format!("{}-{}", short.trim_end_matches('-'), &thread.id[2..6]);
        let made = cx.background_spawn(async move { store::worktree(&folder, &name) });
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            reach(&this, cx, |this, window, cx| {
                this.chats.draft.making = false;
                match made {
                    Ok(tree) => this.begun(Thread { worktree: Some(tree), ..thread }, ask, &words, window, cx),
                    Err(error) => this.say(false, format!("The worktree could not be made: {error:#}")),
                }
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    fn begun(&mut self, thread: Thread, ask: bool, words: &Words, window: &mut Window, cx: &mut Context<Self>) {
        let id = thread.id.clone();
        self.chats.talks.push(Talk { thread, ..Talk::default() });
        self.chats.draft.words = Words::default();
        self.deliver_first(&id, words, ask, cx);
        // Someone can be somewhere else by now, when it had to wait for its worktree.
        if self.place == Place::New {
            self.empty_composer(window, cx);
            self.go_to_talk(&id, window, cx);
        }
        self.look_at_branches(cx);
    }

    fn deliver(&mut self, id: &str, words: &Words, cx: &mut Context<Self>) {
        self.deliver_first(id, words, false, cx);
    }

    pub(super) fn deliver_first(&mut self, id: &str, words: &Words, ask: bool, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        talk.say(words);
        self.send_words(id, words, ask, cx);
    }

    /// Words that are in the conversation already go to its agent.
    pub(super) fn send_words(&mut self, id: &str, words: &Words, ask: bool, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        // What was chosen since then takes a new start, which goes on with the same conversation.
        if talk.orders.is_none() || talk.runs_with != talk.thread.options {
            self.start(id, ask);
        }
        let mut words = words.clone();
        if let Some(news) = self.team_news(id, &words.text) {
            words.text = format!("{}\n\n{news}", words.text);
        }
        let talk = self.chats.talk(id);
        if let Some(orders) = talk.and_then(|t| t.orders.as_ref()) {
            let _ = orders.send(Order::Say(words));
        }
        self.save(id);
        cx.notify();
    }

    /// The model a session is using, including the usual one when that is known.
    fn using_model(&self, login: &str, chosen: &str, known: &str) -> String {
        if !chosen.is_empty() {
            return chosen.into();
        }
        if !known.is_empty() {
            return known.into();
        }
        self.chats
            .models
            .get(login)
            .into_iter()
            .flatten()
            .find(|m| m.id.is_empty())
            .map(|m| if m.real.is_empty() { m.name.clone() } else { m.real.clone() })
            .unwrap_or_default()
    }

    /// Keeps what Claude Code said of the plan, and asks whether this session should switch.
    fn told_limit(&mut self, id: &str, run: u64, line: &crate::usage::Line, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk(id).filter(|t| t.run == run) else { return };
        let model = self.using_model(&talk.thread.login, &talk.thread.options.model, &talk.using);
        let (login, folder, fixed) = (talk.thread.login.clone(), talk.thread.folder.clone(), talk.thread.fixed);
        let Some(home) = self.chats.engine.home.clone() else { return };
        let engine = self.chats.engine.clone();
        let (id, line) = (id.to_string(), line.clone());
        engine.clone().spawn(async move {
            let session = if line.session_id.is_empty() { id.clone() } else { line.session_id.clone() };
            let caller = crate::node::Caller { session, cwd: folder.clone(), ..crate::node::Caller::default() };
            let request = Request::StatusLine { caller, login, line: Box::new(line) };
            let _ = ipc::call::<()>(&home, &request).await;
            if fixed {
                return;
            }
            let request = Request::AccountFor { folder, model };
            if let Ok(open) = ipc::call::<Opening>(&home, &request).await {
                drop(engine.news.send((id, run, News::Switch(open))));
            }
        });
        cx.notify();
    }

    /// Moves a conversation that may switch, when a limit was reached.
    fn took_switch(&mut self, id: &str, run: u64, open: Opening, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id).filter(|t| t.run == run && !t.thread.fixed) else { return };
        let login_changed = open.login != talk.thread.login && providers::parse(&open.login).is_ok_and(|l| converses(&l));
        let model_changed = !open.model.is_empty() && open.model != talk.thread.options.model;
        if !login_changed && !model_changed {
            if open.blocked {
                talk.heard(News::Note { text: launch::stuck(&open), bad: false });
                cx.notify();
            }
            return;
        }
        if login_changed {
            if let Some(why) = &open.why {
                talk.heard(News::Note { text: launch::switched(&open, why), bad: false });
            }
            talk.heard(News::Login(open.login.clone()));
            if open.clear_model {
                talk.heard(News::Model(String::new()));
            }
        }
        if model_changed && !open.clear_model {
            let from = talk.thread.options.model.clone();
            talk.heard(News::Note { text: launch::switched_model(&from, &open.model), bad: false });
            talk.heard(News::Model(open.model));
        }
        self.save(id);
        self.start(id, false);
        cx.notify();
    }

    /// Starts the program behind a conversation. One that runs already ends first.
    fn start(&mut self, id: &str, ask: bool) {
        let (engine, path) = (self.chats.engine.clone(), self.path.clone());
        let Some(talk) = self.chats.talk(id) else { return };
        let model = self.using_model(&talk.thread.login, &talk.thread.options.model, &talk.using);
        let (browser, computer) = (self.chats.web.is_on(), self.chats.desk.is_on());
        let Some(talk) = self.chats.talk_mut(id) else { return };
        talk.run += 1;
        let (orders, received) = process::orders();
        talk.orders = Some(orders);
        talk.runs_with = talk.thread.options.clone();
        let (run, turn) = (talk.run, talk.one_at_a_time.clone());
        let thread = Thread { items: Vec::new(), ..talk.thread.clone() };
        engine.clone().spawn(async move {
            // Two programs must not write down the same conversation.
            let _turn = turn.lock_owned().await;
            let (news, id) = (engine.news.clone(), thread.id.clone());
            let tell = move |heard: News| drop(news.send((id.clone(), run, heard)));
            let mut key = thread.login.clone();
            let mut thread = thread;
            if ask && let Some(home) = &engine.home {
                let request = Request::AccountFor { folder: thread.folder.clone(), model };
                if let Ok(open) = ipc::call::<Opening>(home, &request).await
                    && providers::parse(&open.login).is_ok_and(|l| converses(&l))
                {
                    if open.login != thread.login {
                        let words = open.why.as_ref().map(|why| launch::switched(&open, why));
                        let words = words.or_else(|| open.blocked.then(|| launch::stuck(&open)));
                        words.into_iter().for_each(|text| tell(News::Note { text, bad: false }));
                        key = open.login;
                        tell(News::Login(key.clone()));
                        if open.clear_model {
                            thread.options.model.clear();
                            tell(News::Model(String::new()));
                        }
                    } else if open.blocked {
                        tell(News::Note { text: launch::stuck(&open), bad: false });
                    }
                    if !open.clear_model && !open.model.is_empty() && open.model != thread.options.model {
                        tell(News::Note { text: launch::switched_model(&thread.options.model, &open.model), bad: false });
                        thread.options.model = open.model.clone();
                        tell(News::Model(open.model));
                    }
                }
            }
            let first = thread.session.is_none();
            let prepared =
                tokio::task::spawn_blocking(move || prepare(&engine, &thread, &key, path.as_deref(), browser, computer));
            match prepared.await.unwrap_or_else(|_| Err(anyhow::anyhow!("The agent could not be started"))) {
                Ok((command, talks, note)) => {
                    note.filter(|_| first).into_iter().for_each(|text| tell(News::Note { text, bad: false }));
                    process::run(command, talks, received, tell).await;
                }
                Err(error) => tell(News::Closed { problem: Some(format!("{error:#}")) }),
            }
        });
    }

    /// Whoever stops it wants to think first, so what waited goes back to where it was written.
    pub(super) fn stop_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        let Some(talk) = self.chats.talk_mut(&id) else { return };
        talk.stop();
        self.chats.desk.stop(&id);
        let Some(talk) = self.chats.talk_mut(&id) else { return };
        let waiting = std::mem::take(&mut talk.queue);
        if !waiting.is_empty() {
            let draft = std::mem::take(&mut talk.thread.draft);
            talk.thread.draft = Words::joined(waiting.into_iter().chain([draft]));
            let text = talk.thread.draft.text.clone();
            if let Some(composer) = &self.chats.composer {
                composer.area.clone().update(cx, |area, cx| {
                    let end = text.len();
                    area.set_value(text, window, cx);
                    area.set_selected_range(end..end, cx);
                });
            }
        }
        cx.notify();
    }

    /// Answers what the open conversation waits for first.
    pub(super) fn reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        self.chats.shown.picks.clear();
        let desk = self.chats.desk.clone();
        if let Some(talk) = self.chats.talk_mut(&id) {
            match talk.asks.first().is_some_and(|ask| super::desk::asked_for(ask).is_some()) {
                // This one is from Kinwire, and its agent only hears what came of it.
                true => desk.answer(&id, &talk.asks.remove(0), &reply),
                false => talk.answer(reply),
            }
        }
        self.save(&id);
        self.draw_again();
        cx.notify();
    }

    /// Picks an answer. Where that is all there is to say, it is sent.
    pub(super) fn pick(&mut self, question: usize, option: usize, cx: &mut Context<Self>) {
        let Some(Wants::Answers(questions)) = self.open_talk().and_then(|t| t.asks.first()).map(|a| a.wants.clone()) else {
            return;
        };
        let picks = &mut self.chats.shown.picks;
        picks.resize(questions.len(), Vec::new());
        let several = questions.get(question).is_some_and(|q| q.several);
        let own = &mut picks[question];
        match own.iter().position(|o| *o == option) {
            Some(at) => drop(own.remove(at)),
            None if several => own.push(option),
            None => *own = vec![option],
        }
        if questions.len() == 1 && !several {
            self.answer_picked(cx);
        }
        cx.notify();
    }

    pub(super) fn answer_picked(&mut self, cx: &mut Context<Self>) {
        let Some(Wants::Answers(questions)) = self.open_talk().and_then(|t| t.asks.first()).map(|a| a.wants.clone()) else {
            return;
        };
        let picks = &self.chats.shown.picks;
        if picks.len() != questions.len() || picks.iter().any(Vec::is_empty) {
            return;
        }
        let words = questions.iter().zip(picks).map(|(q, picked)| {
            picked.iter().filter_map(|o| q.options.get(*o)).map(|(label, _)| label.as_str()).collect::<Vec<_>>().join(", ")
        });
        let words = words.collect();
        self.reply(Reply::Answers(words), cx);
    }

    /// Changes what counts for the open conversation, or for the next one.
    pub(super) fn choose_options(&mut self, change: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        match self.place.clone() {
            Place::New => {
                let before = self.chats.draft.options.mode;
                change(&mut self.chats.draft.options);
                self.chats.chose_mode |= self.chats.draft.options.mode != before;
            }
            Place::Talk(id) => {
                let Some(talk) = self.chats.talk_mut(&id) else { return };
                let before = talk.thread.options.mode;
                change(&mut talk.thread.options);
                let mode = talk.thread.options.mode;
                // While it works, only this can change at once. Full access takes a new start.
                if let Some(orders) = talk.orders.as_ref().filter(|_| talk.runs() && mode != before && mode != Mode::Full) {
                    let _ = orders.send(Order::Mode(mode));
                }
                self.save(&id);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn choose_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose project folder".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            reach(&this, cx, |this, _, cx| this.set_project(paths.into_iter().next(), cx)).await;
        })
        .detach();
    }

    pub(super) fn set_project(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        self.chats.draft.folder = folder;
        self.take_team();
        self.look_at_branches(cx);
        self.look_at_files(cx);
        self.ask_models(cx);
        cx.notify();
    }

    pub(super) fn settle_talk(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(talk) = self.chats.talk_mut(id) {
            talk.thread.settled = !talk.thread.settled;
            // Nobody needs its program any more, and it starts again with the next message.
            if talk.thread.settled && !talk.runs() {
                talk.orders = None;
            }
        }
        if self.chats.talk(id).is_some_and(|t| t.thread.settled) {
            self.close_web(id);
            self.chats.desk.stop(id);
        }
        self.save(id);
        cx.notify();
    }

    pub(super) fn delete_talk(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.chats.talks.iter().position(|t| t.thread.id == id) else { return };
        let talk = self.chats.talks.remove(at);
        self.close_web(id);
        self.chats.desk.stop(id);
        self.chats.drawers.remove(id);
        self.chats.shells.remove(id);
        let sent = talk.thread.items.iter().filter_map(|i| if let Item::You { images, .. } = i { Some(images) } else { None });
        for picture in sent.flatten().chain(&talk.thread.draft.images).filter(|p| self.chats.store.is_ours(p)) {
            let _ = std::fs::remove_file(picture);
        }
        if let Err(error) = self.chats.store.delete(id) {
            self.say(false, format!("It was not deleted: {error:#}"));
        }
        // Another agent can work in the same one.
        let shared = self.chats.talks.iter().any(|t| t.thread.worktree == talk.thread.worktree);
        if let Some(tree) = talk.thread.worktree.clone().filter(|_| !shared) {
            // Its agent has to be gone first.
            let turn = talk.one_at_a_time.clone();
            drop(talk);
            let removed = cx.background_spawn(async move {
                let _turn = turn.lock_owned().await;
                store::remove_worktree(&tree).map_err(|_| tree)
            });
            cx.spawn(async move |this, cx| {
                if let Err(tree) = removed.await {
                    reach(&this, cx, |this, _, cx| {
                        this.say(true, format!("Its worktree stays, as there is work in it: {}", tree.path.display()));
                        cx.notify();
                    })
                    .await;
                }
            })
            .detach();
        }
        if self.leave(&Place::Talk(id.into()), window, cx) {
            self.new_session(window, cx);
        }
        cx.notify();
    }

    /// Whether the open conversation can be followed from the Claude app, from now on.
    pub(super) fn follow_talk(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        match &talk.orders {
            Some(orders) => drop(orders.send(Order::Remote(on))),
            None => self.say(false, "It is asleep. Write to it first, and it can be followed from then on".into()),
        }
        if let Some(talk) = self.chats.talk_mut(id).filter(|_| !on) {
            talk.remote = None;
        }
        cx.notify();
    }

    /// Goes on with a conversation in a terminal, with everything the agent has there.
    pub(super) fn talk_in_terminal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        let (Some(session), Ok(login)) = (talk.thread.session.clone(), providers::parse(&talk.thread.login)) else { return };
        if talk.runs() {
            return self.say(false, "Wait until it is done, or stop it first".into());
        }
        talk.orders = None;
        let resume = match login.provider.id {
            "codex" => "resume",
            "antigravity" => "--conversation",
            _ => "--resume",
        };
        let args = arguments(Some(&login), &[resume, &session]);
        let folder = talk.thread.place().to_path_buf();
        let launch = Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.open_session(launch, login.provider.icon, window, cx);
    }

    /// Writes down where every conversation stands, and lets their programs end.
    pub(super) fn leave_talks(&mut self) {
        let begun: Vec<String> = self.chats.talks.iter().filter_map(|t| t.thread.job.clone()).collect();
        begun.iter().for_each(|job| self.job_now(job, "failed", "Kinwire was closed there before it was done", None));
        for talk in &mut self.chats.talks {
            talk.thread.job = None;
            let changed = talk.runs() || !talk.queue.is_empty();
            if changed {
                // What waits is not sent any more, and not lost either.
                let waiting = std::mem::take(&mut talk.queue);
                let draft = std::mem::take(&mut talk.thread.draft);
                talk.thread.draft = Words::joined(waiting.into_iter().chain([draft]));
                talk.heard(News::Closed { problem: Some("You quit while it was at work".into()) });
            }
            talk.orders = None;
            // What was only written, and never sent, is there again the next time.
            let _ = self.chats.store.save(&talk.thread);
        }
    }

    pub(super) fn ask_name(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.chats.talk(id).map(|t| t.thread.title.clone()) else { return };
        let line = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let (key, named) = (id.to_string(), line.clone());
        cx.subscribe_in(&line, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.name_talk(&key, window, cx);
            }
        })
        .detach();
        self.front = Some(Front::Name(id.into(), line));
        named.update(cx, |line, cx| line.focus(window, cx));
        cx.notify();
    }

    pub(super) fn name_talk(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Name(_, line)) = &self.front else { return };
        let name = title_of(&line.read(cx).value());
        if let Some(talk) = self.chats.talk_mut(id) {
            talk.thread.title = name;
        }
        self.save(id);
        self.front = None;
        self.focus_back(window, cx);
        cx.notify();
    }

    pub(super) fn ask_to_delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.front = Some(Front::Delete(id.into(), self.is_kept_elsewhere(id)));
        window.focus(&self.focus, cx);
        cx.notify();
    }
}

/// Where a program runs, without what belongs to the agent that may have started this window.
fn place(command: &mut std::process::Command, folder: &Path, path: Option<&str>) {
    command.current_dir(folder);
    for name in NOT_PASSED_ON.iter().filter(|name| **name != providers::LOGIN) {
        command.env_remove(name);
    }
    let path = path.map(std::ffi::OsString::from).or_else(|| std::env::var_os("PATH"));
    if let Some(path) = with_own(path.unwrap_or_default(), std::env::current_exe().ok().as_deref()) {
        command.env("PATH", path);
    }
}

/// The folders for programs with that of this one first, so that the plugin of an agent finds this Kinwire and not an older one
/// that is installed as well.
pub(in crate::gui) fn with_own(path: std::ffi::OsString, own: Option<&Path>) -> Option<std::ffi::OsString> {
    let own = own.filter(|own| own.file_name().is_some_and(|name| name == "kinwire")).and_then(Path::parent);
    let all = own.map(Path::to_path_buf).into_iter().chain(std::env::split_paths(&path).filter(|p| Some(p.as_path()) != own));
    std::env::join_paths(all).ok().filter(|all| !all.is_empty())
}

type Prepared = (std::process::Command, Box<dyn Talks>, Option<String>);

fn prepare(
    engine: &Engine,
    thread: &Thread,
    key: &str,
    path: Option<&str>,
    browser: bool,
    computer: bool,
) -> anyhow::Result<Prepared> {
    let login = providers::parse(key)?;
    let folder = thread.place().to_path_buf();
    anyhow::ensure!(folder.is_dir(), "The folder {} is not there any more", folder.display());
    let (mut command, note) = engine.command(&login)?;
    let session = thread.session.as_deref();
    // The one that answers for this computer needs none.
    let home = engine.home.as_ref().filter(|_| !thread.contact);
    // Whoever sits at another computer cannot see what happens on this one.
    let computer = computer && !thread.helps;
    let servers = home.map(|home| Shell::window_tools(home.path(), &thread.id, browser, computer)).unwrap_or_default();
    let hint = super::run::hint(&std::env::var("SHELL").unwrap_or_else(|_| "sh".into()));
    let talks: Box<dyn Talks> = match login.provider.kind {
        _ if login.provider.id == "grok" => {
            command.args(grok::arguments(&thread.options));
            Box::new(grok::Grok::new(folder.clone(), thread.options.clone(), thread.session.clone()).with_servers(servers))
        }
        Kind::Single => {
            command.args(antigravity::arguments(&thread.options, session));
            Box::new(antigravity::Antigravity::new(folder.clone()))
        }
        Kind::Folder { .. } => {
            command.arg("app-server");
            for (name, program, args) in servers {
                // Texts and lists are written the same there as in JSON.
                let name = format!("mcp_servers.{name}");
                command.args(["-c", &format!("{name}.command={}", serde_json::json!(program))]);
                command.args(["-c", &format!("{name}.args={}", serde_json::json!(args))]);
            }
            Box::new(Codex::new(folder.clone(), thread.options.clone(), thread.session.clone()).told(hint))
        }
        _ => {
            if !servers.is_empty() {
                let one = |(name, program, args): &super::talk::Server| {
                    (name.to_string(), serde_json::json!({ "type": "stdio", "command": program, "args": args }))
                };
                let all: serde_json::Map<String, serde_json::Value> = servers.iter().map(one).collect();
                let servers = serde_json::json!({ "mcpServers": all });
                // First, as it takes everything up to the next one that begins with dashes.
                command.args(["--mcp-config", &servers.to_string()]);
            }
            command.args(claude::arguments(&thread.options, session)).args(["--append-system-prompt", &hint]);
            // As the agent names them, where the way to the project goes through a link.
            let talks = Claude::new(folder.canonicalize().unwrap_or_else(|_| folder.clone()));
            // A model on this computer has nothing to do with an account that could be followed from elsewhere.
            // Nor has one that is paid for with a key.
            let followed = login.provider.is_claude() && !login.provider.is_local() && !crate::keys::is_keyed(&login);
            Box::new(talks.with_remote(engine.remote && followed))
        }
    };
    place(&mut command, &folder, path);
    Ok((command, talks, note))
}

#[cfg(test)]
mod tests {
    use super::super::talk::Spent;
    use super::*;

    #[test]
    fn agents_find_the_kinwire_of_the_window_first() {
        let with = |path: &str, own: &str| with_own(path.into(), Some(Path::new(own))).unwrap();
        assert_eq!(with("/bin:/a/b:/usr/bin", "/a/b/kinwire"), "/a/b:/bin:/usr/bin");
        // Another program around it, such as a test, is not one the plugin could use.
        assert_eq!(with("/bin:/usr/bin", "/a/b/window-123"), "/bin:/usr/bin");
    }

    fn step(changes: Vec<Change>) -> Item {
        let (id, verb, what, output) = Default::default();
        Item::Step(Step { id, verb, what, output, state: State::Done, changes })
    }

    #[test]
    fn the_way_to_an_answer_is_folded_once_it_is_there() {
        let you = || Item::You { text: "Go".into(), at: 0, images: vec![] };
        let said = || Item::Said { text: "Hm".into() };
        let mut items = vec![you(), said(), step(vec![Change::whole("a", "x", '+')]), said()];
        let none = HashSet::new();
        assert_eq!(rows(&items, true, &none, false), [Row::You(0), Row::Said(1), Row::Step(2), Row::Said(3), Row::Works]);
        items.push(Item::End { ms: 5, at: 0, spent: Spent::default() });
        let folded = [
            Row::You(0),
            Row::Fold { end: 4, open: false },
            Row::Said(3),
            Row::Changes { from: 0, to: 4 },
            Row::Foot { said: 3, end: 4 },
        ];
        assert_eq!(rows(&items, false, &none, false), folded);
        let opened = rows(&items, false, &HashSet::from([4]), false);
        assert_eq!(&opened[1..4], [Row::Fold { end: 4, open: true }, Row::Said(1), Row::Step(2)]);
        // An answer without any work has nothing to fold.
        items.extend([you(), said(), Item::End { ms: 1, at: 0, spent: Spent::default() }]);
        assert_eq!(&rows(&items, false, &none, false)[5..], [Row::You(5), Row::Said(6), Row::Foot { said: 6, end: 7 }]);

        // Looking around is one line, and what did something stands alone.
        let look = |verb: &str, state| {
            let (id, what, output, changes) = Default::default();
            Item::Step(Step { id, verb: verb.into(), what, output, state, changes })
        };
        let mut items = vec![you(), look("Read", State::Done), look("Searched for", State::Done), look("Read", State::Done)];
        items.extend([look("Ran", State::Done), look("Read", State::Runs)]);
        let looked = Row::Looked { from: 1, to: 4, open: false };
        assert_eq!(rows(&items, true, &none, false), [Row::You(0), looked, Row::Step(4), Row::Step(5), Row::Works]);
        assert_eq!(rows(&items, true, &HashSet::from([1 + LOOKED]), false).len(), 8);
        assert_eq!(looked_at(&items[1..4]), "Read 2 files, searched once");
    }
}
