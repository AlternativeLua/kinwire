//! Automations: sessions that begin by themselves, at times or when something happens. They run in this window, so it has to be open.

use super::chat_view::column;
use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Mark, Tipped as _};
use super::plan::{self, Automation, When};
use super::settings::at_end;
use super::talk::store;
use super::talk::{Item, Mode, Options, Talk, Thread, Words, git, hub};
use super::{Front, Place, Shell, reach, signs, start, theme};
use crate::providers::{self, Login};
use crate::wire::{new_id, now};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Selectable as _, Sizable as _,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        switch::Switch,
    },
    div, px,
};
use jiff::tz::TimeZone;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How often one looks for new commits and for issues, where an automation waits for them.
const COMMITS: Duration = Duration::from_secs(60);
const ISSUES: Duration = Duration::from_secs(300);
/// What one can choose for how often.
const EVERY: [u32; 8] = [15, 30, 60, 120, 240, 360, 720, 1440];

/// The automations there are, and what is known around them.
#[derive(Default)]
pub struct Plans {
    pub all: Vec<Automation>,
    /// Held by the one window that runs them, as two would do everything twice.
    runs: Option<std::fs::File>,
    tried: Option<Instant>,
    commits: Option<Instant>,
    issues: Option<Instant>,
}

impl Plans {
    pub fn new(all: Vec<Automation>) -> Self {
        Self { all, ..Self::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    At,
    Every,
    Once,
    Commits,
    Assigned,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::At, Kind::Every, Kind::Once, Kind::Commits, Kind::Assigned];

    fn name(self) -> &'static str {
        match self {
            Kind::At => "On days at a time",
            Kind::Every => "Again and again",
            Kind::Once => "Once",
            Kind::Commits => "When there are new commits",
            Kind::Assigned => "When an issue is assigned to you",
        }
    }
}

/// One that is being made or changed.
pub struct Editing {
    /// The one there is already.
    of: Option<String>,
    name: Entity<InputState>,
    text: Entity<TextareaState>,
    time: Entity<InputState>,
    moment: Entity<InputState>,
    kind: Kind,
    days: u8,
    minutes: u32,
    folder: Option<PathBuf>,
    login: Option<String>,
    options: Options,
    worktree: bool,
    plugged: bool,
    problem: String,
}

impl Editing {
    pub fn is_new(&self) -> bool {
        self.of.is_none()
    }
}

#[cfg(feature = "gui-preview")]
impl Editing {
    pub fn state(&self) -> String {
        format!("automation {:?}, {:?}, {:?}", self.of, self.kind, self.problem)
    }
}

/// What a choice in a menu does to it.
type Change = Rc<dyn Fn(&mut Editing)>;
/// Its words, its icon, whether it is the one that counts now, and what it does.
type Choice = (String, IconName, bool, Change);

/// What the agent is told besides its task.
fn brief(name: &str, about: &str) -> String {
    format!(
        "\n\n[From Kinwire] This run of “{name}” began by itself{about}, so your user may not be there. Do what you can without them, \
         leave out what needs them and say so, and end with a short summary of what you found and did."
    )
}

impl Shell {
    fn zone() -> TimeZone {
        TimeZone::system()
    }

    fn keep_plans(&mut self) {
        if let Err(error) = self.chats.store.set_automations(&self.chats.plans.all) {
            self.say(false, format!("The automations were not kept: {error:#}"));
        }
    }

    pub(super) fn open_plans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.turn_to(&Place::Plans);
        self.place = Place::Plans;
        self.front = None;
        self.brain.layers.clear();
        self.focus_back(window, cx);
        cx.notify();
    }

    /// The session of its last run, if that still goes on or waits for the person.
    fn goes_on(&self, automation: &Automation) -> Option<&Talk> {
        let last = automation.runs.first()?;
        self.chats.talk(&last.talk).filter(|t| t.runs() || !t.asks.is_empty())
    }

    /// Whether this is a laptop that runs on its battery.
    fn on_battery(&self) -> bool {
        let own = self.brain.data.as_ref().map(|d| d.device.clone()).unwrap_or_default();
        self.machines.iter().find(|(name, _)| *name == own).and_then(|(_, m)| m.battery).is_some_and(|b| !b.plugged)
    }

    /// Begins every automation whose time has come. Called all the time, so it has to cost nothing when there is none.
    pub(super) fn run_plans(&mut self, cx: &mut Context<Self>) {
        if !self.chats.plans.all.iter().any(|a| a.on) || !self.may_run_plans() {
            return;
        }
        let (now, tz, battery) = (now(), Self::zone(), self.on_battery());
        let due =
            self.chats.plans.all.iter().filter(|a| a.is_due(now, &tz) && !(a.plugged && battery) && self.goes_on(a).is_none());
        for id in due.map(|a| a.id.clone()).collect::<Vec<_>>() {
            self.run_plan(&id, "", cx);
        }
        self.look_for_events(cx);
    }

    /// Only one window of this person does it. Another one takes over once that is closed.
    fn may_run_plans(&mut self) -> bool {
        let plans = &mut self.chats.plans;
        if plans.runs.is_none() && plans.tried.is_none_or(|at| at.elapsed() > Duration::from_secs(20)) {
            plans.tried = Some(Instant::now());
            plans.runs = self.chats.store.lock_automations();
        }
        self.chats.plans.runs.is_some()
    }

    fn look_for_events(&mut self, cx: &mut Context<Self>) {
        let old = |at: Option<Instant>, every: Duration| at.is_none_or(|at| at.elapsed() > every);
        let plans = &mut self.chats.plans;
        let (commits, issues) = (old(plans.commits, COMMITS), old(plans.issues, ISSUES));
        let wanted: Vec<(String, PathBuf, bool)> = (plans.all.iter())
            .filter(|a| a.on && (commits && a.when == When::Commits || issues && a.when == When::Assigned))
            .map(|a| (a.id.clone(), a.folder.clone(), a.when == When::Commits))
            .collect();
        if commits {
            plans.commits = Some(Instant::now());
        }
        if issues {
            plans.issues = Some(Instant::now());
        }
        if wanted.is_empty() {
            return;
        }
        let path = self.path.clone();
        let found = cx.background_spawn(async move {
            let look = |(id, folder, commits): (String, PathBuf, bool)| {
                let found = match commits {
                    true => git::git(&folder, &["rev-parse", "HEAD"]).map(|head| vec![head]),
                    false => hub::assigned(&folder, path.as_deref()),
                };
                // Without an answer, nothing is new.
                Some((id, found.ok()?))
            };
            wanted.into_iter().filter_map(look).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            reach(&this, cx, |this, _, cx| this.heard_events(found, cx)).await;
        })
        .detach();
    }

    pub(super) fn heard_events(&mut self, found: Vec<(String, Vec<String>)>, cx: &mut Context<Self>) {
        let battery = self.on_battery();
        for (id, now) in found {
            let busy = self.chats.plans.all.iter().find(|a| a.id == id).is_some_and(|a| self.goes_on(a).is_some());
            let Some(a) = self.chats.plans.all.iter_mut().find(|a| a.id == id) else { continue };
            // It stays new until something can be done about it.
            if (busy || a.plugged && battery) && a.seen.is_some() {
                continue;
            }
            let (before, new) = (a.seen.clone(), a.news(now));
            if a.seen != before {
                let about = match a.when {
                    When::Assigned => format!(" as these issues were assigned to your user: {}", new.join(", ")),
                    _ => " as the project has new commits".into(),
                };
                self.keep_plans();
                if !new.is_empty() {
                    self.run_plan(&id, &about, cx);
                }
            }
        }
    }

    /// Begins it now, whatever its time.
    fn run_plan(&mut self, id: &str, about: &str, cx: &mut Context<Self>) {
        let Some(a) = self.chats.plans.all.iter().find(|a| a.id == id).cloned() else { return };
        let talk = new_id("t");
        if let Some(a) = self.chats.plans.all.iter_mut().find(|a| a.id == id) {
            a.begun(now(), &talk);
        }
        self.keep_plans();
        cx.notify();
        let chosen = a.login.as_ref().and_then(|login| providers::parse(login).ok());
        if !a.folder.is_dir() || a.login.is_some() && chosen.is_none() {
            let why = if a.folder.is_dir() { "Its agent is not there any more" } else { "Its project is not there any more" };
            return self.tell_person_of(super::notices::Kind::Done, &a.name, why, Some(Place::Plans), true, cx);
        }
        // Those before it have been read, or nobody wanted to. They are kept, out of the way.
        for old in a.runs.iter().map(|r| r.talk.clone()) {
            let over = self.chats.talk(&old).is_some_and(|t| {
                !t.runs()
                    && t.asks.is_empty()
                    && !t.thread.settled
                    && !t.thread.favourite
                    && !self.shows(&Place::Talk(old.clone()))
            });
            if over {
                self.settle_talk(&old, cx);
            }
        }
        let (fixed, login) = (chosen.is_some(), chosen.unwrap_or_else(|| self.login_of(Some(&a.folder))));
        let options = Options { mode: a.mode(&Mode::of(login.provider)), ..a.options.clone() };
        let thread = Thread {
            id: talk,
            folder: a.folder.clone(),
            login: login.key(),
            options,
            fixed,
            automation: Some(a.id.clone()),
            ..Thread::default()
        };
        let text = format!("{}{}", a.text, brief(&a.name, about));
        if !a.worktree {
            return self.plan_begun(thread, &a.name, &text, !fixed, cx);
        }
        let name: String = crate::guard::slug(&a.name).chars().take(24).collect();
        let (name, folder) = (format!("{}-{}", name.trim_end_matches('-'), &thread.id[2..8]), a.folder.clone());
        let made = cx.background_spawn(async move { store::worktree(&folder, &name) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            reach(&this, cx, |this, _, cx| match made {
                Ok(tree) => this.plan_begun(Thread { worktree: Some(tree), ..thread }, &a.name, &text, !fixed, cx),
                Err(error) => {
                    let why = format!("Its worktree could not be made: {error:#}");
                    this.tell_person_of(super::notices::Kind::Done, &a.name, &why, Some(Place::Plans), true, cx);
                }
            })
            .await;
        })
        .detach();
    }

    fn plan_begun(&mut self, thread: Thread, name: &str, text: &str, ask: bool, cx: &mut Context<Self>) {
        let id = thread.id.clone();
        self.chats.talks.push(Talk { thread, ..Talk::default() });
        self.deliver_first(&id, &Words::from(text), ask, cx);
        if let Some(talk) = self.chats.talk_mut(&id) {
            talk.thread.title = name.into();
            talk.thread.items.push(Item::Note { text: "Begun by an automation".into(), bad: false });
        }
        self.save(&id);
        cx.notify();
    }

    /// What its own run committed is nothing new for it.
    pub(super) fn plan_ended(&mut self, talk: &str) {
        let id = self.chats.talk(talk).and_then(|t| t.thread.automation.clone());
        let plans = self.chats.plans.all.iter_mut().filter(|a| Some(&a.id) == id.as_ref() && a.when == When::Commits);
        if plans.map(|a| a.seen = None).count() > 0 {
            self.keep_plans();
        }
    }

    fn turn_plan(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(a) = self.chats.plans.all.iter_mut().find(|a| a.id == id) {
            // Nothing from before counts, neither times nor what happened.
            (a.on, a.since, a.seen) = (on, now(), None);
        }
        self.keep_plans();
        cx.notify();
    }

    pub(super) fn edit_plan(&mut self, of: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let (known, tz) = (self.chats.plans.all.iter().find(|a| Some(a.id.as_str()) == of).cloned(), Self::zone());
        let usual = When::At { hour: 9, minute: 0, days: plan::WORKDAYS };
        let when = known.as_ref().map_or(usual, |a| a.when.clone());
        let (hour, minute, days) =
            if let When::At { hour, minute, days } = when { (hour, minute, days) } else { (9, 0, plan::WORKDAYS) };
        let moment = if let When::Once { at } = when { at } else { now() + 3_600_000 };
        let minutes = if let When::Every { minutes } = when { minutes } else { 60 };
        let kind = match when {
            When::At { .. } => Kind::At,
            When::Every { .. } => Kind::Every,
            When::Once { .. } => Kind::Once,
            When::Commits => Kind::Commits,
            When::Assigned => Kind::Assigned,
        };
        let field = |value: String, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value));
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_plan(window, cx);
                }
            })
            .detach();
            field
        };
        let name = field(known.as_ref().map(|a| a.name.clone()).unwrap_or_default(), "Morning look at the project", window, cx);
        let time = field(format!("{hour:02}:{minute:02}"), "09:00", window, cx);
        let moment = field(plan::moment_words(moment, &tz), "2027-01-31 09:00", window, cx);
        let words = known.as_ref().map(|a| a.text.clone()).unwrap_or_default();
        let text = cx.new(|cx| {
            let text = TextareaState::new(window, cx).auto_grow(4, 10);
            text.placeholder("What should the agent do? It knows nothing of other sessions.").default_value(words)
        });
        name.update(cx, |name, cx| name.focus(window, cx));
        let folder = known.as_ref().map(|a| a.folder.clone()).or_else(|| self.chats.draft.folder.clone());
        let folder = folder.or_else(|| self.rooms().first().map(|(_, path)| path.clone()));
        self.front = Some(Front::Plan(Editing {
            of: known.as_ref().map(|a| a.id.clone()),
            name,
            text,
            time,
            moment,
            kind,
            days,
            minutes,
            folder,
            login: known.as_ref().and_then(|a| a.login.clone()),
            options: known.as_ref().map(|a| a.options.clone()).unwrap_or_default(),
            worktree: known.as_ref().is_some_and(|a| a.worktree),
            plugged: known.as_ref().is_some_and(|a| a.plugged),
            problem: String::new(),
        }));
        self.look_for_logins(cx);
        cx.notify();
    }

    /// What was entered, or what is missing.
    fn read_plan(&self, editing: &Editing, cx: &Context<Self>) -> Result<Automation, &'static str> {
        let value = |field: &Entity<InputState>| field.read(cx).value().trim().to_string();
        let text = editing.text.read(cx).value().trim().to_string();
        let name = value(&editing.name);
        let name = if name.is_empty() { super::talk::title_of(&text) } else { name };
        let tz = Self::zone();
        if text.is_empty() {
            return Err("Say what the agent should do");
        }
        let when = match editing.kind {
            Kind::At => {
                let (hour, minute) = plan::time_in(&value(&editing.time)).ok_or("Write the time as 09:00")?;
                if editing.days == 0 {
                    return Err("Choose at least one day");
                }
                When::At { hour, minute, days: editing.days }
            }
            Kind::Every => When::Every { minutes: editing.minutes },
            Kind::Once => {
                let at = plan::moment_in(&value(&editing.moment), &tz).ok_or("Write the day and the time as 2027-01-31 09:00")?;
                if at <= now() {
                    return Err("That time is over");
                }
                When::Once { at }
            }
            Kind::Commits => When::Commits,
            Kind::Assigned => When::Assigned,
        };
        let folder = editing.folder.clone().ok_or("Choose a project")?;
        let known = self.chats.plans.all.iter().find(|a| Some(&a.id) == editing.of.as_ref());
        // Whoever only changes the words does not lose its turn.
        let same = known.filter(|a| a.when == when && a.folder == folder);
        Ok(Automation {
            id: known.map_or_else(|| new_id("a"), |a| a.id.clone()),
            on: known.is_none_or(|a| a.on) || editing.kind == Kind::Once,
            since: same.map_or_else(now, |a| a.since),
            seen: same.and_then(|a| a.seen.clone()),
            runs: known.map(|a| a.runs.clone()).unwrap_or_default(),
            login: editing.login.clone(),
            options: editing.options.clone(),
            worktree: editing.worktree,
            plugged: editing.plugged,
            name,
            text,
            when,
            folder,
        })
    }

    fn save_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Plan(editing)) = &self.front else { return };
        match self.read_plan(editing, cx) {
            Ok(plan) => {
                match self.chats.plans.all.iter_mut().find(|a| a.id == plan.id) {
                    Some(known) => *known = plan,
                    None => self.chats.plans.all.push(plan),
                }
                self.keep_plans();
                self.open_plans(window, cx);
            }
            Err(why) => {
                if let Some(Front::Plan(editing)) = &mut self.front {
                    editing.problem = why.into();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn delete_plan(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.chats.plans.all.retain(|a| a.id != id);
        self.keep_plans();
        self.say(true, "It is deleted. The sessions it began stay".into());
        self.open_plans(window, cx);
    }

    fn change_plan(&mut self, change: impl FnOnce(&mut Editing), cx: &mut Context<Self>) {
        if let Some(Front::Plan(editing)) = &mut self.front {
            change(editing);
            editing.problem.clear();
        }
        cx.notify();
    }

    pub(super) fn plans_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let new = |id: &'static str, cx: &mut Context<Self>| {
            let button = parts::text_button(id, "New automation").icon(IconName::Plus);
            button.on_click(cx.listener(|this, _, window, cx| this.edit_plan(None, window, cx)))
        };
        let mut actions = vec![new("new-plan", cx).into_any_element()];
        actions.extend(self.side_buttons(cx));
        let head = parts::header("Automations", actions);
        let page = div().id("plans").flex().flex_col().flex_1().min_h_0().child(head);
        if self.chats.plans.all.is_empty() {
            let words = "An automation begins a session by itself: every morning, every few hours, or when something happens in a project.";
            let empty = parts::empty(IconName::CalendarClock, words, Some(new("first-plan", cx)));
            return page.child(empty).test_support().into_any_element();
        }
        let lines: Vec<AnyElement> = self.chats.plans.all.iter().map(|a| self.plan_line(a, cx)).collect();
        let others = self.chats.plans.runs.is_none() && self.chats.plans.tried.is_some();
        let note = match others {
            true => "Another window of Kinwire runs them right now.",
            false => "They run while this window is open. What was missed runs once when you open it again.",
        };
        let note = parts::muted(note).text_size(theme::letters(12.0)).pt_4();
        let list = div().id("plan-list").flex_1().min_h_0().overflow_y_scroll().pt_1().pb_8();
        page.child(list.child(column(div().flex().flex_col().children(lines).child(note)))).test_support().into_any_element()
    }

    fn plan_line(&self, a: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let (tz, id) = (Self::zone(), |what: &str| SharedString::from(format!("{what}-{}", a.id)));
        let next = a.next(&tz).map(|at| plan::day_words(at, now(), &tz));
        let last = a.runs.first().and_then(|run| Some((run, self.chats.talk(&run.talk)?)));
        let (sign, word) = match &last {
            _ if !a.on && self.goes_on(a).is_none() => (Mark::Empty, "Off".to_string()),
            Some((_, talk)) if !talk.asks.is_empty() => (Mark::Waits, "Needs you".into()),
            Some((_, talk)) if talk.runs() => (Mark::Works, "Runs now".into()),
            _ if a.plugged && self.on_battery() => (Mark::Waits, "Waits for power".into()),
            _ => (Mark::Full, next.unwrap_or_else(|| "Waits for it".into())),
        };
        let about = format!("{}, in {}", a.when.words(&tz), self.project_of(&a.folder));
        let words = div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(a.name.clone()));
        let words = words.child(parts::muted(about).truncate().text_size(theme::letters(12.0)).line_height(theme::letters(17.0)));
        let show = last.map(|(run, talk)| {
            let (to, when) = (talk.thread.id.clone(), plan::day_words(run.at, now(), &tz));
            let button = parts::icon_button(id("plan-last"), IconName::MessageCircle, "Its last run")
                .tooltip(format!("Its last run: {when}"));
            button.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.go_to_talk(&to, window, cx);
            }))
        });
        let (now_id, turn, edit) = (a.id.clone(), a.id.clone(), a.id.clone());
        let busy = self.goes_on(a).is_some();
        let run = parts::icon_button(id("plan-now"), IconName::Play, "Run it now");
        let run = gpui_kit::component::Disableable::disabled(run, busy).on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.run_plan(&now_id, "", cx);
        }));
        let switch = Switch::new(id("plan-on")).small().checked(a.on).accessibility_label(a.name.clone());
        let switch = switch.on_click(cx.listener(move |this, on: &bool, _, cx| {
            cx.stop_propagation();
            this.turn_plan(&turn, *on, cx);
        }));
        let icon = if matches!(a.when, When::Commits | When::Assigned) { IconName::Zap } else { IconName::CalendarClock };
        parts::row(id("plan"), false)
            .py_2()
            .child(parts::lead(parts::icon(icon)).h(px(20.0)).self_start())
            .child(words)
            .child(parts::state(sign, word).flex_none())
            .child(div().flex().flex_none().items_center().gap_1().children(show).child(run))
            .child(div().flex_none().child(switch))
            .tipped(a.text.chars().take(400).collect::<String>())
            .on_click(cx.listener(move |this, _, window, cx| this.edit_plan(Some(&edit), window, cx)))
            .test_support()
            .into_any_element()
    }

    pub(super) fn plan_dialog(&self, e: &Editing, cx: &mut Context<Self>) -> Div {
        let label = |text: &'static str| parts::muted(text).text_size(theme::letters(12.0)).pt_4().pb_1();
        // A setting of it: what it is, and a menu at the right.
        let line = |name: &'static str, icon: IconName, value: AnyElement| {
            let line = div().flex().items_center().gap_2().min_h(px(34.0)).child(parts::lead(small_icon(icon)));
            line.child(div().flex_1().child(name)).child(value)
        };
        let this = cx.weak_entity();
        let menu = |id: &'static str, now: String, items: Vec<Choice>| {
            let this = this.clone();
            let button = parts::text_button(id, now).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                items.iter().fold(menu, |menu, (name, icon, on, does)| {
                    let (this, does) = (this.clone(), does.clone());
                    menu.item(PopupMenuItem::new(name.clone()).icon(*icon).checked(*on).on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.change_plan(|e| does(e), cx));
                    }))
                })
            });
            at_end(button).into_any_element()
        };
        let kinds = Kind::ALL.map(|kind| {
            let icon = if matches!(kind, Kind::Commits | Kind::Assigned) { IconName::Zap } else { IconName::CalendarClock };
            let does: Change = Rc::new(move |e| e.kind = kind);
            (kind.name().to_string(), icon, e.kind == kind, does)
        });
        let when = line("When", IconName::CalendarClock, menu("plan-kind", e.kind.name().into(), kinds.into()));
        let more = match e.kind {
            Kind::At => {
                let days = plan::DAYS.iter().enumerate().map(|(n, day)| {
                    let button = parts::text_button(("plan-day", n), *day).selected(e.days & 1 << n != 0);
                    button.on_click(cx.listener(move |this, _, _, cx| this.change_plan(|e| e.days ^= 1 << n, cx)))
                });
                let days: Vec<_> = days.collect();
                let time = div().w(px(84.0)).child(Input::new(&e.time).id("plan-time").aria_label("Time").small());
                let days = div().flex().flex_1().gap(px(2.0)).ml(px(24.0 - parts::INSET)).children(days);
                Some(div().flex().items_center().pt_1().pb_2().child(days).child(time))
            }
            Kind::Every => {
                let items = EVERY.map(|minutes| {
                    let does: Change = Rc::new(move |e| e.minutes = minutes);
                    (When::Every { minutes }.words(&Self::zone()), IconName::Repeat, e.minutes == minutes, does)
                });
                let now = When::Every { minutes: e.minutes }.words(&Self::zone());
                Some(line("How often", IconName::Repeat, menu("plan-every", now, items.into())))
            }
            Kind::Once => {
                let field = Input::new(&e.moment).id("plan-moment").aria_label("Day and time").small();
                Some(line("Day and time", IconName::CalendarDays, div().w(px(168.0)).child(field).into_any_element()))
            }
            Kind::Commits => {
                Some(parts::muted("On the branch that is open in the project, also those you make yourself.").pl_6().pb_2())
            }
            Kind::Assigned => {
                Some(parts::muted("GitHub is asked every five minutes, for the repository of the project.").pl_6().pb_2())
            }
        };
        let folders = self.rooms().into_iter().map(|(name, path)| {
            let (on, path) = (e.folder.as_ref() == Some(&path), path);
            let does: Change = Rc::new(move |e| e.folder = Some(path.clone()));
            (name, IconName::Folder, on, does)
        });
        let folder = e.folder.as_deref().map_or("Choose one".into(), |f| self.project_of(f));
        let project = line("Project", IconName::Folder, menu("plan-project", folder, folders.collect()));
        let login = e.login.as_ref().and_then(|l| providers::parse(l).ok());
        let usual: Change = Rc::new(|e| e.login = None);
        let mut agents = vec![("What the project uses".to_string(), IconName::Folder, e.login.is_none(), usual)];
        let known = self
            .chats
            .logins
            .iter()
            .flatten()
            .filter(|l| start::converses(l) && (!l.provider.is_local() || !l.account.is_empty()));
        agents.extend(known.map(|l| {
            let (key, on) = (l.key(), e.login.as_ref() == Some(&l.key()));
            let does: Change = Rc::new(move |e| e.login = Some(key.clone()));
            (l.name(), IconName::Bot, on, does)
        }));
        let name = login.as_ref().map_or("What the project uses".into(), Login::name);
        let agent = line("Agent", IconName::Bot, menu("plan-agent", name, agents));
        let used = login.or_else(|| e.folder.as_deref().map(|f| self.login_of(Some(f))));
        let modes = used.map_or_else(|| Mode::ALL.to_vec(), |l| Mode::of(l.provider));
        let modes: Vec<Mode> = modes.into_iter().filter(|m| *m != Mode::Full).collect();
        let mode = if modes.contains(&e.options.mode) { e.options.mode } else { modes.first().copied().unwrap_or_default() };
        let items = modes.into_iter().map(|one| {
            let does: Change = Rc::new(move |e| e.options.mode = one);
            (format!("{}: {}", one.name(), one.about()), signs::of_mode(one), one == mode, does)
        });
        let may = line("Without asking you", IconName::Hand, menu("plan-mode", mode.name().into(), items.collect()));
        let switch = |id: &'static str, name: &'static str, on: bool, set: fn(&mut Editing, bool), cx: &mut Context<Self>| {
            let switch = Switch::new(id).small().checked(on).accessibility_label(name);
            switch.on_click(cx.listener(move |this, on: &bool, _, cx| this.change_plan(|e| set(e, *on), cx))).into_any_element()
        };
        let tree = switch("plan-tree", "In a worktree of its own", e.worktree, |e, on| e.worktree = on, cx);
        let plugged = switch("plan-plugged", "Only while plugged in", e.plugged, |e, on| e.plugged = on, cx);
        let problem = (!e.problem.is_empty()).then(|| {
            let line = div().flex().items_start().gap_2().pt_3().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
            line.child(div().flex_1().min_w_0().child(e.problem.clone()))
        });
        let delete = e.of.as_ref().map(|id| {
            let name = self.chats.plans.all.iter().find(|a| a.id == *id).map_or("it".into(), |a| a.name.clone());
            let gone = super::tools::Gone::Plan(id.clone(), name);
            let button = parts::text_button("plan-delete", "Delete…").icon(IconName::Trash);
            div().ml(px(-parts::INSET)).child(button.on_click(cx.listener(move |this, _, window, cx| {
                this.front = Some(Front::Drop(gone.clone()));
                window.focus(&this.focus, cx);
                cx.notify();
            })))
        });
        let save = parts::primary_button("plan-save", if e.of.is_some() { "Save" } else { "Create" });
        let save = save.on_click(cx.listener(|this, _, window, cx| this.save_plan(window, cx)));
        let area = div().rounded(theme::corner(8.0)).bg(theme::raised()).border_1().border_color(theme::line()).px_1().py_1();
        let area = area.child(Textarea::new(&e.text).appearance(false).aria_label("What to do"));
        div()
            .flex()
            .flex_col()
            .child(parts::muted("Name").text_size(theme::letters(12.0)).pb_1())
            .child(Input::new(&e.name).id("plan-name").aria_label("Name"))
            .child(label("What to do"))
            .child(area.id("plan-text").test_support())
            .child(div().pt_3())
            .child(when)
            .children(more)
            .child(project)
            .child(agent)
            .child(may)
            .child(line("In a worktree of its own", IconName::GitBranch, tree))
            .child(line("Only while plugged in", IconName::Plug, plugged))
            .children(problem)
            .child(div().flex().items_center().pt_6().children(delete).child(div().flex_1()).child(save))
    }

    /// How many of them are on, for the sidebar.
    pub(super) fn plans_on(&self) -> Option<String> {
        let on = self.chats.plans.all.iter().filter(|a| a.on).count();
        (on > 0).then(|| on.to_string())
    }

    #[cfg(feature = "gui-preview")]
    pub(super) fn plans_state(&self) -> String {
        let one = |a: &Automation| format!("{:?} on: {}, {:?}, runs: {}", a.name, a.on, a.when, a.runs.len());
        super::pages::sentence(&self.chats.plans.all.iter().map(one).collect::<Vec<_>>().join("; "))
    }

    /// As if it was this long ago that each of them was made.
    #[cfg(feature = "gui-preview")]
    pub(super) fn plans_later(&mut self, minutes: i64, cx: &mut Context<Self>) {
        self.chats.plans.all.iter_mut().for_each(|a| a.since -= minutes * 60_000);
        self.run_plans(cx);
    }
}
