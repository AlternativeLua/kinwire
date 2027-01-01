//! Several agents on one piece of work, on this computer and on others: which one leads, what each of the others does, and the
//! sessions that begin for it.

use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Mark, Tipped as _};
use super::talk::{Item, Mode, Options, Talk, Team, Thread, Words, title_of};
use super::{Front, Place, Shell, signs, theme};
use crate::ipc::{self, Request};
use crate::jobs::{Helper, JobView};
use crate::node::Caller;
use crate::providers::{self, Login};
use crate::servers::Server;
use crate::tui::{Act, view};
use crate::wire::{Level, new_id};
use anyhow::Result;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Sizable as _,
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

/// Parts that are often given, for whoever does not want to write one: in the menu, and as it is told.
const PARTS: [(&str, &str, IconName); 4] = [
    ("Test", "Test what is done", IconName::FlaskConical),
    ("Build", "Build it", IconName::Hammer),
    ("Review", "Review the changes", IconName::Eye),
    ("Research", "Look things up", IconName::Search),
];
/// In the place of a part: it is left out of this, or the lead decides.
const OUT: &str = "-";
const FREE: &str = "+";
/// Behind the name of an agent on this computer. No computer can be called that.
const HERE: &str = "@here";

/// Someone who can take part: another agent on this computer, or another computer.
#[derive(Clone)]
struct Member {
    /// As `Team` names it.
    key: String,
    name: String,
    /// Without one, it is a computer.
    agent: Option<Login>,
    /// What there is to know about it.
    about: String,
    idle: bool,
    /// Why it can begin nothing now.
    trouble: Option<String>,
    /// The agents that can be chosen there.
    has: Vec<String>,
    /// The lead may use it without anyone saying so.
    usual: bool,
}

impl Member {
    fn of(h: &Helper, room: &str) -> Self {
        let trouble = h.trouble(room).map(String::from);
        let (name, about, has) = (h.name.clone(), h.specs.clone(), h.has.clone());
        Self { key: name.clone(), name, agent: None, about, idle: h.idle, trouble, has, usual: true }
    }

    fn here(login: Login, own: &Login) -> Self {
        let local = login.provider.is_local();
        // The same one again is another session with it.
        let name = if login.key() == own.key() { format!("Another {}", login.name()) } else { login.name() };
        // Another account of the same agent, or a small model on this computer, is nothing to use unasked.
        let usual = !local && login.provider != own.provider;
        let about = if local { "A model on this computer" } else { "On this computer" }.to_string();
        let key = format!("{}{HERE}", login.handle());
        Self { key, name, agent: Some(login), about, idle: false, trouble: None, has: Vec::new(), usual }
    }
}

/// The dialog in which a person gives each of them roles.
pub struct Setup {
    team: Team,
    /// For the name of a preset, once the person wants to keep this as one.
    keeps: Option<Entity<InputState>>,
    /// This computer with the agent of the session first, then the others.
    lines: Vec<Line>,
    /// Also those that nobody would use unasked.
    all: bool,
}

struct Line {
    member: Member,
    /// For a role in words, and whether that is shown.
    field: Entity<InputState>,
    own: bool,
}

/// What can be chosen in the menu. Parts are switched on and off, and the others are chosen instead.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    /// The lead decides.
    Auto,
    Lead,
    Part(&'static str),
    Own,
    Out,
}

/// The known parts in what someone does, and the rest in words.
fn roles(part: &str) -> (Vec<&'static str>, String) {
    if part == OUT || part == FREE {
        return Default::default();
    }
    let known = |text: &str| PARTS.iter().find(|(_, known, _)| *known == text).map(|(_, known, _)| *known);
    let (mut parts, mut own) = (Vec::new(), Vec::new());
    for text in part.split(", ").filter(|t| !t.is_empty()) {
        match known(text) {
            Some(known) => parts.push(known),
            None => own.push(text),
        }
    }
    (parts, own.join(", "))
}

/// Everything that is chosen for someone. `me` is the agent of the session, and `own` whether it has words of its own.
fn roles_of(team: &Team, member: &Member, me: bool, own: bool) -> Vec<Role> {
    let leads = if me { team.lead.is_empty() } else { team.lead == member.key };
    let parts = team.part(&member.key).map(|part| roles(part).0).unwrap_or_default();
    let all = leads.then_some(Role::Lead).into_iter().chain(parts.into_iter().map(Role::Part)).chain(own.then_some(Role::Own));
    let all: Vec<Role> = all.collect();
    match () {
        _ if !all.is_empty() => all,
        _ if team.is_out(member) => vec![Role::Out],
        _ => vec![Role::Auto],
    }
}

/// Gives one of them a role, or takes it away again. There is always exactly one that leads, and the first of them is the agent of
/// the session.
fn change_role(team: &mut Team, members: &[Member], n: usize, role: Role) -> Result<(), &'static str> {
    let Member { key, usual, .. } = members[n].clone();
    let led = if n == 0 { team.lead.is_empty() } else { team.lead == key };
    if role == Role::Lead && !led {
        team.lead = if n == 0 { String::new() } else { key.clone() };
        if team.parts.get(&key).is_some_and(|part| part == OUT) {
            team.parts.remove(&key);
        }
    } else if led && matches!(role, Role::Lead | Role::Auto | Role::Out) {
        // Another one has to: the one of the session, or the first that could.
        team.lead = match members.iter().skip(1).find(|m| m.trouble.is_none() && !team.is_out(m)) {
            _ if n > 0 => String::new(),
            Some(other) => other.key.clone(),
            None => return Err("One has to lead, and no other one can right now"),
        };
    }
    let (mut parts, own) = roles(team.parts.get(&key).map_or("", String::as_str));
    let next = match role {
        Role::Lead => return Ok(()),
        Role::Auto => String::new(),
        Role::Out => OUT.into(),
        Role::Own => joined(&parts, ""),
        Role::Part(part) => {
            match parts.iter().position(|p| *p == part) {
                Some(at) => drop(parts.remove(at)),
                None => parts.push(part),
            }
            joined(&parts, &own)
        }
    };
    // Without any role left, the lead decides again.
    match (next.is_empty(), usual) {
        (true, true) => drop(team.parts.remove(&key)),
        (true, false) => drop(team.parts.insert(key, FREE.into())),
        _ => drop(team.parts.insert(key, next)),
    }
    Ok(())
}

/// a, b and c.
fn listed<S: AsRef<str>>(all: &[S]) -> String {
    let all: Vec<&str> = all.iter().map(AsRef::as_ref).collect();
    match all.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn joined(parts: &[&str], own: &str) -> String {
    let parts = PARTS.iter().map(|(_, known, _)| *known).filter(|known| parts.contains(known));
    parts.chain(Some(own).filter(|o| !o.is_empty())).collect::<Vec<_>>().join(", ")
}

impl Team {
    fn is_out(&self, m: &Member) -> bool {
        self.parts.get(&m.key).map_or(!m.usual, |part| part == OUT)
    }

    /// What it was given to do, if anything.
    fn part(&self, key: &str) -> Option<&str> {
        self.parts.get(key).map(String::as_str).filter(|part| !matches!(*part, "" | OUT | FREE))
    }

    fn given<'a>(&'a self, members: &'a [Member]) -> impl Iterator<Item = (&'a Member, &'a str)> {
        members.iter().filter(|m| m.key != self.lead).filter_map(|m| Some((m, self.part(&m.key)?)))
    }

    /// Those without a role of their own that could begin something now.
    fn free<'a>(&self, members: &'a [Member]) -> Vec<&'a Member> {
        let free = |m: &&Member| m.key != self.lead && !self.is_out(m) && self.part(&m.key).is_none() && m.trouble.is_none();
        members.iter().filter(free).collect()
    }

    /// In a few words, for the conversation. `own` is who leads if nobody else does, and `mine` what it does beside that.
    fn words(&self, members: &[Member], own: &str, mine: Option<&str>) -> String {
        let lead = members.iter().find(|m| m.key == self.lead).map_or(own, |m| &m.name);
        let mine = mine.map(|part| format!(". {own}: {part}")).unwrap_or_default();
        let parts = self.given(members).map(|(m, part)| format!("{}: {part}", m.name));
        let free: Vec<&str> = self.free(members).iter().map(|m| m.name.as_str()).collect();
        let free = (!free.is_empty()).then(|| match free.len() {
            1 => format!("The lead decides what {} does", free[0]),
            _ => format!("The lead decides what {} do", listed(&free)),
        });
        let idle = self.idle.then(|| "Idle computers join by themselves".to_string());
        let servers = (!self.servers.is_empty()).then(|| format!("Jobs can run on {}", listed(&self.servers)));
        let all = std::iter::once(format!("{lead} leads{mine}")).chain(parts).chain(free).chain(idle).chain(servers);
        all.collect::<Vec<_>>().join(". ")
    }
}

const FROM: &str = "[From Kinwire, about who works on this]";
const HOW: &str = "Give one of them work with the kinwire `hand_out` tool: `agent` names the coding agent, and `to` another computer. The \
    session that begins knows only what you write, so say what the result should be. An agent on this computer works in the same folder as \
    you: say which files it may change, and leave those alone meanwhile. For another computer, push your work first and name the branch. \
    You are told when it is done, with its last words, so do not wait or ask for it. All of them can also write to each other with \
    `send`, for a question or what another one has to know; `who` shows their addresses. If this session does not have that tool, tell your \
    user that Kinwire has to be updated on this computer.";

/// What the agent that leads is told. `members` are those it can give work to, and `mine` is what it does itself.
fn brief(team: &Team, members: &[Member], mine: Option<&str>, servers: &[Server]) -> String {
    let mut lines = vec![format!("{FROM}\nYou lead this work. You decide how it is split, and you put the parts together.")];
    lines.extend(mine.map(|part| format!("Your user also wants you to do this yourself: {part}.")));
    let named = |m: &Member| match &m.agent {
        Some(login) => format!("{}, on this computer (`agent`: `{}`)", m.name, login.handle()),
        None => {
            let chosen = team.with.get(&m.key).map(|with| format!("use its agent `{with}`"));
            let has = (m.has.len() > 1).then(|| format!("its agents: {}", m.has.join(", ")));
            let about: Vec<String> = Some(m.about.clone()).filter(|a| !a.is_empty()).into_iter().chain(chosen.or(has)).collect();
            let about = if about.is_empty() { String::new() } else { format!(" ({})", about.join("; ")) };
            format!("the computer {}{about}", m.name)
        }
    };
    for (m, part) in team.given(members) {
        let trouble = m.trouble.as_ref().map(|t| format!(" Right now it {t}.")).unwrap_or_default();
        lines.push(format!("- {}: your user wants it to do this: {part}.{trouble}", named(m)));
    }
    for m in team.free(members) {
        lines.push(format!("- {}: you decide what it does. Use it where that makes the work better or faster.", named(m)));
    }
    if team.idle {
        lines.push(
            "- Other computers of your user join when they are idle, and ask you for something to do. `who` shows them.".into(),
        );
    }
    lines.extend(servers.iter().map(Server::brief));
    if !members.is_empty() {
        lines.push(HOW.into());
    }
    lines.join("\n")
}

/// What an agent is told whose work another one leads from now on.
fn handover(lead: &str) -> String {
    let (name, how) = match lead.strip_suffix(HERE) {
        Some(agent) => (format!("The agent {agent} on this computer"), format!("`agent`: `{agent}`")),
        None => (format!("The computer {lead}"), format!("`to`: `{lead}`")),
    };
    format!(
        "{FROM}\n{name} leads this work from now on. Hand it over with the kinwire `hand_out` tool ({how}): what it is about, which \
         branch to get, what is done and what is open, and your own address, so that it can ask you. After that, follow its decisions, \
         and go on here only with what it gives you."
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
            "\n\nIf something is unclear, ask {} with the kinwire `send` tool. `who` shows who else works here, and you can write to any of \
             them in the same way. Your last words are passed on to who gave you this.",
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

/// The session of a conversation, as the background program knows it.
fn caller_of(talk: &Talk) -> Caller {
    let session = talk.thread.session.clone().unwrap_or_default();
    Caller { session, cwd: talk.thread.place().to_path_buf(), ..Caller::default() }
}

/// Who does a task, for the person.
fn doer(job: &JobView) -> String {
    let with = providers::parse(&job.with).ok().filter(|_| !job.with.is_empty()).map(|l| l.name());
    match (with, job.to.is_empty()) {
        (Some(with), _) if job.stays() => with,
        (Some(with), false) => format!("{with} on {}", job.to),
        (_, true) => "Any idle computer".into(),
        _ => job.to.clone(),
    }
}

impl Shell {
    /// The room of what is open or begins next, where its computers can be chosen.
    pub(super) fn member_keys(&self) -> Vec<String> {
        self.everyone_here().into_iter().map(|m| m.key).collect()
    }

    /// Only the computers of this cluster work on it, beside the agents here.
    fn use_cluster(&mut self, name: &str, cx: &mut Context<Self>) {
        let all = self.brain.data.iter().flat_map(|d| &d.clusters).find(|c| c.name == name).map(|c| c.computers.clone());
        let Some(all) = all else { return };
        let (members, mut team) = (self.everyone_here(), self.team().clone());
        for m in members.iter().skip(1).filter(|m| m.agent.is_none()) {
            match all.contains(&m.key) {
                // What it was given to do stays.
                true if team.is_out(m) => drop(team.parts.remove(&m.key)),
                true => {}
                false => {
                    team.parts.insert(m.key.clone(), OUT.into());
                    if team.lead == m.key {
                        team.lead.clear();
                    }
                }
            }
        }
        self.choose_team(|now| *now = team, cx);
        self.say(true, format!("Of your computers, those of {name} work on it"));
        cx.notify();
    }

    fn toggle_servers(&mut self, name: &str, cx: &mut Context<Self>) {
        self.choose_team(
            |team| match team.servers.iter().position(|s| s == name) {
                Some(at) => drop(team.servers.remove(at)),
                None => team.servers.push(name.into()),
            },
            cx,
        );
    }

    /// The servers that this team may use and that are still there.
    fn servers_of(&self, team: &Team) -> Vec<Server> {
        self.chats.servers.iter().filter(|s| team.servers.contains(&s.name)).cloned().collect()
    }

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

    /// The agent of what is open or begins next.
    pub(super) fn own_login(&self) -> Login {
        self.open_talk().and_then(|t| providers::parse(&t.thread.login).ok()).unwrap_or_else(|| self.draft_login())
    }

    /// Who could work on something in this room beside that agent: others on this computer, then other computers.
    fn members(&self, own: &Login, room: &str) -> Vec<Member> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        // One that is paid for by use takes no work from agents until the person has named it, so it is no part of a team either.
        let lent = |l: &Login| !crate::keys::is_keyed(l) || crate::switch::spare_on(&d.settings.account_spares, &l.key());
        let logins = d.has.iter().filter_map(|name| providers::parse(name).ok()).filter(lent);
        // Without any agent, the background program is one from before and can give nothing to them.
        let models = self.chats.logins.iter().flatten().filter(|l| !d.has.is_empty() && l.provider.is_local());
        let here = logins.chain(models.cloned()).map(|l| Member::here(l, own));
        here.chain(d.helpers.iter().map(|h| Member::of(h, room))).collect()
    }

    pub(super) fn device(&self) -> String {
        self.brain.data.as_ref().map(|d| d.device.clone()).unwrap_or_default()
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

    pub(super) fn open_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (room, own) = (self.team_room().unwrap_or_default(), self.own_login());
        let others = self.members(&own, &room);
        if self.is_behind() {
            self.say(false, "An older Kinwire still runs in the background. Restart it first, below".into());
            return cx.notify();
        }
        if others.is_empty() {
            self.say(false, "Set up another agent first, in the settings under Agents, or add another computer of yours".into());
            return cx.notify();
        }
        let mut team = self.team().clone();
        let lines = self.everyone_here().into_iter().map(|member| {
            let (_, text) = roles(team.parts.get(&member.key).map_or("", String::as_str));
            let own = !text.is_empty();
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("What it does").default_value(text));
            Line { member, field, own }
        });
        let lines: Vec<Line> = lines.collect();
        if !lines.iter().any(|l| l.member.key == team.lead) {
            team.lead.clear();
        }
        self.front = Some(Front::Team(Setup { team, keeps: None, lines, all: false }));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// What is chosen in the dialog, with what was written there.
    fn team_of(setup: &Setup, cx: &mut Context<Self>) -> Team {
        let mut team = setup.team.clone();
        for line in &setup.lines {
            let text = if line.own { line.field.read(cx).value().trim().replace('\n', " ") } else { String::new() };
            let Some(part) = team.parts.get(&line.member.key).cloned().or(line.own.then(String::new)) else { continue };
            if part != OUT && (part != FREE || line.own) {
                team.parts.insert(line.member.key.clone(), joined(&roles(&part).0, &text));
            }
        }
        team.parts.retain(|_, part| !part.is_empty());
        team
    }

    /// Keeps what is chosen as a preset. At first this only asks for its name.
    fn keep_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Team(setup)) = &mut self.front else { return };
        let Some(field) = &setup.keeps else {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("Name of the preset"));
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.keep_setup(window, cx);
                }
            })
            .detach();
            field.update(cx, |field, cx| field.focus(window, cx));
            setup.keeps = Some(field);
            return cx.notify();
        };
        let (name, team) = (field.read(cx).value().to_string(), Self::team_of(setup, cx));
        if self.keep_preset(&name, team, cx)
            && let Some(Front::Team(setup)) = &mut self.front
        {
            setup.keeps = None;
            window.focus(&self.focus, cx);
        }
    }

    fn setup_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Team(setup)) = self.front.take() else { return };
        let (team, lines) = (Self::team_of(&setup, cx), setup.lines);
        let members: Vec<Member> = lines.into_iter().map(|l| l.member).collect();
        self.use_team(team, &members, cx);
        self.focus_back(window, cx);
    }

    /// Gives one of them a role in the dialog, or takes it away again.
    fn set_role(&mut self, n: usize, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Team(setup)) = &mut self.front else { return };
        let members: Vec<Member> = setup.lines.iter().map(|l| l.member.clone()).collect();
        if let Err(words) = change_role(&mut setup.team, &members, n, role) {
            self.say(false, words.into());
            return cx.notify();
        }
        let line = &mut setup.lines[n];
        line.own = match role {
            Role::Own => !line.own,
            Role::Auto | Role::Out => false,
            _ => line.own,
        };
        if role == Role::Own && line.own {
            line.field.clone().update(cx, |line, cx| line.focus(window, cx));
        }
        cx.notify();
    }

    /// The same right below where one writes, for the next session or the open one.
    fn set_role_here(&mut self, n: usize, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        if role == Role::Own {
            // Words need a field, which the dialog has.
            self.open_setup(window, cx);
            return self.set_role(n, role, window, cx);
        }
        let (members, mut team) = (self.everyone_here(), self.team().clone());
        match change_role(&mut team, &members, n, role) {
            Ok(()) => {
                let lead = members.iter().find(|m| m.key == team.lead).map(|m| m.name.clone());
                let changed = team.lead != self.team().lead;
                self.use_team(team, &members, cx);
                if let (true, Some(lead)) = (changed && role != Role::Lead, lead) {
                    self.say(true, format!("{lead} leads this session now"));
                } else if matches!(self.place, Place::Talk(_)) {
                    self.say(true, "Its agent hears of it with your next message".into());
                }
            }
            Err(words) => self.say(false, words.into()),
        }
        cx.notify();
    }

    /// Who could work on what is open or begins next. The first is the agent of the session itself.
    fn everyone_here(&self) -> Vec<Member> {
        let (room, own) = (self.team_room().unwrap_or_default(), self.own_login());
        let me = Member { key: self.device(), name: own.name(), usual: true, ..Member::here(own.clone(), &own) };
        std::iter::once(me).chain(self.members(&own, &room)).collect()
    }

    /// A new session that another agent here leads is simply one with that agent, and the two change places.
    fn use_team(&mut self, mut team: Team, members: &[Member], cx: &mut Context<Self>) {
        let lead = members.iter().find(|m| m.key == team.lead).and_then(|m| m.agent.clone());
        match (lead.filter(|_| !team.lead.is_empty()), &self.place) {
            (Some(lead), Place::New) => {
                let (device, before) = (self.device(), format!("{}{HERE}", self.own_login().handle()));
                let (mine, its) = (team.parts.remove(&device), team.parts.remove(&team.lead));
                team.lead.clear();
                // What was chosen for another session with it does not count for this one.
                team.parts.remove(&before);
                team.parts.extend(mine.map(|part| (before, part)));
                team.parts.extend(its.filter(|part| part != FREE && part != OUT).map(|part| (device, part)));
                self.choose_team(|now| *now = team, cx);
                self.choose_agent(lead, cx);
            }
            _ => self.choose_team(|now| *now = team, cx),
        }
    }

    /// Below where one writes: who works on it, each with its roles. Nothing while it works alone.
    pub(super) fn team_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (members, team) = (self.everyone_here(), self.team().clone());
        let on: Vec<usize> = (0..members.len()).filter(|n| *n == 0 || !team.is_out(&members[*n])).collect();
        // Alone, it needs no role.
        let on = if on.len() > 1 { on } else { Vec::new() };
        let on: Vec<AnyElement> = on.into_iter().map(|n| self.role_menu(&team, &members, n, false, true, cx)).collect();
        let this = cx.weak_entity();
        let used: Vec<_> = self
            .servers_of(&team)
            .into_iter()
            .map(|s| {
                let this = this.clone();
                let (id, sign) = (SharedString::from(format!("uses-{}", s.name)), parts::small_sign(IconName::Server));
                let menu = parts::sign_button(id, sign, s.name.clone(), true).dropdown_menu(move |menu, _, _| {
                    let (this, name) = (this.clone(), s.name.clone());
                    let item = PopupMenuItem::new("Not part of it").icon(IconName::X);
                    menu.item(item.on_click(move |_, _, cx| drop(this.update(cx, |this, cx| this.toggle_servers(&name, cx)))))
                });
                menu.into_any_element()
            })
            .collect();
        let row = div().flex().flex_wrap().items_center().gap_1();
        (!on.is_empty() || !used.is_empty()).then(|| row.children(on).children(used))
    }

    /// Ways to add others. They always stand at the same place, however many there are already.
    pub(super) fn team_actions(&self, cx: &mut Context<Self>) -> Div {
        let (members, team) = (self.everyone_here(), self.team().clone());
        let (this, more) = (cx.weak_entity(), members.len() > 1);
        let off = members.into_iter().enumerate().filter(|(n, m)| *n > 0 && team.is_out(m));
        let off: Vec<(usize, Member)> = off.collect();
        let servers: Vec<String> =
            self.chats.servers.iter().map(|s| s.name.clone()).filter(|n| !team.servers.contains(n)).collect();
        let clusters = self.brain.data.iter().flat_map(|d| &d.clusters).filter(|c| !c.computers.is_empty());
        let clusters: Vec<String> = clusters.map(|c| c.name.clone()).collect();
        let presets = (more || !self.chats.presets.is_empty()).then(|| self.presets_button(cx));
        let old = self.is_behind();
        let add = parts::sign_button("add-agent", parts::small_sign(IconName::Plus), "Add agent", false)
            .tooltip("Another agent or computer works on it too");
        let add = add.dropdown_menu(move |mut menu, _, _| {
            if old {
                // It could give nothing to them, so there is nobody to choose until then.
                let this = this.clone();
                let why = PopupMenuItem::new("An older Kinwire still runs in the background").disabled(true);
                let item = PopupMenuItem::new("Restart it to add agents").icon(IconName::RotateCw);
                return menu.item(why).item(item.on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.act(|_| vec![Act::Restart], window, cx));
                }));
            }
            for (n, m) in &off {
                let (this, n) = (this.clone(), *n);
                let item = PopupMenuItem::new(m.name.clone());
                let item = match &m.agent {
                    Some(login) => item.agent(login.provider.icon),
                    None => item.icon(IconName::Laptop),
                };
                menu = menu.item(item.on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.set_role_here(n, Role::Auto, window, cx));
                }));
            }
            if !clusters.is_empty() || !servers.is_empty() {
                menu = menu.separator();
            }
            for name in &clusters {
                let (this, to) = (this.clone(), name.clone());
                let item = PopupMenuItem::new(format!("Cluster {name}")).icon(IconName::Boxes);
                menu = menu.item(item.on_click(move |_, _, cx| drop(this.update(cx, |this, cx| this.use_cluster(&to, cx)))));
            }
            for name in &servers {
                let (this, to) = (this.clone(), name.clone());
                let item = PopupMenuItem::new(format!("Servers {name}")).icon(IconName::Server);
                menu = menu.item(item.on_click(move |_, _, cx| drop(this.update(cx, |this, cx| this.toggle_servers(&to, cx)))));
            }
            let (all, set_up) = (this.clone(), this.clone());
            let menu = menu.separator();
            let menu = match more {
                true => menu.item(PopupMenuItem::new("Who does what…").icon(IconName::Users).on_click(move |_, window, cx| {
                    let _ = all.update(cx, |this, cx| this.open_setup(window, cx));
                })),
                false => menu,
            };
            menu.item(PopupMenuItem::new("Set up another agent…").icon(IconName::Plus).on_click(move |_, window, cx| {
                let _ = set_up.update(cx, |this, cx| this.open_settings_at(super::settings::AGENTS, window, cx));
            }))
        });
        div().flex().flex_none().items_center().gap_1().children(presets).child(add)
    }

    /// `own` is whether it has words of its own, and `page` whether this stands on the page of a new session.
    fn role_menu(&self, team: &Team, members: &[Member], n: usize, own: bool, page: bool, cx: &mut Context<Self>) -> AnyElement {
        let (key, name) = (&members[n].key, &members[n].name);
        let own = own || page && !roles(team.parts.get(key).map_or("", String::as_str)).1.is_empty();
        let now = roles_of(team, &members[n], n == 0, own);
        let all = [(Role::Auto, "Auto", IconName::WandSparkles), (Role::Lead, "Lead", IconName::Crown)];
        let all = all.into_iter().chain(PARTS.map(|(label, part, icon)| (Role::Part(part), label, icon)));
        let all = all.chain([(Role::Own, "Something else…", IconName::Pencil), (Role::Out, "Not part of it", IconName::X)]);
        let all: Vec<(Role, &'static str, IconName)> = all.collect();
        let chosen: Vec<_> = all.iter().filter(|(role, ..)| now.contains(role)).collect();
        let label = chosen.iter().map(|(role, label, _)| if *role == Role::Own { "own words" } else { label });
        let label = super::pages::sentence(&label.collect::<Vec<_>>().join(", "));
        let label = if page { format!("{name}: {label}") } else { label };
        let icon = chosen.first().map_or(IconName::WandSparkles, |(.., icon)| *icon);
        let this = cx.weak_entity();
        let id = if page { format!("on-{key}") } else { format!("role-{key}") };
        let id = SharedString::from(id);
        let button = match (page, &members[n].agent) {
            (true, Some(login)) => parts::sign_button(id, parts::agent_icon(login.provider.icon), label, true),
            (true, None) => parts::sign_button(id, parts::small_sign(IconName::Laptop), label, true),
            _ => parts::text_button(id, label).dropdown_caret(true).icon(icon),
        };
        let button = button.accessibility_label(format!("Roles of {name}"));
        let menu = button.dropdown_menu(move |menu, _, _| {
            all.iter().enumerate().fold(menu, |menu, (at, (role, label, icon))| {
                let (this, role) = (this.clone(), *role);
                let about = match role {
                    Role::Auto => "Auto: the lead decides".to_string(),
                    Role::Lead => "Lead: splits the work and puts it together".into(),
                    _ => label.to_string(),
                };
                let menu = if at == 2 || at == all.len() - 2 { menu.separator() } else { menu };
                let item = PopupMenuItem::new(about).icon(*icon).checked(now.contains(&role));
                // Several can be chosen, one after the other. On the page, who leads changes what stands where.
                let stays = matches!(role, Role::Part(_)) || role == Role::Lead && !page;
                let item = if stays { item.stays() } else { item };
                menu.item(item.on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| match page {
                        true => this.set_role_here(n, role, window, cx),
                        false => this.set_role(n, role, window, cx),
                    });
                }))
            })
        });
        menu.into_any_element()
    }

    /// Which agent works on another computer, where there are several.
    fn agent_menu(&self, setup: &Setup, member: &Member, cx: &mut Context<Self>) -> Option<AnyElement> {
        if member.agent.is_some() || member.has.len() < 2 {
            return None;
        }
        let (key, has, now) = (member.key.clone(), member.has.clone(), setup.team.with.get(&member.key).cloned());
        let named = |with: &str| providers::parse(with).map_or_else(|_| with.to_string(), |l| l.name());
        let label = now.as_deref().map_or_else(|| "Its usual agent".into(), named);
        let button = parts::text_button(SharedString::from(format!("with-{key}")), label).dropdown_caret(true);
        let this = cx.weak_entity();
        let menu = button.dropdown_menu(move |menu, _, _| {
            let all = std::iter::once(None).chain(has.iter().cloned().map(Some));
            all.fold(menu, |menu, with| {
                let (this, key) = (this.clone(), key.clone());
                let label = with.as_deref().map_or_else(|| "Its usual agent".into(), named);
                let sign = with.as_deref().and_then(|w| providers::parse(w).ok()).map_or("", |l| l.provider.icon);
                menu.item(PopupMenuItem::new(label).agent(sign).checked(with == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(Front::Team(setup)) = &mut this.front {
                            setup.team.with.remove(&key);
                            setup.team.with.extend(with.clone().map(|with| (key.clone(), with)));
                        }
                        cx.notify();
                    });
                }))
            })
        });
        Some(menu.into_any_element())
    }

    pub(super) fn setup_dialog(&self, setup: &Setup, cx: &mut Context<Self>) -> Div {
        let head = |icon: AnyElement, name: String, about: String| {
            let words = div().flex().flex_col().flex_1().min_w_0().child(name);
            let words = words.child(parts::muted(about).text_size(theme::letters(12.0)).line_height(theme::letters(17.0)));
            div().flex().items_center().gap_2().py(px(6.0)).child(icon).child(words)
        };
        let sign = |icon: IconName| parts::lead(parts::icon(icon)).into_any_element();
        let members: Vec<Member> = setup.lines.iter().map(|l| l.member.clone()).collect();
        let hidden =
            |n: usize, l: &Line| !setup.all && !l.member.usual && roles_of(&setup.team, &l.member, n == 0, l.own) == [Role::Out];
        let shown = setup.lines.iter().enumerate();
        let rest = shown.clone().filter(|(n, l)| hidden(*n, l)).count();
        let rows = shown.filter(|(n, l)| !hidden(*n, l)).map(|(n, line)| {
            let m = &line.member;
            let specs = self.machines.iter().find(|(known, _)| *known == m.key).map(|(_, m)| m.specs());
            let about = match &m.trouble {
                _ if n == 0 => "The agent of this session".into(),
                Some(trouble) => super::pages::sentence(trouble),
                None if m.agent.is_some() => m.about.clone(),
                None if m.idle => format!("Idle. {}", specs.unwrap_or(m.about.clone())),
                None => specs.unwrap_or(m.about.clone()),
            };
            let icon = match &m.agent {
                Some(login) => parts::agent_icon(login.provider.icon).into_any_element(),
                None => sign(IconName::Laptop),
            };
            let field = Input::new(&line.field).id(SharedString::from(format!("part-{}", m.key)));
            let field = div().pl(px(24.0)).pb_2().child(field.aria_label(format!("What {} does", m.name)).small());
            let top = head(icon, m.name.clone(), about)
                .children(self.agent_menu(setup, m, cx))
                .child(super::settings::at_end(self.role_menu(&setup.team, &members, n, line.own, false, cx)));
            div().flex().flex_col().child(top).when(line.own, |row| row.child(field))
        });
        let rows: Vec<Div> = rows.collect();
        let others = setup.lines.iter().any(|l| l.member.agent.is_none());
        let idle = Switch::new("idle-joins").small().checked(setup.team.idle).accessibility_label("Idle computers join");
        let idle = idle.on_click(cx.listener(|this, on: &bool, _: &mut Window, cx| {
            if let Some(Front::Team(setup)) = &mut this.front {
                setup.team.idle = *on;
            }
            cx.notify();
        }));
        let about = "While the lead works here, a computer that becomes idle begins a session and asks it for something to do.";
        let idle = head(sign(IconName::Moon), "Idle computers join by themselves".into(), about.into()).child(idle);
        let done = parts::primary_button("team-done", "Use this")
            .on_click(cx.listener(|this, _, window, cx| this.setup_done(window, cx)));
        let more = (rest > 0).then(|| {
            let button = parts::sign_button(
                "more-members",
                parts::small_sign(IconName::ChevronRight),
                format!("{rest} more on this computer"),
                false,
            );
            div().flex().ml(px(-parts::INSET)).child(button.on_click(cx.listener(|this, _, _, cx| {
                if let Some(Front::Team(setup)) = &mut this.front {
                    setup.all = true;
                }
                cx.notify();
            })))
        });
        div()
            .flex()
            .flex_col()
            .children(rows)
            .children(more)
            .children(others.then_some(idle))
            .children(self.preset_lines(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pt_4()
                    .ml(px(-parts::INSET))
                    .children(setup.keeps.as_ref().map(|field| {
                        div()
                            .w(px(200.0))
                            .pl(px(parts::INSET))
                            .child(Input::new(field).id("preset-name").aria_label("Name of the preset").small())
                    }))
                    .child(
                        parts::sign_button(
                            "keep-preset",
                            parts::small_sign(IconName::Bookmark),
                            if setup.keeps.is_some() { "Keep" } else { "Keep as a preset…" },
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.keep_setup(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(done),
            )
    }

    /// What the agent is told beside the message, if something about the computers is new to it.
    pub(super) fn team_news(&mut self, id: &str, text: &str) -> Option<String> {
        // A command has to stand alone, so this waits for the next message.
        if text.starts_with('/') {
            return None;
        }
        let talk = self.chats.talk(id)?;
        let room = self.room_of(&talk.thread.folder).unwrap_or_default();
        let own = providers::parse(&talk.thread.login).ok()?;
        let servers = self.servers_of(&talk.thread.team);
        let (members, device) = (self.members(&own, &room), self.device());
        let talk = self.chats.talk_mut(id)?;
        let team = talk.thread.team.clone();
        let others = !team.free(&members).is_empty() || team.given(&members).next().is_some() || team.idle || !servers.is_empty();
        // One that was added or connected since then has to be told of as well, but not each time a computer comes and goes.
        let all = team.free(&members).into_iter().chain(team.given(&members).map(|(m, _)| m)).map(|m| m.key.clone());
        let new: Vec<String> = all.filter(|key| !talk.thread.knows.contains(key)).collect();
        let same = new.is_empty() || !team.lead.is_empty();
        match &talk.thread.told {
            // Somebody else leads what it was begun for, until the person gives it others to work with.
            _ if talk.thread.helps && team == Team::default() => return None,
            Some(told) if *told == team && same => return None,
            // Nobody else could do anything, so there is nothing to say yet.
            None if team.lead.is_empty() && !others => return None,
            _ => {}
        }
        let mine = team.part(&device);
        talk.thread.told = Some(team.clone());
        talk.thread.knows.extend(new);
        talk.thread.items.push(Item::Note { text: team.words(&members, &own.name(), mine), bad: false });
        Some(match (team.lead.is_empty(), others) {
            (false, _) => handover(&team.lead),
            (_, false) => format!("{FROM}\nYou work on this alone from now on, so hand out nothing more."),
            _ => brief(&team, &members, mine, &servers),
        })
    }

    /// Begins with another computer in the lead: the session starts there, and nothing runs here.
    pub(super) fn begin_there(&mut self, words: &Words, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let team = self.chats.draft.team.clone();
        let Some(room) = self.team_room().filter(|_| self.helpers().iter().any(|h| h.name == team.lead)) else { return false };
        if !words.images.is_empty() {
            self.say(false, "Pictures cannot go to another computer yet. Leave them out, or let this computer lead".into());
            return true;
        }
        // For the one that leads, this computer is one of the others, if it takes work.
        let mut others = self.helpers().to_vec();
        if let Some(d) = self.brain.data.as_ref().filter(|d| !matches!(d.settings.help.as_str(), "" | "off")) {
            let specs = self.machines.iter().find(|(name, _)| *name == d.device).map(|(_, m)| m.specs()).unwrap_or_default();
            let (name, helps, rooms) = (d.device.clone(), d.settings.help.clone(), vec![room.clone()]);
            others.push(Helper {
                name,
                online: true,
                helps,
                open: true,
                idle: false,
                specs,
                rooms,
                has: d.has.clone(),
                contact: d.settings.contact.clone(),
            });
        }
        let members: Vec<Member> = others.iter().map(|h| Member::of(h, &room)).collect();
        let text = format!("{}\n\n{}", words.text, brief(&team, &members, team.part(&team.lead), &[]));
        let with = team.with.get(&team.lead).cloned().unwrap_or_default();
        self.hand_work(None, (team.lead.clone(), with), text, room, window, cx);
        self.chats.draft.words = Words::default();
        self.empty_composer(window, cx);
        true
    }

    fn hand_work(
        &mut self,
        caller: Option<Caller>,
        (to, with): (String, String),
        text: String,
        room: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = Request::HandWork { caller, to, with, text, room: Some(room) };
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
        let helps = |d: &crate::node::Overview| !matches!(d.settings.help.as_str(), "" | "off") || !d.settings.contact.is_empty();
        let helps = self.brain.data.as_ref().is_some_and(helps);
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
        let room = self.rooms().into_iter().find(|(name, _)| !job.room.is_empty() && *name == job.room).map(|(_, path)| path);
        // For an agent here, it works where that one does, with what is not committed yet, and may do as much.
        let asker = self.chats.talks.iter().find(|t| job.stays() && t.thread.session.as_ref() == Some(&job.session));
        let (asker, mode) = match asker {
            Some(t) => (Some((t.thread.folder.clone(), t.thread.worktree.clone())), t.thread.options.mode),
            None => (None, self.look.help_mode),
        };
        let own = Some(job.folder.clone()).filter(|f| job.stays() && f.is_dir());
        let Some((folder, worktree)) = asker.or(own.or(room).map(|folder| (folder, None))) else {
            return self.job_now(&job.id, "failed", "Its folder is not linked there any more", None);
        };
        let chosen = Some(&job.with).filter(|w| !w.is_empty()).and_then(|with| providers::parse(with).ok());
        let fixed = chosen.is_some();
        let (ask, login) = (chosen.is_none(), chosen.unwrap_or_else(|| self.login_of(Some(&folder))));
        let (id, modes) = (new_id("t"), Mode::of(login.provider));
        // Nobody looks at it, so it is never without any limit.
        let mode = if mode == Mode::Full { Mode::Auto } else { mode };
        let mode = if modes.contains(&mode) { mode } else { modes[0] };
        let (title, options) = (title_of(&job.text), Options { mode, ..Options::default() });
        let (job_id, login) = (Some(job.id.clone()), login.key());
        let thread =
            Thread { id: id.clone(), folder, worktree, login, options, job: job_id, helps: true, fixed, ..Thread::default() };
        self.chats.talks.push(Talk { thread, ..Talk::default() });
        self.deliver_first(&id, &Words::from(asked_for(&job).as_str()), ask, cx);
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
        for talk in self.chats.talks.iter().filter(|t| t.thread.team.lead.is_empty() && t.thread.told.is_some()) {
            let (team, own) =
                (&talk.thread.team, d.agents.iter().find(|a| a.session.is_some() && a.session == talk.thread.session));
            let Some(agent) = own else { continue };
            // Only where the person made it one. Otherwise nearly every session would be a lead.
            if *team != Team::default() && agent.agent.level != Level::Lead && !talk.leads {
                leads.push((talk.thread.id.clone(), agent.agent.name.clone()));
            }
            let Some(room) = agent.agent.room.clone().filter(|_| team.idle && talk.runs()) else { continue };
            for h in d.helpers.iter().filter(|h| {
                h.idle && h.trouble(&room).is_none() && !talk.joined.contains(&h.name) && !team.is_out(&Member::of(h, &room))
            }) {
                let busy = d.jobs.iter().any(|j| !j.here && j.to == h.name && !j.is_over());
                if !busy
                    && !joining
                        .iter()
                        .any(|(_, (name, _), ..): &(String, (String, String), String, String, Caller)| *name == h.name)
                {
                    let text = joins(&talk.thread.title, &agent.address);
                    let to = (h.name.clone(), team.with.get(&h.name).cloned().unwrap_or_default());
                    joining.push((talk.thread.id.clone(), to, text, room.clone(), caller_of(talk)));
                }
            }
        }
        for (id, name) in leads {
            if let Some(talk) = self.chats.talk_mut(&id) {
                talk.leads = true;
            }
            self.act(|_| vec![Act::SetLevel(name, Level::Lead)], window, cx);
        }
        for (id, to, text, room, caller) in joining {
            if let Some(talk) = self.chats.talk_mut(&id) {
                talk.joined.insert(to.0.clone());
                talk.thread.items.push(Item::Note { text: format!("{} was idle and joins", to.0), bad: false });
            }
            self.on_each_side(Self::draw_again);
            self.hand_work(Some(caller), to, text, room, window, cx);
        }
        self.pass_on(window, cx);
    }

    /// Claude Code is told by itself what others say to it. The other agents only hear it when a turn begins or ends, so one that is
    /// done gets a new turn for it.
    fn pass_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(d), Some(home)) = (&self.brain.data, self.link.as_ref().map(|l| l.home.clone())) else { return };
        let waits = |t: &&mut Talk| t.thread.session.as_ref().is_some_and(|s| d.waiting.contains(s));
        let mut all = Vec::new();
        for talk in self.chats.talks.iter_mut().filter(waits) {
            if !talk.runs() && talk.asks.is_empty() && talk.orders.is_some() && !talk.fetches {
                talk.fetches = true;
                all.push((talk.thread.id.clone(), caller_of(talk)));
            }
        }
        for (id, caller) in all {
            let home = home.clone();
            let work = async move { ipc::call::<Vec<String>>(&home, &Request::Collect { caller }).await };
            let then = move |this: &mut Self, news: Result<Vec<String>>, _: &mut Window, cx: &mut Context<Self>| {
                let Some(talk) = this.chats.talk_mut(&id) else { return };
                talk.fetches = false;
                let text = news.unwrap_or_default().join("\n\n");
                if !text.is_empty() {
                    talk.hear(&text);
                    this.send_words(&id, &Words::from(text.as_str()), false, cx);
                }
            };
            self.ask(work, then, window, cx);
        }
    }

    /// Tasks of a room that no agent in the lists stands for.
    pub(super) fn open_jobs(&self, room: &str) -> Vec<&JobView> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        let known = |j: &JobView| d.agents.iter().any(|a| a.address == j.agent);
        d.jobs.iter().filter(|j| j.room == room && (!j.here || j.stays()) && !j.is_over() && !known(j)).collect()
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
        let id = job.id.clone();
        parts::row(SharedString::from(format!("job-{}", job.id)), false)
            .child(parts::lead(small_icon(IconName::HandHelping)))
            .child(div().flex_none().child(if job.here && !job.stays() { job.by.clone() } else { doer(job) }))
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
        let to = if job.to.is_empty() { "whoever is idle first".to_string() } else { doer(job) };
        let waits =
            self.helpers().iter().find(|h| h.name == job.to).and_then(|h| h.trouble(&job.room)).filter(|_| !job.is_over());
        let note = Some(job.note.clone()).filter(|n| !n.is_empty()).or(waits.map(|w| format!("{} {w}", job.to)));
        let text = div().id("job-text").mt_3().max_h(px(280.0)).overflow_y_scroll();
        let text = text.child(super::chat_view::markdown("job-words", &job.text));
        let drop = (job.to.is_empty() || job.is_over() || job.stays() && job.state == "waits").then(|| {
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

    fn helper(name: &str, open: bool) -> Member {
        let (helps, rooms, has) = ("asked".into(), vec!["game".into()], vec!["claude".into(), "codex".into()]);
        let (specs, contact) = ("16 cores".into(), String::new());
        Member::of(&Helper { name: name.into(), online: true, helps, open, idle: false, specs, rooms, has, contact }, "game")
    }

    fn agent(name: &str) -> Member {
        Member::here(providers::parse(name).unwrap(), &providers::parse("claude").unwrap())
    }

    fn of(parts: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        parts.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn the_lead_is_told_who_does_what() {
        let parts = of(&[("desk", "Test on Linux"), ("tower", OUT), ("codex@here", "Test what is done, Review the changes")]);
        let team = Team { parts, with: of(&[("desk", "codex")]), idle: true, ..Team::default() };
        let all = [
            agent("codex"),
            agent("grok"),
            agent("work"),
            agent("ollama/tiny"),
            helper("desk", false),
            helper("mini", true),
            helper("tower", true),
            helper("away", false),
        ];
        let text = brief(&team, &all, Some("Build it"), &[]);
        for wanted in [
            "You lead",
            "do this yourself: Build it.",
            "- Codex, on this computer (`agent`: `codex`): your user wants it to do this: Test what is done, Review the changes.",
            "- Grok Build, on this computer (`agent`: `grok`): you decide",
            "the computer desk (16 cores; use its agent `codex`): your user wants it to do this: Test on Linux.",
            "no Kinwire window open",
            "the computer mini (16 cores; its agents: claude, codex): you decide",
            "idle",
            "`hand_out`",
        ] {
            assert!(text.contains(wanted), "{wanted} is not in {text}");
        }
        // Nobody is named who is left out, could not begin anything now, or is nothing to use unasked.
        for not in ["tower", "away", "work)", "tiny"] {
            assert!(!text.contains(not), "{not} is in {text}");
        }
        let words = team.words(&all[..6], "Claude Code", Some("Build it"));
        let wanted = "Claude Code leads. Claude Code: Build it. Codex: Test what is done, Review the changes. desk: Test on Linux. \
            The lead decides what Grok Build and mini do. Idle computers join by themselves";
        assert_eq!(words, wanted);
        // It is asked for, so it is there.
        let team = Team { parts: of(&[("ollama/tiny@here", FREE)]), ..Team::default() };
        assert!(team.free(&all).iter().any(|m| m.name.contains("tiny")));
        assert!(handover("codex@here").contains("`agent`: `codex`") && handover("desk").contains("`to`: `desk`"));
        let by = |by: &str| asked_for(&JobView { by: by.into(), text: "Run it".into(), ..JobView::default() });
        assert_eq!(by("human@laptop"), "Run it");
        assert!(by("api@laptop").contains("ask api@laptop"));
    }

    #[test]
    fn several_roles_are_one_text() {
        let text = joined(&["Review the changes", "Test what is done"], "Write docs, short ones");
        assert_eq!(text, "Test what is done, Review the changes, Write docs, short ones");
        assert_eq!(roles(&text), (vec!["Test what is done", "Review the changes"], "Write docs, short ones".into()));
        assert_eq!((roles(OUT), roles(FREE), roles("")), Default::default());
    }
}
