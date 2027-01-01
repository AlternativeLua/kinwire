//! Work that an agent hands to another one: on another computer of the same person, or a different coding agent on this one. A
//! session begins for it there.
//!
//! Each computer decides for itself whether others can begin sessions on it. That is off until its person turns it on, and what
//! such a session may do without asking is also only chosen there.

use crate::guard::{self, Limit};
use crate::node::{Caller, Node, lock};
use crate::providers;
use crate::store::Peer;
use crate::wire::{Answer, Frame, HUMAN, Job, new_id, now, valid_id};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// What others may do with a computer, in the order they may do more.
pub const HELPS: [&str; 3] = ["off", "asked", "idle"];
/// For whichever computer has nothing to do first.
pub const ANY: &str = "any";
/// This computer, for a task that another coding agent does here.
pub const HERE: &str = "here";
const LONGEST: usize = 16 * 1024;
/// Of what an agent here said last, for the one that gave it the task.
const MOST_WORDS: usize = 8000;
const MOST_OPEN: usize = 30;
/// At the same time on this computer, for agents here.
const MOST_HERE: usize = 6;
/// How often a task can be handed on, so that two agents never give each other work without end.
const MOST_DEEP: u32 = 2;
/// Kept for this long once it is over.
const KEEP_MS: i64 = 3 * 24 * 3600 * 1000;
/// Without a word from its window, a computer cannot begin anything.
pub(crate) const WINDOW_MS: i64 = 60_000;

/// A job as the computers on both ends of it know it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JobView {
    pub id: String,
    pub room: String,
    pub text: String,
    /// Who handed it out, as `agent@computer`.
    pub by: String,
    /// Which computer does it. Empty while it waits for one that is idle.
    pub to: String,
    /// It is done on this computer.
    pub here: bool,
    /// `waits`, `taken`, `works`, `done`, `failed` or `refused`.
    pub state: String,
    #[serde(default)]
    pub note: String,
    /// The agent that does it, once there is one.
    #[serde(default)]
    pub agent: String,
    pub at: i64,
    /// The key of the computer at the other end.
    #[serde(default)]
    pub peer: String,
    /// The session here that handed it out, to be told how it went.
    #[serde(default)]
    pub session: String,
    /// The coding agent that is to do it, or nothing for the usual one.
    #[serde(default)]
    pub with: String,
    /// Where the session works that handed it out, if it is done on this computer.
    #[serde(default)]
    pub folder: std::path::PathBuf,
    /// How many tasks it came out of.
    #[serde(default)]
    pub deep: u32,
}

impl JobView {
    pub fn is_over(&self) -> bool {
        matches!(self.state.as_str(), "done" | "failed" | "refused")
    }

    /// Both ends of it are on this computer.
    pub fn stays(&self) -> bool {
        self.here && self.peer.is_empty()
    }
}

/// A computer that can be given work, or why it cannot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Helper {
    pub name: String,
    pub online: bool,
    /// One of `HELPS`, or empty from a computer that does not say.
    pub helps: String,
    /// Its window is open, so that a session can begin there.
    pub open: bool,
    pub idle: bool,
    pub specs: String,
    pub rooms: Vec<String>,
    /// The coding agents that can be chosen there.
    #[serde(default)]
    pub has: Vec<String>,
    /// The one that answers for that computer, if there is one.
    #[serde(default)]
    pub contact: String,
}

impl Helper {
    /// Why it cannot begin anything in this room now.
    pub fn trouble(&self, room: &str) -> Option<&'static str> {
        Some(match () {
            _ if !self.online => "is not connected",
            _ if self.helps.is_empty() => "needs a newer Kinwire",
            _ if self.helps == "off" => "does not take work from your other computers. Turn that on in its settings",
            _ if !self.rooms.iter().any(|r| r == room) => "has no folder linked to this room",
            _ if !self.open => "has no Kinwire window open, so it begins when one is opened",
            _ => return None,
        })
    }
}

fn costs(login: &providers::Login) -> String {
    format!(
        "{} is paid for by use, so agents cannot give it work by themselves. Its user can allow that in the settings of that computer, \
         under Accounts",
        login.handle()
    )
}

impl Node {
    /// What this computer tells the others of its person: whether it takes work, whether it can begin now, and whether it is idle.
    pub(crate) fn helping(&self) -> Result<(String, bool, bool)> {
        let store = lock(&self.0.store);
        let helps = store.setting("help")?.unwrap_or_else(|| "off".into());
        let after: i64 = store.setting("help-after")?.and_then(|m| m.parse().ok()).unwrap_or(10);
        drop(store);
        let (window, worked) = *lock(&self.0.awake);
        let taken = self.jobs()?.iter().any(|j| j.here && !j.is_over());
        let idle = helps == "idle" && !taken && now() - worked >= after * 60_000;
        Ok((helps, now() - window < WINDOW_MS, idle))
    }

    /// Looks at whether something works here, now and then.
    pub(crate) fn look_whether_idle(&self) -> Result<()> {
        let works = lock(&self.0.sessions).iter().any(|s| matches!(s.status.0.state.as_str(), "works" | "waits"));
        // Measured only where it counts.
        let counts = lock(&self.0.store).setting("help")?.as_deref() == Some("idle");
        if works || counts && self.is_busy() {
            lock(&self.0.awake).1 = now();
        }
        let helping = self.helping()?;
        if std::mem::replace(&mut *lock(&self.0.helped), helping.clone()) != helping {
            self.presence_changed();
        }
        self.give_to_idle()?;
        lock(&self.0.store).prune_jobs(now() - KEEP_MS)
    }

    pub fn helpers(&self) -> Result<Vec<Helper>> {
        let peers = lock(&self.0.store).peers()?;
        let mine = peers.into_iter().filter(|p| p.mine && !p.paused);
        Ok(mine
            .map(|p| {
                let link = self.link(p.id);
                let online = link.as_ref().is_some_and(|l| l.live().is_some());
                let about = link.map(|l| l.about()).unwrap_or_default();
                let (open, idle) = (online && about.open, online && about.idle);
                Helper {
                    name: p.name,
                    online,
                    helps: about.helps,
                    open,
                    idle,
                    specs: about.specs,
                    rooms: about.rooms,
                    contact: about.contact,
                    has: about.has,
                }
            })
            .collect())
    }

    /// The coding agents that Kinwire is a part of here, by the name that chooses them. Models on this computer are not among
    /// them, as asking for those takes a moment.
    pub(crate) fn has(&self) -> Vec<String> {
        let mut known = lock(&self.0.has);
        match &*known {
            Some((at, has)) if at.elapsed() < std::time::Duration::from_secs(30) => has.clone(),
            _ => {
                let installed = providers::ALL.iter().filter(|p| !p.is_local() && p.path().is_some()).flat_map(|p| p.logins());
                let has: Vec<String> = installed.filter(crate::connect::is_there).map(|l| l.handle()).collect();
                *known = Some((std::time::Instant::now(), has.clone()));
                has
            }
        }
    }

    /// Whether agents may give work to this login by themselves. Every message of one with an API key costs money, so the person has to
    /// have named it as a spare account.
    fn lends(&self, login: &providers::Login) -> bool {
        let spares = lock(&self.0.store).setting("account-spares").ok().flatten().unwrap_or_default();
        !crate::keys::is_keyed(login) || crate::switch::spare_on(&spares, &login.key())
    }

    /// Those that agents are told of, here and on the other computers of the person.
    pub(crate) fn lent(&self) -> Vec<String> {
        let mut has = self.has();
        has.retain(|name| providers::parse(name).is_ok_and(|login| self.lends(&login)));
        has
    }

    /// Sessions of agents that cannot be woken and for which something waits. The window passes it on to those that are open in it.
    pub(crate) fn kept_waiting(&self) -> Result<Vec<String>> {
        let hooked = |s: &&crate::node::Session| s.socket.is_none() && s.hooked();
        let all: Vec<(String, Option<String>, bool)> =
            lock(&self.0.sessions).iter().filter(hooked).map(|s| (s.id.clone(), s.room.clone(), !s.notices.is_empty())).collect();
        let mut waiting = Vec::new();
        for (id, room, told) in all {
            if !self.is_quiet(&id) && (told || !lock(&self.0.store).waiting(&id, room.as_deref())?.is_empty()) {
                waiting.push(id);
            }
        }
        Ok(waiting)
    }

    /// Newest first.
    pub fn jobs(&self) -> Result<Vec<JobView>> {
        let mut jobs = lock(&self.0.store).jobs()?;
        jobs.sort_by_key(|j| std::cmp::Reverse(j.at));
        Ok(jobs)
    }

    /// Hands work to another computer of this person, to another coding agent, or to one on another computer. An agent does so for
    /// its own room, and the person for any.
    pub fn hand_work(&self, caller: Option<&Caller>, to: &str, with: &str, text: &str, room: Option<String>) -> Result<JobView> {
        let text = text.trim();
        ensure!(!text.is_empty(), "say what there is to do");
        ensure!(text.len() <= LONGEST, "the task is too long; push what belongs to it and say where it is");
        if let Some(kind) = guard::secret_in(text) {
            bail!("not sent: the text looks like it contains {kind}");
        }
        let (to, device) = (to.trim().trim_start_matches('@'), self.device()?);
        let with = match with.trim() {
            "" => String::new(),
            name => providers::parse(name)?.handle(),
        };
        let cluster = self.clusters()?.iter().any(|c| c.name == to);
        let here = to == HERE || to == device || to.is_empty() && !with.is_empty();
        let (session, name, room, folder) = match caller {
            Some(caller) => {
                let own = self.with_session(caller, |s| (s.id.clone(), s.name.clone(), s.room.clone(), s.cwd.clone()))?;
                match room {
                    Some(room) if own.2.as_ref() != Some(&room) => {
                        ensure!(self.is_contact(&own.0), "a session hands out tasks only for its own project");
                        let helps = lock(&self.0.store).setting("help")?.is_some_and(|h| h != "off");
                        ensure!(
                            helps,
                            "this computer does not take work from your other computers. Your user can turn that on in its settings"
                        );
                        // It works for that project, and not where the one that answers for this computer is.
                        (own.0, own.1, Some(room), Default::default())
                    }
                    _ => own,
                }
            }
            None => (String::new(), HUMAN.to_string(), room, Default::default()),
        };
        if !here || room.is_some() {
            let Some(room) = &room else { bail!("this folder is in no room, so no other computer has it") };
            ensure!(self.rooms()?.iter().any(|(n, _)| n == room), "there is no room called {room} here");
        }
        let chosen = if cluster { self.one_of_cluster(to, room.as_deref().unwrap_or_default())? } else { None };
        let to = chosen.as_deref().unwrap_or(to);
        let (jobs, by) = (self.jobs()?, format!("{name}@{device}"));
        let open = jobs.iter().filter(|j| !j.here && !j.is_over()).count();
        ensure!(open < MOST_OPEN, "{open} tasks are handed out already; wait until some of them are done");
        let deep = jobs.iter().find(|j| j.here && !j.is_over() && j.agent == by).map_or(0, |j| j.deep + 1);
        ensure!(deep <= MOST_DEEP, "this task was handed on {MOST_DEEP} times already, so do it here or say what is missing");
        let limit = Limit { key: "jobs".into(), cost: 1, per_minute: 10, per_hour: 60 };
        ensure!(lock(&self.0.rates).allow(&[limit]), "too many tasks in a short time; wait a few minutes");
        let job = JobView {
            id: new_id("j"),
            room: room.unwrap_or_default(),
            text: text.into(),
            by,
            state: "waits".into(),
            at: now(),
            session,
            with,
            deep,
            ..JobView::default()
        };
        if here {
            ensure!(!job.with.is_empty(), "that is this computer. Do it yourself, or say which other agent is to do it");
            let login = providers::parse(&job.with)?;
            ensure!(caller.is_none() || self.lends(&login), "{}", costs(&login));
            let named = login.provider.is_claude() && !login.account.is_empty();
            let known = !named || crate::claude::accounts().contains(&login.account);
            ensure!(known, "there is no agent called {}. These can take tasks here: {}", job.with, self.lent().join(", "));
            let open = jobs.iter().filter(|j| j.stays() && !j.is_over()).count();
            ensure!(open < MOST_HERE, "{open} tasks are at work on this computer already; wait until some of them are done");
            let job = JobView { to: device, here: true, folder, ..job };
            lock(&self.0.store).save_job(&job)?;
            return Ok(job);
        }
        if to.is_empty() || to == ANY {
            lock(&self.0.store).save_job(&job)?;
            self.give_to_idle()?;
            return Ok(self.jobs()?.into_iter().find(|j| j.id == job.id).unwrap_or(job));
        }
        let peers = lock(&self.0.store).peers()?;
        let Some(peer) = peers.into_iter().find(|p| p.name == to) else { bail!("there is no computer called {to}") };
        ensure!(
            peer.mine,
            "{to} belongs to {}, and only your user's own computers take tasks. Write to its agents instead",
            peer.person
        );
        ensure!(!peer.paused, "{to} is paused; your user can resume it");
        // What is known to be refused is not sent. Anything else can change until it arrives.
        if let Some(helper) = self.helpers()?.into_iter().find(|h| h.name == to && h.online)
            && let Some(why) =
                helper.trouble(&job.room).filter(|_| helper.open || helper.helps != "asked" && helper.helps != "idle")
        {
            bail!("{to} {why}");
        }
        self.give(job, &peer)
    }

    fn give(&self, job: JobView, peer: &Peer) -> Result<JobView> {
        let job = JobView { to: peer.name.clone(), peer: peer.id.to_string(), ..job };
        let from = job.by.split('@').next().unwrap_or_default().to_string();
        let frame =
            Frame::Job(Job { id: job.id.clone(), room: job.room.clone(), from, text: job.text.clone(), with: job.with.clone() });
        {
            let store = lock(&self.0.store);
            store.save_job(&job)?;
            store.add_report(&job.peer, &serde_json::to_string(&(&job.room, &frame))?)?;
        }
        if let Some(link) = self.link(peer.id) {
            link.runs_changed();
        }
        Ok(job)
    }

    /// Gives what waits for anyone to computers that have nothing to do, one each.
    pub(crate) fn give_to_idle(&self) -> Result<()> {
        let jobs = self.jobs()?;
        let mut waiting: Vec<JobView> = jobs.iter().filter(|j| !j.here && j.to.is_empty() && !j.is_over()).cloned().collect();
        if waiting.is_empty() {
            return Ok(());
        }
        let peers = lock(&self.0.store).peers()?;
        let given = |name: &str| jobs.iter().any(|j| !j.here && j.to == name && !j.is_over());
        for helper in self.helpers()?.into_iter().filter(|h| h.idle && h.helps == "idle" && !given(&h.name)) {
            // The one that waits longest is last.
            let Some(at) = waiting.iter().rposition(|j| helper.trouble(&j.room).is_none()) else { continue };
            if let Some(peer) = peers.iter().find(|p| p.name == helper.name) {
                self.give(waiting.remove(at), peer)?;
            }
        }
        Ok(())
    }

    /// Another computer wants something done here.
    pub(crate) fn heard_job(&self, peer: &Peer, job: Job) -> Answer {
        let refuse = |reason: &str| Answer::Refused { reason: reason.into() };
        if !peer.mine {
            return refuse("only computers of the same person can begin sessions here");
        }
        let limit = Limit { key: format!("job:{}", peer.id), cost: 1, per_minute: 12, per_hour: 80 };
        if !lock(&self.0.rates).allow(&[limit]) {
            return Answer::Later { seconds: 60 };
        }
        let helps = lock(&self.0.store).setting("help").ok().flatten().unwrap_or_else(|| "off".into());
        if helps == "off" {
            return refuse("it does not take work from other computers. That can be turned on in its settings");
        }
        if !valid_id(&job.id) || !guard::is_slug(&job.from) || job.text.trim().is_empty() || job.text.len() > LONGEST {
            return refuse("the task is damaged");
        }
        if let Some(login) = providers::parse(&job.with).ok().filter(|login| !self.lends(login)) {
            return refuse(&costs(&login));
        }
        if !self.rooms().is_ok_and(|rooms| rooms.iter().any(|(n, _)| *n == job.room)) {
            return refuse("it has no folder linked to this room");
        }
        let known = self.jobs().unwrap_or_default();
        if known.iter().any(|j| j.id == job.id) {
            return Answer::Ok;
        }
        if known.iter().filter(|j| j.here && !j.is_over()).count() >= MOST_OPEN {
            return Answer::Later { seconds: 300 };
        }
        let view = JobView {
            by: format!("{}@{}", job.from, peer.name),
            to: self.device().unwrap_or_default(),
            here: true,
            state: "waits".into(),
            at: now(),
            peer: peer.id.to_string(),
            id: job.id,
            room: job.room,
            text: job.text,
            with: guard::one_line(&job.with, 80),
            ..JobView::default()
        };
        match lock(&self.0.store).save_job(&view) {
            Ok(()) => Answer::Ok,
            Err(error) => {
                tracing::error!("could not keep a task: {error:#}");
                Answer::Later { seconds: 60 }
            }
        }
    }

    /// The window of this computer asks what it is to begin. Each task is given out once, and asking also says that it is open.
    pub fn take_jobs(&self) -> Result<Vec<JobView>> {
        let was = std::mem::replace(&mut lock(&self.0.awake).0, now());
        if now() - was >= WINDOW_MS {
            *lock(&self.0.helped) = self.helping()?;
            self.presence_changed();
        }
        let waiting: Vec<JobView> = self.jobs()?.into_iter().filter(|j| j.here && j.state == "waits").collect();
        // It can have been turned off since they came.
        let off = lock(&self.0.store).setting("help")?.is_none_or(|h| h == "off");
        for job in &waiting {
            match off && !job.stays() {
                true => self.job_now(&job.id, "refused", "it no longer takes work from other computers", None)?,
                false => self.job_now(&job.id, "taken", "", None)?,
            }
        }
        Ok(waiting.into_iter().filter(|j| !off || j.stays()).collect())
    }

    /// Writes down how a task here goes, and tells the computer it came from.
    pub fn job_now(&self, id: &str, state: &str, note: &str, session: Option<&str>) -> Result<()> {
        ensure!(matches!(state, "taken" | "works" | "done" | "failed" | "refused"), "a task cannot be {state}");
        let Some(mut job) = self.jobs()?.into_iter().find(|j| j.id == id && j.here) else { bail!("there is no such task here") };
        if let Some(name) = session.and_then(|id| lock(&self.0.sessions).iter().find(|s| s.id == id).map(|s| s.name.clone())) {
            job.agent = format!("{name}@{}", self.device()?);
        }
        let (words, note) = (note, guard::one_line(note, 300));
        (job.state, job.note) = (state.into(), note.clone());
        if job.stays() {
            lock(&self.0.store).save_job(&job)?;
            // Nothing has to travel, so all of it is told.
            self.job_ended(&job, &words.chars().take(MOST_WORDS).collect::<String>());
            return Ok(());
        }
        let agent = job.agent.split('@').next().unwrap_or_default().to_string();
        let frame = Frame::JobNow { id: id.into(), state: state.into(), note, agent };
        {
            let store = lock(&self.0.store);
            store.save_job(&job)?;
            store.add_report(&job.peer, &serde_json::to_string(&(&job.room, &frame))?)?;
        }
        if let Some(link) = job.peer.parse().ok().and_then(|id| self.link(id)) {
            link.runs_changed();
        }
        Ok(())
    }

    /// How a task goes that was handed out here.
    pub(crate) fn heard_job_now(&self, peer: &Peer, id: &str, state: &str, note: &str, agent: &str) -> Answer {
        let refuse = || Answer::Refused { reason: "there is no such task".into() };
        let known = self.jobs().unwrap_or_default().into_iter().find(|j| j.id == id && !j.here);
        let Some(mut job) = known.filter(|j| j.peer == peer.id.to_string()) else { return refuse() };
        if !matches!(state, "taken" | "works" | "done" | "failed" | "refused") || job.is_over() {
            return Answer::Ok;
        }
        if guard::is_slug(agent) {
            job.agent = format!("{agent}@{}", peer.name);
        }
        (job.state, job.note) = (state.into(), guard::one_line(note, 300));
        self.job_ended(&job, &job.note);
        match lock(&self.0.store).save_job(&job) {
            Ok(()) => Answer::Ok,
            Err(_) => Answer::Later { seconds: 30 },
        }
    }

    /// The other computer does not take it.
    pub(crate) fn job_refused(&self, peer: &Peer, id: &str, why: &str) {
        let known = self.jobs().unwrap_or_default().into_iter().find(|j| j.id == id && !j.here);
        if let Some(mut job) = known.filter(|j| j.peer == peer.id.to_string() && !j.is_over()) {
            (job.state, job.note) = ("refused".into(), guard::one_line(why, 300));
            self.job_ended(&job, &job.note);
            let _ = lock(&self.0.store).save_job(&job);
        }
    }

    /// Tells the session that handed it out, if it is over.
    fn job_ended(&self, job: &JobView, words: &str) {
        if !job.is_over() || job.session.is_empty() {
            return;
        }
        let what: String = job.text.lines().next().unwrap_or_default().chars().take(80).collect();
        let how = match job.state.as_str() {
            "done" => "is done",
            "failed" => "did not work out",
            _ => "was not taken",
        };
        let note = if words.trim().is_empty() { String::new() } else { format!(" Its last words: “{}”", words.trim()) };
        let agent = match () {
            _ if !job.agent.is_empty() => job.agent.clone(),
            _ if job.stays() => job.with.clone(),
            _ => job.to.clone(),
        };
        self.tell(&job.session, format!("The task you handed to {agent} {how}: “{what}”.{note}"));
    }

    /// Takes back a task that no computer has begun yet, or forgets one that is over.
    pub fn drop_job(&self, id: &str) -> Result<()> {
        let Some(job) = self.jobs()?.into_iter().find(|j| j.id == id) else { bail!("there is no such task") };
        let waits = job.to.is_empty() || job.stays() && job.state == "waits";
        ensure!(job.is_over() || waits, "{} has it already. Write to its session to stop it", job.to);
        lock(&self.0.store).remove_job(id)
    }
}
