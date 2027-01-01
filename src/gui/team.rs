//! Several computers on one piece of work: which one leads, what each of the others does, and the sessions that begin for it.

use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Mark, Tipped as _};
use super::talk::{Item, Mode, Options, Talk, Team, Thread, Words, title_of};
use super::{Front, Place, Shell, signs, theme};
use crate::ipc::{self, Request};
use crate::jobs::{Helper, JobView};
use crate::node::Caller;
use crate::tui::{Act, view};
use crate::wire::{Level, new_id};
use anyhow::Result;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Sizable as _,
        input::{Input, InputState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

/// Parts that are often given to a computer, for whoever does not want to write one.
const PARTS: [(&str, IconName); 4] = [
    ("Test what is done", IconName::FlaskConical),
    ("Build it on its system", IconName::Hammer),
    ("Review the changes", IconName::Eye),
    ("Look things up", IconName::Search),
];

/// The dialog in which a person says who does what.
pub struct Setup {
    room: String,
    lead: String,
    idle: bool,
    /// Each computer, whether it takes part, and what it does.
    lines: Vec<(String, bool, Entity<InputState>)>,
}

impl Team {
    /// Only this computer, as it always was.
    pub fn is_alone(&self) -> bool {
        *self == Self::default()
    }

    /// In a few words, for the conversation.
    fn words(&self) -> String {
        let lead = if self.lead.is_empty() { "This computer leads".to_string() } else { format!("{} leads", self.lead) };
        let parts = self.parts.iter().map(|(name, part)| match part.is_empty() {
            true => format!("{name} does what the lead decides"),
            false => format!("{name}: {part}"),
        });
        let idle = self.idle.then(|| "Idle computers join by themselves".to_string());
        std::iter::once(lead).chain(parts).chain(idle).collect::<Vec<_>>().join(". ")
    }
}

const FROM: &str = "[From Kinwire, about the computers that work on this]";
const HOW: &str = "Give a computer work with the kinwire `hand_out` tool. The session that begins there knows only what you write, so push \
    your work first, name the branch, and say what the result should be. You are told when it is done. If this session does not have \
    that tool, tell your user that Kinwire’s plugin has to be updated on this computer.";

/// What the agent that leads is told. `others` are the computers it can give work to.
fn brief(team: &Team, others: &[Helper], room: &str) -> String {
    let mut lines = vec![format!("{FROM}\nYou lead this work. You decide how it is split, and you put the parts together.")];
    for (name, part) in &team.parts {
        let about = others.iter().find(|h| h.name == *name);
        let specs = about.map(|h| h.specs.as_str()).filter(|s| !s.is_empty()).map(|s| format!(" ({s})")).unwrap_or_default();
        let trouble = about.and_then(|h| h.trouble(room)).map(|t| format!(" Right now it {t}.")).unwrap_or_default();
        lines.push(match part.is_empty() {
            true => format!("- {name}{specs}: you decide what it does, if anything.{trouble}"),
            false => format!("- {name}{specs}: your user wants it to do this: {part}.{trouble}"),
        });
    }
    if team.idle {
        lines.push(
            "- Other computers of your user join when they are idle, and ask you for something to do. `who` shows them.".into(),
        );
    }
    lines.push(HOW.into());
    lines.join("\n")
}

/// What an agent is told whose work another computer leads from now on.
fn handover(lead: &str) -> String {
    format!(
        "{FROM}\n{lead} leads this work from now on. Hand it over with the kinwire `hand_out` tool: what it is about, which branch to \
         get, what is done and what is open, and your own address, so that it can ask you. After that, follow its decisions, and go on \
         here only with what it gives you."
    )
}

fn joins(title: &str, lead: &str) -> String {
    format!(
        "This computer was idle, so it joins the work on “{title}”, which {lead} leads. Write to {lead} with the kinwire `send` tool \
         and ask what you can take on. Look at `tests` as well, as there may be checks for this computer. If there is nothing to do, \
         say so and stop."
    )
}

/// The first message of a session that another computer asked for.
fn asked_for(job: &JobView) -> String {
    let answer = match job.by.starts_with("human@") {
        true => String::new(),
        false => format!(
            "\n\nIf something is unclear, ask {} with the kinwire `send` tool. Your last words are passed on to it.",
            job.by
        ),
    };
    format!("{}{answer}", job.text)
}

fn state_of(job: &JobView) -> (Mark, String) {
    let (sign, word) = match job.state.as_str() {
        "waits" if job.to.is_empty() => (Mark::Waits, "Waits for an idle computer"),
        "waits" => (Mark::Waits, "On its way"),
        "taken" => (Mark::Works, "Begins"),
        "works" => (Mark::Works, "At work"),
        "done" => (Mark::Good, "Done"),
        "failed" => (Mark::Bad, "Did not work out"),
        _ => (Mark::Bad, "Not taken"),
    };
    (sign, word.into())
}

impl Shell {
    /// The room of what is open or begins next, where its computers can be chosen.
    fn team_room(&self) -> Option<String> {
        let folder = match &self.place {
            Place::New => self.chats.draft.folder.clone(),
            _ => self.open_talk().map(|t| t.thread.folder.clone()),
        };
        folder.and_then(|f| self.room_of(&f))
    }

    fn helpers(&self) -> &[Helper] {
        self.brain.data.as_ref().map(|d| d.helpers.as_slice()).unwrap_or_default()
    }

    fn team(&self) -> &Team {
        self.open_talk().map_or(&self.chats.draft.team, |t| &t.thread.team)
    }

    pub(super) fn choose_team(&mut self, change: impl FnOnce(&mut Team), cx: &mut Context<Self>) {
        match self.place.clone() {
            Place::New => {
                change(&mut self.chats.draft.team);
                self.keep_team();
            }
            Place::Talk(id) => {
                if let Some(talk) = self.chats.talk_mut(&id) {
                    change(&mut talk.thread.team);
                }
                self.save(&id);
            }
            _ => {}
        }
        cx.notify();
    }

    /// What was chosen for a room is there again for the next session in it.
    fn keep_team(&mut self) {
        let Some(room) = self.team_room() else { return };
        self.chats.rooms.entry(room).or_default().team = self.chats.draft.team.clone();
        self.keep_rooms();
    }

    pub(super) fn keep_rooms(&mut self) {
        if let Err(error) = self.chats.store.set_rooms(&self.chats.rooms) {
            self.say(false, format!("What you chose was not kept: {error:#}"));
        }
    }

    /// Which computer leads, at the bottom of a session. Only there where another one of the person's own could.
    pub(super) fn lead_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let room = self.team_room()?;
        let d = self.brain.data.as_ref().filter(|d| !d.helpers.is_empty())?;
        let (team, here) = (self.team().clone(), d.device.clone());
        let lead = if team.lead.is_empty() { here.clone() } else { team.lead.clone() };
        let others = team.parts.keys().filter(|name| **name != team.lead).count();
        let label = if others > 0 { format!("{lead} +{others}") } else { lead };
        let helpers: Vec<(String, String)> = d
            .helpers
            .iter()
            .map(|h| (h.name.clone(), h.trouble(&room).unwrap_or(if h.idle { "is idle" } else { "is ready" }).to_string()))
            .collect();
        let this = cx.weak_entity();
        let button = parts::text_button("lead", label).icon(IconName::Crown).tooltip("Which computer leads this work");
        Some(
            button
                .dropdown_menu(move |menu, _, _| {
                    let lead = |to: String| {
                        let this = this.clone();
                        move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                            let _ = this.update(cx, |this, cx| this.choose_team(|t| t.lead = to.clone(), cx));
                        }
                    };
                    let own = PopupMenuItem::new(format!("{here} leads (this computer)")).icon(IconName::Laptop);
                    let mut menu = menu.item(own.checked(team.lead.is_empty()).on_click(lead(String::new())));
                    for (name, stands) in &helpers {
                        let item =
                            PopupMenuItem::new(format!("{name} leads")).icon(IconName::Monitor).checked(team.lead == *name);
                        // Only the short form here, as the whole sentence stands in the dialog.
                        let short = stands.split([',', '.']).next().unwrap_or_default();
                        let item = if short.starts_with("is ") {
                            item
                        } else {
                            PopupMenuItem::new(format!("{name} {short}")).icon(IconName::Monitor).disabled(true)
                        };
                        menu = menu.item(item.on_click(lead(name.clone())));
                    }
                    let (setup, idle) = (this.clone(), this.clone());
                    menu.separator()
                        .item(
                            PopupMenuItem::new("Idle computers join by themselves")
                                .icon(IconName::Moon)
                                .checked(team.idle)
                                .on_click(move |_, _, cx| {
                                    let _ = idle.update(cx, |this, cx| this.choose_team(|t| t.idle = !t.idle, cx));
                                }),
                        )
                        .item(PopupMenuItem::new("Who does what…").icon(IconName::Users).on_click(move |_, window, cx| {
                            let _ = setup.update(cx, |this, cx| this.open_setup(window, cx));
                        }))
                })
                .into_any_element(),
        )
    }

    pub(super) fn open_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(room) = self.team_room() else {
            self.say(false, "Link this folder to a room first, so that your other computers have it as well".into());
            return cx.notify();
        };
        if self.helpers().is_empty() {
            self.say(false, "Add another computer of yours first, in the settings".into());
            return cx.notify();
        }
        let team = self.team().clone();
        let names: Vec<String> = self.helpers().iter().map(|h| h.name.clone()).collect();
        let lines = names.into_iter().map(|name| {
            let part = team.parts.get(&name).cloned();
            let (on, text) = (part.is_some(), part.unwrap_or_default());
            let line = cx.new(|cx| InputState::new(window, cx).placeholder("The lead decides").default_value(text));
            (name, on, line)
        });
        let lines = lines.collect();
        self.front = Some(Front::Team(Setup { room, lead: team.lead, idle: team.idle, lines }));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn setup_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Team(setup)) = self.front.take() else { return };
        let parts = setup.lines.iter().filter(|(name, on, _)| *on && *name != setup.lead);
        let parts = parts.map(|(name, _, line)| (name.clone(), line.read(cx).value().trim().replace('\n', " "))).collect();
        self.choose_team(|team| *team = Team { lead: setup.lead, idle: setup.idle, parts }, cx);
        self.focus_back(window, cx);
    }

    pub(super) fn setup_dialog(&self, setup: &Setup, cx: &mut Context<Self>) -> Div {
        let here = self.brain.data.as_ref().map_or(String::new(), |d| d.device.clone());
        let crown = |name: &str, leads: bool, cx: &mut Context<Self>| {
            let to = name.to_string();
            let id = SharedString::from(format!("lead-{}", if name.is_empty() { "here" } else { name }));
            let button = parts::text_button(id, if leads { "Leads" } else { "Let it lead" }).icon(IconName::Crown);
            let button = gpui_kit::component::Selectable::selected(button, leads);
            button.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Front::Team(setup)) = &mut this.front {
                    setup.lead = to.clone();
                }
                cx.notify();
            }))
        };
        let head = |icon: IconName, name: String, about: String| {
            let words = div().flex().flex_col().flex_1().min_w_0().child(name);
            let words = words.child(parts::muted(about).text_size(px(12.0)).line_height(px(17.0)));
            div().flex().items_center().gap_2().min_h(px(40.0)).child(parts::lead(parts::icon(icon))).child(words)
        };
        let own = self.machines.iter().find(|(name, _)| *name == here).map(|(_, m)| m.specs()).unwrap_or_default();
        let own = head(IconName::Laptop, format!("{here}, this computer"), own).child(crown("", setup.lead.is_empty(), cx));
        let others = setup.lines.iter().enumerate().map(|(n, (name, on, line))| {
            let helper = self.helpers().iter().find(|h| h.name == *name).cloned().unwrap_or_default();
            let about = match helper.trouble(&setup.room) {
                Some(trouble) => super::pages::sentence(trouble),
                None if helper.idle => format!("Idle. {}", helper.specs),
                None => helper.specs.clone(),
            };
            let leads = setup.lead == *name;
            let take = cx.listener(move |this, on: &bool, _: &mut Window, cx| {
                if let Some(Front::Team(setup)) = &mut this.front {
                    setup.lines[n].1 = *on;
                }
                cx.notify();
            });
            let id = SharedString::from(format!("takes-part-{name}"));
            let part = Switch::new(id).small().checked(*on).accessibility_label(format!("{name} takes part")).on_click(take);
            let top = head(IconName::Monitor, name.clone(), about).child(crown(name, leads, cx));
            let top = top.when(!leads, |top| top.child(part));
            let (this, to) = (cx.weak_entity(), line.clone());
            let often = parts::icon_button(SharedString::from(format!("often-{name}")), IconName::ChevronDown, "Often used");
            let often = often.dropdown_menu(move |menu, _, _| {
                PARTS.into_iter().fold(menu, |menu, (part, icon)| {
                    let (this, to) = (this.clone(), to.clone());
                    menu.item(PopupMenuItem::new(part).icon(icon).on_click(move |_, window, cx| {
                        to.update(cx, |line, cx| line.set_value(part, window, cx));
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }))
                })
            });
            let field = Input::new(line).id(SharedString::from(format!("part-{name}"))).aria_label(format!("What {name} does"));
            let field = div().pl(px(24.0)).pb_2().child(field.small().suffix(often));
            div().flex().flex_col().child(top).when(*on && !leads, |line| line.child(field))
        });
        let others: Vec<Div> = others.collect();
        let idle = Switch::new("idle-joins").small().checked(setup.idle).accessibility_label("Idle computers join");
        let idle = idle.on_click(cx.listener(|this, on: &bool, _: &mut Window, cx| {
            if let Some(Front::Team(setup)) = &mut this.front {
                setup.idle = *on;
            }
            cx.notify();
        }));
        let about =
            "While the lead is at work here, a computer that becomes idle begins a session and asks it for something to do.";
        let idle = head(IconName::Moon, "Idle computers join by themselves".into(), about.into()).child(idle);
        let done = parts::primary_button("team-done", "Use this")
            .on_click(cx.listener(|this, _, window, cx| this.setup_done(window, cx)));
        div().flex().flex_col().child(own).children(others).child(idle).child(div().flex().justify_end().pt_4().child(done))
    }

    /// What the agent is told beside the message, if something about the computers is new to it.
    pub(super) fn team_news(&mut self, id: &str, text: &str) -> Option<String> {
        // A command has to stand alone, so this waits for the next message.
        if text.starts_with('/') {
            return None;
        }
        let helpers = self.helpers().to_vec();
        let room = self.chats.talk(id).and_then(|t| self.room_of(&t.thread.folder))?;
        let talk = self.chats.talk_mut(id)?;
        if talk.thread.team == talk.thread.told {
            return None;
        }
        let team = talk.thread.team.clone();
        talk.thread.told = team.clone();
        talk.thread.items.push(Item::Note { text: team.words(), bad: false });
        Some(match (team.lead.is_empty(), team.is_alone()) {
            (false, _) => handover(&team.lead),
            (_, true) => format!("{FROM}\nOnly this computer works on this from now on, so hand out nothing more."),
            _ => brief(&team, &helpers, &room),
        })
    }

    /// Begins with another computer in the lead: the session starts there, and nothing runs here.
    pub(super) fn begin_there(&mut self, words: &Words, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let team = self.chats.draft.team.clone();
        let Some(room) = self.team_room().filter(|_| !team.lead.is_empty()) else { return false };
        if !words.images.is_empty() {
            self.say(false, "Pictures cannot go to another computer yet. Leave them out, or let this computer lead".into());
            return true;
        }
        // The one that leads gives nothing to itself.
        let parts = team.parts.iter().filter(|(name, _)| **name != team.lead).map(|(a, b)| (a.clone(), b.clone())).collect();
        let others = Team { lead: String::new(), parts, idle: team.idle };
        let text = format!("{}\n\n{}", words.text, brief(&others, self.helpers(), &room));
        self.hand_work(None, team.lead.clone(), text, room, window, cx);
        self.chats.draft.words = Words::default();
        self.empty_composer(window, cx);
        true
    }

    fn hand_work(
        &mut self,
        caller: Option<Caller>,
        to: String,
        text: String,
        room: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = Request::HandWork { caller, to: to.clone(), text, room: Some(room) };
        #[cfg(feature = "gui-preview")]
        if self.link.is_none() {
            let Request::HandWork { to, text, room, .. } = request else { return };
            let job = JobView {
                id: new_id("j"),
                room: room.unwrap_or_default(),
                text,
                to,
                state: "waits".into(),
                at: crate::wire::now(),
                ..JobView::default()
            };
            if let Some(mut d) = self.brain.data.clone() {
                d.jobs.insert(0, job.clone());
                let _ = self.brain.on(crate::tui::Event::Data(Ok(Box::new(d))));
            }
            return self.handed(Ok(job), cx);
        }
        let Some(home) = self.link.as_ref().map(|l| l.home.clone()) else { return };
        let work = async move { ipc::call::<JobView>(&home, &request).await };
        self.ask(work, |this, job: Result<JobView>, _, cx| this.handed(job, cx), window, cx);
    }

    fn handed(&mut self, job: Result<JobView>, cx: &mut Context<Self>) {
        match job {
            Ok(job) if job.to.is_empty() => self.say(true, "The first computer that is idle gets it".into()),
            Ok(job) => self.say(true, format!("{} gets it, and a session begins there", job.to)),
            Err(error) => self.say(false, super::pages::sentence(&format!("{error:#}"))),
        }
        self.fetch();
        cx.notify();
    }

    /// Asks whether another computer wants something done here. That also tells them that this window is open.
    pub(super) fn look_for_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let helps = self.brain.data.as_ref().is_some_and(|d| !matches!(d.settings.help.as_str(), "" | "off"));
        let waits = self.brain.data.iter().flat_map(|d| &d.jobs).any(|j| j.here && j.state == "waits");
        let Some(home) = self.link.as_ref().filter(|_| helps || waits).map(|l| l.home.clone()) else { return };
        let work = async move { ipc::call::<Vec<JobView>>(&home, &Request::TakeJobs).await };
        let then = |this: &mut Self, jobs: Result<Vec<JobView>>, _: &mut Window, cx: &mut Context<Self>| {
            jobs.into_iter().flatten().for_each(|job| this.begin_job(job, cx));
        };
        self.ask(work, then, window, cx);
    }

    /// A session for what another computer asked for. What it may do without asking is only chosen on this one.
    pub(super) fn begin_job(&mut self, job: JobView, cx: &mut Context<Self>) {
        let Some(folder) = self.rooms().into_iter().find(|(name, _)| *name == job.room).map(|(_, path)| path) else {
            return self.job_now(&job.id, "failed", "Its folder is not linked there any more", None);
        };
        let login = self.login_of(Some(&folder));
        if !super::start::converses(&login) {
            return self.job_now(&job.id, "failed", "The agent of that project only works in a terminal there", None);
        }
        let id = new_id("t");
        let (title, options) = (title_of(&job.text), Options { mode: self.look.help_mode, ..Options::default() });
        let thread =
            Thread { id: id.clone(), folder, login: login.key(), options, job: Some(job.id.clone()), ..Thread::default() };
        self.chats.talks.push(Talk { thread, ..Talk::default() });
        self.deliver_first(&id, &Words::from(asked_for(&job).as_str()), true, cx);
        if let Some(talk) = self.chats.talk_mut(&id) {
            talk.thread.title = title.clone();
            talk.thread.items.push(Item::Note { text: format!("Asked for by {}", job.by), bad: false });
        }
        self.save(&id);
        self.tell_person(super::notices::Kind::Work, &title, &format!("Begun here for {}", job.by), Some(Place::Talk(id)), cx);
        cx.notify();
    }

    pub(super) fn job_now(&mut self, id: &str, state: &str, note: &str, session: Option<String>) {
        if let Some(link) = &self.link {
            let request = Request::JobNow { id: id.into(), state: state.into(), note: note.into(), session };
            link.perform(Act::Call(request, String::new()), 0);
        }
    }

    /// Tells the computer that asked for this how it goes, whenever that changed.
    pub(super) fn report_job(&mut self, id: &str, ended: bool, asks: bool) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        let (Some(job), session) = (talk.thread.job.clone(), talk.thread.session.clone()) else { return };
        if !ended {
            let note = if asks { "It waits for an answer on that computer" } else { "" };
            return self.job_now(&job, "works", note, session);
        }
        let failed = talk.thread.items.iter().rev().take(2).any(|i| matches!(i, Item::Note { bad: true, .. }));
        let last = talk.thread.items.iter().rev().find_map(|i| match i {
            Item::Said { text } => Some(text.clone()),
            Item::Note { text, bad: true } => Some(text.clone()),
            _ => None,
        });
        // What is said there from now on is between that session and the person.
        talk.thread.job = None;
        self.save(id);
        self.job_now(&job, if failed { "failed" } else { "done" }, &last.unwrap_or_default(), session);
    }

    /// Lets computers that became idle join the sessions that want that, and gives the agents that lead their say.
    pub(super) fn gather(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.brain.data else { return };
        let (mut joining, mut leads) = (Vec::new(), Vec::new());
        for talk in self.chats.talks.iter().filter(|t| t.thread.team.lead.is_empty() && !t.thread.team.is_alone()) {
            let own = d.agents.iter().find(|a| a.session.is_some() && a.session == talk.thread.session);
            let Some(agent) = own else { continue };
            if agent.agent.level != Level::Lead && !talk.leads {
                leads.push((talk.thread.id.clone(), agent.agent.name.clone()));
            }
            let Some(room) = agent.agent.room.clone().filter(|_| talk.thread.team.idle && talk.runs()) else { continue };
            for h in d.helpers.iter().filter(|h| h.idle && h.trouble(&room).is_none() && !talk.joined.contains(&h.name)) {
                let busy = d.jobs.iter().any(|j| !j.here && j.to == h.name && !j.is_over());
                if !busy && !joining.iter().any(|(_, name, ..): &(String, String, String, String, Caller)| *name == h.name) {
                    let caller = Caller {
                        session: talk.thread.session.clone().unwrap_or_default(),
                        cwd: talk.thread.place().to_path_buf(),
                        ..Caller::default()
                    };
                    let text = joins(&talk.thread.title, &agent.address);
                    joining.push((talk.thread.id.clone(), h.name.clone(), text, room.clone(), caller));
                }
            }
        }
        for (id, name) in leads {
            if let Some(talk) = self.chats.talk_mut(&id) {
                talk.leads = true;
            }
            self.act(|_| vec![Act::SetLevel(name, Level::Lead)], window, cx);
        }
        for (id, name, text, room, caller) in joining {
            if let Some(talk) = self.chats.talk_mut(&id) {
                talk.joined.insert(name.clone());
                talk.thread.items.push(Item::Note { text: format!("{name} was idle and joins"), bad: false });
            }
            self.on_each_side(Self::draw_again);
            self.hand_work(Some(caller), name, text, room, window, cx);
        }
    }

    /// Tasks of a room that no agent in the lists stands for.
    pub(super) fn open_jobs(&self, room: &str) -> Vec<&JobView> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        let known = |j: &JobView| d.agents.iter().any(|a| a.address == j.agent);
        d.jobs.iter().filter(|j| j.room == room && !j.here && !j.is_over() && !known(j)).collect()
    }

    /// Opens the session that does a task, or what there is to say about it.
    pub(super) fn open_job(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.brain.data else { return };
        let Some(job) = d.jobs.iter().find(|j| j.id == id) else { return };
        if d.agents.iter().any(|a| a.address == job.agent) {
            let to = job.agent.clone();
            return self.go_to_agent(&to, window, cx);
        }
        self.front = Some(Front::Job(id.into()));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn job_line(&self, job: &JobView, cx: &mut Context<Self>) -> AnyElement {
        let (sign, word) = state_of(job);
        let to = if job.to.is_empty() { "Any idle computer".to_string() } else { job.to.clone() };
        let id = job.id.clone();
        parts::row(SharedString::from(format!("job-{}", job.id)), false)
            .child(parts::lead(small_icon(IconName::HandHelping)))
            .child(div().flex_none().child(if job.here { job.by.clone() } else { to }))
            .child(parts::muted(title_of(&job.text)).flex_1().min_w_0().truncate())
            .child(parts::state(sign, word).flex_none())
            .child(parts::muted(view::ago(job.at)).flex_none())
            .when(!job.note.is_empty(), |row| row.tipped(job.note.clone()))
            .on_click(cx.listener(move |this, _, window, cx| this.open_job(&id, window, cx)))
            .test_support()
            .into_any_element()
    }

    /// The title and the inside of the dialog about a task.
    pub(super) fn job_dialog(&self, id: &str, cx: &mut Context<Self>) -> (String, Div) {
        let job = self.brain.data.iter().flat_map(|d| &d.jobs).find(|j| j.id == id);
        let Some(job) = job else { return ("Task".into(), div().child(parts::muted("It is not there any more"))) };
        let (sign, word) = state_of(job);
        let to = if job.to.is_empty() { "whoever is idle first".to_string() } else { job.to.clone() };
        let waits =
            self.helpers().iter().find(|h| h.name == job.to).and_then(|h| h.trouble(&job.room)).filter(|_| !job.is_over());
        let note = Some(job.note.clone()).filter(|n| !n.is_empty()).or(waits.map(|w| format!("{} {w}", job.to)));
        let text = div().id("job-text").mt_3().max_h(px(280.0)).overflow_y_scroll();
        let text = text.child(super::chat_view::markdown("job-words", &job.text));
        let drop = (job.to.is_empty() || job.is_over()).then(|| {
            let (label, icon) = if job.is_over() { ("Forget it", IconName::Trash) } else { ("Take it back", IconName::Undo2) };
            let id = job.id.clone();
            parts::text_button("drop-job", label).icon(icon).on_click(cx.listener(move |this, _, window, cx| {
                let act = Act::Call(Request::DropJob { id: id.clone() }, "It is taken back".into());
                this.front = None;
                this.act(|_| vec![act], window, cx);
                this.focus_back(window, cx);
                cx.notify();
            }))
        });
        let body = div()
            .flex()
            .flex_col()
            .child(parts::state(sign, format!("{word}, {}", view::ago(job.at))))
            .children(note.map(|n| parts::muted(n).pt_1()))
            .child(text)
            .child(div().flex().justify_end().pt_4().children(drop));
        (format!("Task for {to}"), body)
    }

    /// What such sessions may do here without asking.
    pub(super) fn help_mode_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let (this, now) = (cx.weak_entity(), self.look.help_mode);
        let button = parts::text_button("help-mode", now.name()).icon(signs::of_mode(now)).dropdown_caret(true);
        let menu = button.dropdown_menu(move |menu, _, _| {
            // Nobody sits there to see what it does, so that is never without any limit.
            let modes = Mode::ALL.into_iter().filter(|m| *m != Mode::Full);
            modes.fold(menu, |menu, mode| {
                let this = this.clone();
                let item = PopupMenuItem::new(format!("{}: {}", mode.name(), mode.about())).icon(signs::of_mode(mode));
                menu.item(item.checked(mode == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.set_look(theme::Look { help_mode: mode, ..this.look }, cx));
                }))
            })
        });
        menu.into_any_element()
    }

    /// For the page of the next session: what it means that another computer leads.
    pub(super) fn lead_note(&self) -> Option<String> {
        let team = self.team();
        let helper = self.helpers().iter().find(|h| h.name == team.lead)?;
        let room = self.team_room()?;
        Some(match helper.trouble(&room) {
            Some(trouble) => format!("{} {trouble}", team.lead),
            None => format!("The session begins on {} and leads from there.", team.lead),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lead_is_told_who_does_what() {
        let parts = [("desk", "Test on Linux"), ("mini", "")].map(|(a, b)| (a.to_string(), b.to_string()));
        let team = Team { lead: String::new(), parts: parts.into(), idle: true };
        let desk = Helper {
            name: "desk".into(),
            online: true,
            helps: "asked".into(),
            open: false,
            specs: "16 cores".into(),
            rooms: vec!["game".into()],
            ..Helper::default()
        };
        let text = brief(&team, &[desk], "game");
        for wanted in [
            "You lead",
            "desk (16 cores): your user wants it to do this: Test on Linux.",
            "no Kinwire window open",
            "mini: you decide",
            "idle",
            "`hand_out`",
        ] {
            assert!(text.contains(wanted), "{wanted} is not in {text}");
        }
        assert_eq!(
            team.words(),
            "This computer leads. desk: Test on Linux. mini does what the lead decides. Idle computers join by themselves"
        );
        assert!(Team::default().is_alone() && !team.is_alone());
        let by = |by: &str| asked_for(&JobView { by: by.into(), text: "Run it".into(), ..JobView::default() });
        assert_eq!(by("human@laptop"), "Run it");
        assert!(by("api@laptop").contains("ask api@laptop"));
    }
}
