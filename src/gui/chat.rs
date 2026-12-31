//! What happens with conversations: starting them, sending, answering, and going on with one from yesterday.

use super::parts::Mark;
use super::start::{arguments, converses};
use super::talk::process;
use super::talk::store::{self, Last, Store};
use super::talk::{Item, Mode, Model, News, Options, Order, Reply, Talk, Talks, Thread, Wants, claude::Claude, codex::Codex};
use super::talk::{claude, title_of};
use super::terminal::pty::{Launch, NOT_PASSED_ON};
use super::{Front, Place, Shell};
use crate::home::Home;
use crate::ipc::{self, Request};
use crate::node::Opening;
use crate::providers::{self, Kind, Login};
use crate::{guard, launch, wire};
use gpui_kit::{
    AppContext as _, Context, Entity, FollowMode, ListAlignment, ListState, PathPromptOptions, Subscription, Window,
    component::input::{InputEvent, InputState, TextareaState},
    px,
};
use std::collections::{HashMap, HashSet};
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
    pub text: String,
    /// Its worktree is being made.
    pub making: bool,
}

/// Where the person writes.
pub struct Composer {
    pub of: String,
    pub area: Entity<TextareaState>,
    _changes: Subscription,
}

/// A line of the conversation as it is drawn, by the places of its items.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    You(usize),
    Said(usize),
    Step(usize),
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
    Works,
}

/// The conversation as it is drawn. What an ended turn did on its way is folded, so that its answer is what one sees.
pub fn rows(items: &[Item], runs: bool, open: &HashSet<usize>) -> Vec<Row> {
    let row = |n: usize| match &items[n] {
        Item::You { .. } => Row::You(n),
        Item::Said { .. } => Row::Said(n),
        Item::Step(_) => Row::Step(n),
        Item::Note { .. } => Row::Note(n),
        Item::End { .. } => Row::Works,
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
                    out.extend((from + asked..=last).map(row));
                }
                last + 1
            }
            _ => from + asked,
        };
        out.extend((after..to).map(row));
        if end.is_some() && items[from..to].iter().any(|i| matches!(i, Item::Step(s) if !s.changes.is_empty())) {
            out.push(Row::Changes { from, to });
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
    /// What was picked so far, for each question.
    pub picks: Vec<Vec<usize>>,
}

impl Default for Shown {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(600.0));
        list.set_follow_mode(FollowMode::Tail);
        Self { of: String::new(), rows: Vec::new(), list, open: HashSet::new(), picks: Vec::new() }
    }
}

pub struct Chats {
    pub engine: Engine,
    pub store: Store,
    pub talks: Vec<Talk>,
    pub draft: Draft,
    /// By login. Agents say it when they start.
    pub models: HashMap<String, Vec<Model>>,
    asked_models: HashSet<String>,
    /// Every login there is on this computer, once they are known.
    pub logins: Option<Vec<Login>>,
    pub branches: HashMap<PathBuf, String>,
    pub composer: Option<Composer>,
    pub shown: Shown,
    /// Whether what a conversation changed is shown beside it.
    pub changes: bool,
    pub settled: bool,
}

impl Chats {
    pub fn new(engine: Engine, store: Store) -> Self {
        let last = store.last();
        let mut options = last.options;
        // Going on without ever being asked is something to choose each time.
        if options.mode == Mode::Full {
            options.mode = Mode::Supervised;
        }
        let draft = Draft { folder: last.folder, options, worktree: last.worktree, ..Draft::default() };
        let talks = store.all().into_iter().map(Talk::kept).collect();
        Self {
            engine,
            store,
            talks,
            draft,
            models: HashMap::new(),
            asked_models: HashSet::new(),
            logins: None,
            branches: HashMap::new(),
            composer: None,
            shown: Shown::default(),
            changes: false,
            settled: false,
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
            (_, true, _) => Some((Mark::Full, "Working")),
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

    fn save(&mut self, id: &str) {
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
                if this.update_in(cx, |this, _, cx| this.heard(&id, run, news, cx)).is_err() {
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
        let looks = self.place == Place::Talk(id.into());
        let Some(talk) = self.chats.talk_mut(id).filter(|t| t.run == run) else { return };
        let keep = matches!(news, News::Session(_) | News::Login(_) | News::Closed { .. });
        let ended = talk.heard(news);
        if looks {
            talk.thread.news = false;
        }
        if ended || keep {
            self.save(id);
        }
        if ended {
            self.look_at_branches(cx);
            let next = self.chats.talk_mut(id).filter(|t| !t.queue.is_empty()).map(|t| t.queue.remove(0));
            if let Some(text) = next {
                self.deliver(id, &text, cx);
            }
        }
        if looks {
            self.draw_again();
        }
        cx.notify();
    }

    /// Works out the rows anew, and tells the list only about those that are others than before.
    pub(super) fn draw_again(&mut self) {
        let Some(talk) = self.open_talk() else { return };
        let id = talk.thread.id.clone();
        if self.chats.shown.of != id {
            self.chats.shown = Shown { of: id.clone(), ..Shown::default() };
        }
        let Some(talk) = self.chats.talk(&id) else { return };
        let new = rows(&talk.thread.items, talk.runs(), &self.chats.shown.open);
        let shown = &mut self.chats.shown;
        let same = new.iter().zip(&shown.rows).take_while(|(a, b)| a == b).count();
        if (same, new.len()) != (shown.rows.len(), shown.rows.len()) {
            shown.list.splice(same..shown.rows.len(), new.len() - same);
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
            let _ = this.update(cx, |this, cx| {
                this.chats.branches = branches;
                cx.notify();
            });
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
        self.place = Place::New;
        self.write_here(window, cx);
        self.look_at_branches(cx);
        self.ask_models(cx);
        // Asks the programs that run models here, which can take a moment.
        let found = cx.background_spawn(async {
            let installed = providers::ALL.iter().filter(|p| p.path().is_some());
            installed.flat_map(|p| p.logins()).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let logins = found.await;
            let _ = this.update(cx, |this, cx| {
                this.chats.logins = Some(logins);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
        let known = self.chats.models.contains_key(&key) || login.provider.is_local() || !converses(&login);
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
                if matches!(news, News::Models(_)) {
                    let _ = engine.news.send((key.clone(), 0, news));
                    orders.lock().unwrap_or_else(|e| e.into_inner()).take();
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(20), process::run(command, talks, received, tell)).await;
        });
        cx.notify();
    }

    pub(super) fn go_to_talk(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.place = Place::Talk(id.into());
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
        let (of, text) = match &self.place {
            Place::New => ("new".to_string(), self.chats.draft.text.clone()),
            Place::Talk(id) => (id.clone(), self.chats.talk(id).map(|t| t.thread.draft.clone()).unwrap_or_default()),
            _ => return,
        };
        if self.chats.composer.as_ref().is_none_or(|c| c.of != of) {
            let area = cx.new(|cx| {
                let area = TextareaState::new(window, cx).auto_grow(2, 12).submit_on_enter(true);
                area.placeholder("Ask for anything").default_value(text)
            });
            let changes = cx.subscribe_in(&area, window, |this, area, event, window, cx| match event {
                InputEvent::Change => {
                    let text = area.read(cx).value().to_string();
                    match &this.place {
                        Place::New => this.chats.draft.text = text,
                        Place::Talk(id) => {
                            let id = id.clone();
                            if let Some(talk) = this.chats.talk_mut(&id) {
                                talk.thread.draft = text;
                            }
                        }
                        _ => {}
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Blur => {
                    if let Place::Talk(id) = this.place.clone() {
                        this.save(&id);
                    }
                }
                _ => {}
            });
            self.chats.composer = Some(Composer { of, area, _changes: changes });
        }
        self.focus_back(window, cx);
    }

    fn empty_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = &self.chats.composer {
            composer.area.clone().update(cx, |area, cx| area.set_value("", window, cx));
        }
    }

    /// Sends what was written: to begin, to answer what it asks, for later while it works, or as the next message.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.place.clone() {
            Place::New => self.begin(window, cx),
            Place::Talk(id) => {
                let Some(talk) = self.chats.talk_mut(&id) else { return };
                let text = std::mem::take(&mut talk.thread.draft).trim().to_string();
                if text.is_empty() {
                    return;
                }
                match talk.asks.first().map(|a| a.wants.clone()) {
                    Some(Wants::Answers(questions)) if questions.len() == 1 => self.reply(Reply::Answers(vec![text]), cx),
                    Some(_) => self.reply(Reply::No(text), cx),
                    None if talk.runs() => talk.queue.push(text),
                    None => self.deliver(&id, &text, cx),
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
        let (Some(folder), text) = (draft.folder.clone(), draft.text.trim().to_string()) else { return };
        if draft.making {
            return;
        }
        let last = Last { folder: Some(folder.clone()), options: draft.options.clone(), worktree: draft.worktree };
        if !converses(&login) {
            let with = draft.login.clone();
            let args = arguments(with.as_ref(), &[]);
            let launch = Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
            return self.open_session(launch, login.provider.icon, window, cx);
        }
        if text.is_empty() {
            return;
        }
        if let Err(error) = self.chats.store.set_last(&last) {
            self.say(false, format!("What you chose was not kept: {error:#}"));
        }
        let draft = &mut self.chats.draft;
        let mut options = draft.options.clone();
        if login.provider.is_local() {
            (options.model, options.effort) = Default::default();
        }
        let thread = Thread { id: wire::new_id("t"), folder: folder.clone(), login: login.key(), options, ..Thread::default() };
        // The project's own account can be another one by now, for example when a limit was reached.
        let ask = draft.login.is_none();
        if !draft.worktree {
            return self.begun(thread, ask, &text, window, cx);
        }
        draft.making = true;
        let short: String = guard::slug(&title_of(&text)).chars().take(24).collect();
        let name = format!("{}-{}", short.trim_end_matches('-'), &thread.id[2..6]);
        let made = cx.background_spawn(async move { store::worktree(&folder, &name) });
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.chats.draft.making = false;
                match made {
                    Ok(tree) => this.begun(Thread { worktree: Some(tree), ..thread }, ask, &text, window, cx),
                    Err(error) => this.say(false, format!("The worktree could not be made: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn begun(&mut self, thread: Thread, ask: bool, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = thread.id.clone();
        self.chats.talks.push(Talk { thread, ..Talk::default() });
        self.chats.draft.text.clear();
        self.deliver_first(&id, text, ask, cx);
        // Someone can be somewhere else by now, when it had to wait for its worktree.
        if self.place == Place::New {
            self.empty_composer(window, cx);
            self.go_to_talk(&id, window, cx);
        }
        self.look_at_branches(cx);
    }

    fn deliver(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        self.deliver_first(id, text, false, cx);
    }

    fn deliver_first(&mut self, id: &str, text: &str, ask: bool, cx: &mut Context<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        talk.say(text);
        // What was chosen since then takes a new start, which goes on with the same conversation.
        if talk.orders.is_none() || talk.runs_with != talk.thread.options {
            self.start(id, ask);
        }
        let talk = self.chats.talk(id);
        if let Some(orders) = talk.and_then(|t| t.orders.as_ref()) {
            let _ = orders.send(Order::Say(text.into()));
        }
        self.save(id);
        cx.notify();
    }

    /// Starts the program behind a conversation. One that runs already ends first.
    fn start(&mut self, id: &str, ask: bool) {
        let (engine, path) = (self.chats.engine.clone(), self.path.clone());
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
            if ask && let Some(home) = &engine.home {
                let request = Request::AccountFor { folder: thread.folder.clone() };
                if let Ok(open) = ipc::call::<Opening>(home, &request).await
                    && providers::parse(&open.login).is_ok_and(|l| converses(&l))
                {
                    let words = open.why.as_ref().map(|why| launch::switched(&open, why));
                    let words = words.or_else(|| open.blocked.then(|| launch::stuck(&open)));
                    words.into_iter().for_each(|text| tell(News::Note { text, bad: false }));
                    key = open.login;
                    tell(News::Login(key.clone()));
                }
            }
            let first = thread.session.is_none();
            let prepared = tokio::task::spawn_blocking(move || prepare(&engine, &thread, &key, path.as_deref()));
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
        let waiting = std::mem::take(&mut talk.queue);
        if !waiting.is_empty() {
            let all = waiting.into_iter().chain(Some(std::mem::take(&mut talk.thread.draft))).filter(|t| !t.is_empty());
            let text = all.collect::<Vec<_>>().join("\n\n");
            talk.thread.draft = text.clone();
            if let Some(composer) = &self.chats.composer {
                composer.area.clone().update(cx, |area, cx| area.set_value(text, window, cx));
            }
        }
        cx.notify();
    }

    /// Answers what the open conversation waits for first.
    pub(super) fn reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        self.chats.shown.picks.clear();
        if let Some(talk) = self.chats.talk_mut(&id) {
            talk.answer(reply);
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
            Place::New => change(&mut self.chats.draft.options),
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
            let _ = this.update_in(cx, |this, _, cx| this.set_project(paths.into_iter().next(), cx));
        })
        .detach();
    }

    pub(super) fn set_project(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        self.chats.draft.folder = folder;
        self.look_at_branches(cx);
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
        self.save(id);
        cx.notify();
    }

    pub(super) fn delete_talk(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.chats.talks.iter().position(|t| t.thread.id == id) else { return };
        let talk = self.chats.talks.remove(at);
        if let Err(error) = self.chats.store.delete(id) {
            self.say(false, format!("It was not deleted: {error:#}"));
        }
        if let Some(tree) = talk.thread.worktree.clone() {
            // Its agent has to be gone first.
            let turn = talk.one_at_a_time.clone();
            drop(talk);
            let removed = cx.background_spawn(async move {
                let _turn = turn.lock_owned().await;
                store::remove_worktree(&tree).map_err(|_| tree)
            });
            cx.spawn(async move |this, cx| {
                if let Err(tree) = removed.await {
                    let _ = this.update(cx, |this, cx| {
                        this.say(true, format!("Its worktree stays, as there is work in it: {}", tree.path.display()));
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        if self.place == Place::Talk(id.into()) {
            self.new_session(window, cx);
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
        let resume = if matches!(login.provider.kind, Kind::Folder { .. }) { "resume" } else { "--resume" };
        let args = arguments(Some(&login), &[resume, &session]);
        let folder = talk.thread.place().to_path_buf();
        let launch = Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.open_session(launch, login.provider.icon, window, cx);
    }

    /// Writes down where every conversation stands, and lets their programs end.
    pub(super) fn leave_talks(&mut self) {
        for talk in &mut self.chats.talks {
            let changed = talk.runs() || !talk.queue.is_empty();
            if changed {
                // What waits is not sent any more, and not lost either.
                let waiting = std::mem::take(&mut talk.queue);
                let draft = waiting.into_iter().chain(Some(std::mem::take(&mut talk.thread.draft))).filter(|t| !t.is_empty());
                talk.thread.draft = draft.collect::<Vec<_>>().join("\n\n");
                talk.heard(News::Closed { problem: Some("You quit while it was at work".into()) });
            }
            talk.orders = None;
            if changed || self.place == Place::Talk(talk.thread.id.clone()) {
                let _ = self.chats.store.save(&talk.thread);
            }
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
        self.front = Some(Front::Delete(id.into()));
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
    if let Some(path) = path {
        command.env("PATH", path);
    }
}

type Prepared = (std::process::Command, Box<dyn Talks>, Option<String>);

fn prepare(engine: &Engine, thread: &Thread, key: &str, path: Option<&str>) -> anyhow::Result<Prepared> {
    let login = providers::parse(key)?;
    let folder = thread.place().to_path_buf();
    anyhow::ensure!(folder.is_dir(), "The folder {} is not there any more", folder.display());
    let (mut command, note) = engine.command(&login)?;
    let talks: Box<dyn Talks> = match login.provider.kind {
        Kind::Folder { .. } => {
            command.arg("app-server");
            Box::new(Codex::new(folder.clone(), thread.options.clone(), thread.session.clone()))
        }
        _ => {
            command.args(claude::arguments(&thread.options, thread.session.as_deref()));
            // As the agent names them, where the way to the project goes through a link.
            Box::new(Claude::new(folder.canonicalize().unwrap_or_else(|_| folder.clone())))
        }
    };
    place(&mut command, &folder, path);
    Ok((command, talks, note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::talk::{Change, State, Step};

    fn step(changes: Vec<Change>) -> Item {
        let (id, verb, what, output) = Default::default();
        Item::Step(Step { id, verb, what, output, state: State::Done, changes })
    }

    #[test]
    fn the_way_to_an_answer_is_folded_once_it_is_there() {
        let you = || Item::You { text: "Go".into(), at: 0 };
        let said = || Item::Said { text: "Hm".into() };
        let mut items = vec![you(), said(), step(vec![Change::whole("a", "x", '+')]), said()];
        let none = HashSet::new();
        assert_eq!(rows(&items, true, &none), [Row::You(0), Row::Said(1), Row::Step(2), Row::Said(3), Row::Works]);
        items.push(Item::End { ms: 5 });
        let folded = [Row::You(0), Row::Fold { end: 4, open: false }, Row::Said(3), Row::Changes { from: 0, to: 4 }];
        assert_eq!(rows(&items, false, &none), folded);
        let opened = rows(&items, false, &HashSet::from([4]));
        assert_eq!(&opened[1..4], [Row::Fold { end: 4, open: true }, Row::Said(1), Row::Step(2)]);
        // An answer without any work has nothing to fold.
        items.extend([you(), said(), Item::End { ms: 1 }]);
        assert_eq!(&rows(&items, false, &none)[4..], [Row::You(5), Row::Said(6)]);
    }
}
