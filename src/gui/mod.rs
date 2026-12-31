//! The window: `kinwire app`. It shows and changes the same things as the overview in the terminal, with the same state behind
//! it (`tui::App`), and opens sessions in terminals of its own.
//!
//! How it looks follows a few rules. Everything is grey, and what something means is said by a shape and a word. Space groups
//! things, not boxes and lines. There is one primary button at most, and an empty page says in one line what to do.

mod layers;
mod pages;
mod parts;
#[cfg(feature = "gui-preview")]
pub mod preview;
mod reader;
mod start;
mod terminal;
mod theme;

use crate::home::Home;
use crate::ipc::{self, Request};
use crate::tui::{self, Act, App as Brain, Event, Field, Layer, REFRESH, Row, Set, TOAST, Tab};
use anyhow::Result;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Bounds, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, ListAlignment, ListState, Menu, MenuItem, OsAction,
    ParentElement as _, PathPromptOptions, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, WeakEntity, Window, WindowBounds, WindowOptions, actions,
    assets::{Assets, IconName, icon_assets},
    component::{
        TitleBar,
        input::{self, InputEvent, InputState, TextareaState},
    },
    div, point,
    prelude::FluentBuilder as _,
    px, size,
};
use parts::Mark;
use ratatui::crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyModifiers};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use terminal::Terminal;
use terminal::pty::Launch;
use theme::Look;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

actions!(kinwire, [NewSession, CloseSession, Back, Quit, Hide, HideOthers, ShowAll, Minimize, Settings]);
actions!(kinwire, [GoOverview, GoIssues, GoTests, GoMessages, GoUsage]);

const CONTEXT: &str = "Kinwire";

macro_rules! held {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}
/// Pages in the sidebar. The settings have their place below.
const PAGES: [(Tab, IconName); 5] = [
    (Tab::Overview, IconName::LayoutDashboard),
    (Tab::Issues, IconName::CircleDot),
    (Tab::Tests, IconName::ListChecks),
    (Tab::Messages, IconName::MessageCircle),
    (Tab::Usage, IconName::Gauge),
];

icon_assets!(MoreIcons, [CircleDot, ListChecks, MessageCircle, Gauge, SquarePen, ListFilter, Lock, X]);

/// The icons of the kit, and those it does not bring along.
struct Icons;

impl gpui_kit::AssetSource for Icons {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Page,
    Session(u64),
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
    launch: Launch,
    view: Entity<Terminal>,
    _told: Subscription,
}

/// What only this window asks. Everything else is a layer of the overview.
enum Front {
    Start(start::Start),
    Close(u64),
    Quit,
}

/// The fields of the form that is open.
struct Fields {
    of: String,
    lines: Vec<Entity<InputState>>,
    text: Option<Entity<TextareaState>>,
    _changes: Vec<Subscription>,
}

pub struct Shell {
    brain: Brain,
    link: Option<Link>,
    look: Look,
    place: Place,
    focus: FocusHandle,
    /// The person goes through the lists with the keyboard, so the chosen row is shown.
    keys: bool,
    scroll: [ScrollHandle; 6],
    sessions: Vec<Open>,
    next: u64,
    front: Option<Front>,
    /// A first message that was begun and not sent.
    begun: String,
    last_folder: Option<PathBuf>,
    fields: Option<Fields>,
    reading: ListState,
    fetching: bool,
    /// The version of the background program, where it is another one.
    other_version: Option<String>,
    program: PathBuf,
    path: Option<String>,
}

fn key(code: KeyCode) -> Event {
    Event::Input(Input::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

impl Shell {
    fn new(link: Option<Link>, look: Look, program: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            brain: Brain::new(),
            link,
            look,
            place: Place::Page,
            focus: cx.focus_handle(),
            keys: false,
            scroll: Default::default(),
            sessions: Vec::new(),
            next: 0,
            front: None,
            begun: String::new(),
            last_folder: None,
            fields: None,
            reading: ListState::new(0, ListAlignment::Bottom, px(600.0)),
            fetching: false,
            other_version: None,
            program,
            path: None,
        }
    }

    /// Listens to the background program for as long as the window is open.
    fn listen(&mut self, mut events: UnboundedReceiver<Event>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update_in(cx, |this, window, cx| this.event(event, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            while this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_ok() {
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
                let _ = this.update_in(cx, |this, window, cx| then(this, answer, window, cx));
            }
        })
        .detach();
    }

    fn ask_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.link.as_ref().map(|l| l.home.clone()) else { return };
        let status = async move {
            ipc::ensure_running(&home).await?;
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
            let _ = this.update(cx, |this, _| this.path = path);
        })
        .detach();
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
        self.fetch();
    }

    fn fetch(&mut self) {
        if let Some(link) = self.link.as_ref().filter(|_| !self.fetching) {
            self.fetching = true;
            link.fetch();
        }
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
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
        self.tell(event, window, cx);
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
            Some(Layer::Write { to, .. }) => format!("write {to}"),
            _ => String::new(),
        };
        if self.fields.as_ref().map_or("", |f| &f.of) == of {
            return;
        }
        let had = self.fields.take().is_some();
        let (mut lines, mut text, mut changes) = (Vec::new(), None, Vec::new());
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
            Some(Layer::Write { text: field, .. }) => {
                let value: String = field.text.iter().collect();
                let area =
                    cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 12).submit_on_enter(true).default_value(value));
                changes.push(cx.subscribe_in(&area, window, |this, area, event, window, cx| match event {
                    InputEvent::Change => {
                        let value = area.read(cx).value();
                        if let Some(Layer::Write { text, problem, .. }) = this.brain.layers.last_mut() {
                            problem.clear();
                            *text = Field::new("", &value);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    _ => {}
                }));
                text = Some(area);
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
        if let Some(area) = &text {
            area.update(cx, |area, cx| area.focus(window, cx));
        }
        self.fields = Some(Fields { of, lines, text, _changes: changes });
    }

    /// Lets the person point at a folder or a file, instead of typing where it is.
    fn choose_path(&mut self, n: usize, file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = Some(if file { "Choose file" } else { "Choose folder" }.into());
        let answer = cx.prompt_for_paths(PathPromptOptions { files: file, directories: !file, multiple: false, prompt });
        let Some((line, of)) = self.fields.as_ref().and_then(|f| Some((f.lines.get(n)?.clone(), f.of.clone()))) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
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
            });
        })
        .detach();
    }

    /// Sends the form or the message on top.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.brain.layers.last_mut() {
            Some(Layer::Ask { sent: None, .. }) => self.act(|brain| brain.submit(), window, cx),
            Some(Layer::Write { on_tick, .. }) => {
                *on_tick = false;
                self.press(KeyCode::Enter, window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn focus_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = match self.place {
            Place::Session(id) => self.sessions.iter().find(|s| s.id == id),
            Place::Page => None,
        };
        match session {
            Some(session) => window.focus(&session.view.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    fn go(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.place = Place::Page;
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
        self.place = Place::Session(id);
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.calls = false;
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Opens what a row stands for.
    fn open_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        self.keys = false;
        self.act(
            |brain| {
                let tab = brain.tab as usize;
                brain.row[tab] = Some(row);
                brain.settle();
                brain.open()
            },
            window,
            cx,
        );
        self.focus_front(window, cx);
        cx.notify();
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
        self.act(
            |brain| {
                brain.row[Tab::Settings as usize] = Some(Row::Set(set));
                brain.settle();
                brain.change(by)
            },
            window,
            cx,
        );
        self.focus_front(window, cx);
        cx.notify();
    }

    fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.look = look;
        look.show(cx);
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
        if self.place == Place::Session(id) {
            // The one that took its place, or the last.
            let next = at.and_then(|at| self.sessions.get(at).or(self.sessions.last())).map(|s| s.id);
            self.place = next.map_or(Place::Page, Place::Session);
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Asks before running sessions or an unsent message are lost. Returns whether the window may close now.
    fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.sessions.iter().any(|s| s.over.is_none()) && !matches!(self.front, Some(Front::Quit)) {
            self.front = Some(Front::Quit);
            window.focus(&self.focus, cx);
            return false;
        }
        self.brain.leave();
        if let Some((_, text, _)) = self.brain.toast.as_mut().filter(|_| !self.brain.quit) {
            *text = text.replace("Press esc again to quit without it", "Quit again to leave without it");
        }
        self.brain.quit
    }

    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_quit(window, cx) {
            self.sessions.clear();
            cx.quit();
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(front) = self.front.take() {
            if let Front::Start(start) = front {
                self.begun = start.text(cx);
            }
            self.focus_back(window, cx);
        } else if !self.brain.layers.is_empty() {
            self.press(KeyCode::Esc, window, cx);
        }
        cx.notify();
    }

    /// Keys on pages and in dialogs without fields. Letters that do something, as in the terminal, are left out: nothing here
    /// says so, and whoever types without looking would start things they never meant.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if !self.focus.is_focused(window) || held.platform || held.control || held.alt || self.front.is_some() {
            return;
        }
        let asks = self.layer().is_some();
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
            "left" if self.brain.tab == Tab::Settings => KeyCode::Left,
            "right" if self.brain.tab == Tab::Settings => KeyCode::Right,
            _ => return,
        };
        self.keys = true;
        self.press(code, window, cx);
        self.focus_front(window, cx);
        cx.stop_propagation();
    }

    /// For tests, in words.
    #[cfg(feature = "gui-preview")]
    fn state(&self, cx: &App) -> String {
        let front = match &self.front {
            Some(Front::Start(start)) => format!("start a session: {:?}", start.text(cx)),
            Some(Front::Close(id)) => format!("close {id}?"),
            Some(Front::Quit) => "quit?".into(),
            None => format!("{:?}", self.brain.layers.last()),
        };
        let place = match self.place {
            Place::Page => self.brain.tab.name().to_string(),
            Place::Session(id) => format!("session {id}"),
        };
        let sessions = self.sessions.iter().map(|s| format!("{} {:?} {:?}", s.id, s.title, s.over)).collect::<Vec<_>>();
        let said = self.brain.toast.as_ref().map(|(_, text, _)| text);
        format!("place: {place}\nfront: {front}\nsaid: {said:?}\nsessions: {}", sessions.join(", "))
    }

    fn side(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on_page = self.place == Place::Page;
        let tab = self.brain.tab;
        let pages = PAGES.map(|(page, icon)| {
            let news = page == Tab::Messages && self.brain.news();
            parts::side_row(
                format!("page-{}", page.name()),
                parts::icon(icon),
                page.name(),
                on_page && tab == page,
                cx.listener(move |this, _, window, cx| this.go(page, window, cx)),
            )
            .when(news, |row| row.child(parts::mark(Mark::Full)).tooltip(parts::tip("Something waits for you to read it")))
            .test_support()
        });
        let sessions = self.sessions.iter().map(|s| {
            let id = s.id;
            let chosen = self.place == Place::Session(id);
            let label = if s.title.is_empty() { s.name.clone() } else { s.title.clone() };
            let sign = match (s.calls, &s.over) {
                (true, _) => Mark::Full,
                (_, Some(_)) => Mark::Empty,
                _ => Mark::None,
            };
            let about = match (s.calls, &s.over) {
                (true, _) => format!("{} wants you", s.name),
                (_, Some(why)) => format!("{}: {why}", s.name),
                _ => format!("In {}", s.launch.folder.display()),
            };
            parts::side_row(
                ("session", id),
                parts::agent_icon(s.icon),
                label,
                chosen,
                cx.listener(move |this, _, window, cx| this.go_to_session(id, window, cx)),
            )
            .when(sign != Mark::None, |row| row.child(parts::mark(sign)))
            .tooltip(parts::tip(about))
            .test_support()
            .into_any_element()
        });
        let sessions: Vec<AnyElement> = sessions.collect();
        let new = parts::side_row(
            "new-session",
            parts::icon(IconName::SquarePen),
            "New session",
            false,
            cx.listener(|this, _, window, cx| this.new_session(window, cx)),
        )
        .child(parts::muted(if cfg!(target_os = "macos") { "⌘N" } else { "Ctrl N" }).text_size(px(12.0)))
        .test_support();
        let settings = parts::side_row(
            "page-Settings",
            parts::icon(IconName::Settings),
            "Settings",
            on_page && tab == Tab::Settings,
            cx.listener(|this, _, window, cx| this.go(Tab::Settings, window, cx)),
        )
        .test_support();
        let some = !sessions.is_empty();
        div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(parts::SIDEBAR))
            .h_full()
            .bg(theme::sidebar())
            .child(parts::drags_window(div()).flex_none().h(px(parts::HEADER)))
            .child(div().flex().flex_col().flex_none().px_2().child(new).child(div().h_3()).children(pages))
            .child(
                div()
                    .id("sessions")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pt_6()
                    .when(some, |list| list.child(parts::muted("Sessions").px_2().pb_1().text_size(px(12.0))).children(sessions)),
            )
            .child(div().flex_none().p_2().child(settings))
    }

    /// Says what is wrong with the background program, and offers the way out.
    fn trouble(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (words, button, act) = match (&self.brain.problem, &self.other_version) {
            (Some(problem), _) => (crate::gui::pages::sentence(problem), "Start it", Act::Start),
            (None, Some(version)) => {
                let own = env!("CARGO_PKG_VERSION");
                (format!("Kinwire {version} still runs in the background, and this is {own}"), "Restart it", Act::Restart)
            }
            _ => return None,
        };
        let busy = self.brain.busy().is_some();
        let press = cx.listener(move |this, _, window, cx| {
            let act = act.clone();
            this.act(|_| vec![act], window, cx);
            cx.notify();
        });
        let button = parts::text_button("repair", if busy { "One moment…" } else { button });
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .mx(px(parts::EDGE))
                .mb_3()
                .px_3()
                .py_2()
                .rounded(px(8.0))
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
            (Some(busy), _) => (Mark::Waits, format!("{busy}…")),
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
            .rounded(px(10.0))
            .bg(theme::floating())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::shadow())
            .child(parts::mark(sign))
            .child(div().min_w_0().child(text));
        Some(div().absolute().bottom_6().left_0().right_0().flex().justify_center().child(card).into_any_element())
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.place {
            Place::Session(id) => self.session_page(id, cx),
            Place::Page if self.is_reading() => self.reader_page(cx),
            Place::Page => self.page(window, cx),
        };
        let trouble = self.trouble(cx).filter(|_| self.place == Place::Page);
        let front = self.front_layer(window, cx);
        div()
            .id("kinwire")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &Back, window, cx| this.back(window, cx)))
            .on_action(cx.listener(|this, _: &NewSession, window, cx| this.new_session(window, cx)))
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| match this.place {
                Place::Session(id) => this.close_session(id, window, cx),
                Place::Page => this.quit(window, cx),
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(window, cx)))
            .on_action(cx.listener(|this, _: &Settings, window, cx| this.go(Tab::Settings, window, cx)))
            .on_action(cx.listener(|this, _: &GoOverview, window, cx| this.go(Tab::Overview, window, cx)))
            .on_action(cx.listener(|this, _: &GoIssues, window, cx| this.go(Tab::Issues, window, cx)))
            .on_action(cx.listener(|this, _: &GoTests, window, cx| this.go(Tab::Tests, window, cx)))
            .on_action(cx.listener(|this, _: &GoMessages, window, cx| this.go(Tab::Messages, window, cx)))
            .on_action(cx.listener(|this, _: &GoUsage, window, cx| this.go(Tab::Usage, window, cx)))
            .flex()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .font_family(theme::TEXT)
            .text_size(px(14.0))
            .line_height(px(20.0))
            .child(self.side(cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(trouble.map(|t| div().flex().flex_col().pt_3().child(t)))
                    .child(page)
                    .children(self.notice()),
            )
            .children(front)
    }
}

fn menus() -> Vec<Menu> {
    let pages = [
        MenuItem::action("Overview", GoOverview),
        MenuItem::action("Issues", GoIssues),
        MenuItem::action("Tests", GoTests),
        MenuItem::action("Messages", GoMessages),
        MenuItem::action("Usage", GoUsage),
    ];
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
        Menu::new("View").items(pages),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
    ]
}

fn init(look: Look, cx: &mut App) {
    gpui_kit::init(cx);
    theme::init(cx);
    look.show(cx);
    let bound = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", Back, bound),
        KeyBinding::new(held!("n"), NewSession, bound),
        KeyBinding::new(held!("q"), Quit, bound),
        KeyBinding::new(held!(","), Settings, bound),
        KeyBinding::new(held!("1"), GoOverview, bound),
        KeyBinding::new(held!("2"), GoIssues, bound),
        KeyBinding::new(held!("3"), GoTests, bound),
        KeyBinding::new(held!("4"), GoMessages, bound),
        KeyBinding::new(held!("5"), GoUsage, bound),
    ]);
    // Elsewhere, ctrl-w deletes a word in the terminal.
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-w", CloseSession, bound),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    }
    terminal::bind_keys(cx);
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
        ..TitleBar::window_options()
    }
}

/// Opens the window, and returns when the person quits. Has to run on the main thread, as the system wants it.
pub async fn open(home: Home) -> Result<()> {
    let (events, received) = unbounded_channel();
    let finishing: Arc<Mutex<JoinSet<()>>> = Arc::default();
    let link = Link { home: home.clone(), tokio: Handle::current(), events, finishing: finishing.clone() };
    let (look, program) = (Look::load(&home), std::env::current_exe()?);
    gpui_kit::application().with_assets(Icons).run(move |cx| {
        cx.set_app_identity("kinwire", "Kinwire");
        init(look, cx);
        cx.set_menus(menus());
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        gpui_kit::open_window(window_options(cx), cx, move |window, cx| {
            let shell = cx.new(|cx| {
                let mut shell = Shell::new(Some(link), look, program, cx);
                shell.listen(received, window, cx);
                window.focus(&shell.focus, cx);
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
    let mut left = std::mem::take(&mut *finishing.lock().unwrap_or_else(|e| e.into_inner()));
    let _ = tokio::time::timeout(Duration::from_secs(15), async { while left.join_next().await.is_some() {} }).await;
    Ok(())
}
