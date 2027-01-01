//! Environments: the projects a person works in, each with the sessions in it and the computers that take part. The sidebar and
//! the overview are both made of them.

use super::Shell;
use super::start::name_of;
use super::talk::Talk;
use crate::net::PeerStatus;
use crate::node::{Overview, Seen};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Env {
    pub name: String,
    /// Where it is on this computer, if it is.
    pub folder: Option<PathBuf>,
    /// Its room, which others can share. A folder that was never linked has none.
    pub room: Option<String>,
}

impl Env {
    /// Stays the same for as long as the project does, to remember what the person folded.
    pub fn key(&self) -> String {
        match (&self.room, &self.folder) {
            (Some(room), _) => format!("#{room}"),
            (_, Some(folder)) => folder.display().to_string(),
            _ => String::new(),
        }
    }

    fn has_agent(&self, a: &Seen) -> bool {
        a.agent.room == self.room && (self.room.is_some() || self.folder.is_none())
    }
}

/// How many sessions of an environment do what.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Standing {
    pub works: usize,
    pub waits: usize,
}

impl Standing {
    pub fn words(self) -> String {
        match (self.waits, self.works) {
            (0, 0) => String::new(),
            (0, works) => format!("{works} working"),
            (1, 0) => "1 needs you".into(),
            (waits, 0) => format!("{waits} need you"),
            (1, works) => format!("1 needs you, {works} working"),
            (waits, works) => format!("{waits} need you, {works} working"),
        }
    }
}

/// Rooms with a folder here first, then folders that sessions were opened in, and last what is only on other computers.
fn list(d: Option<&Overview>, folders: impl Iterator<Item = PathBuf>, own: impl Fn(&Seen) -> bool) -> Vec<Env> {
    let rooms = d.map(|d| d.rooms.as_slice()).unwrap_or_default();
    let mut out: Vec<Env> = rooms
        .iter()
        .map(|(name, folder)| Env { name: name.clone(), folder: Some(folder.clone()), room: Some(name.clone()) })
        .collect();
    let mut loose: Vec<PathBuf> = folders.filter(|f| !rooms.iter().any(|(_, room)| f.starts_with(room))).collect();
    loose.sort();
    loose.dedup();
    out.extend(loose.into_iter().map(|folder| Env { name: name_of(&folder), folder: Some(folder), room: None }));
    let agents = d.map(|d| d.agents.as_slice()).unwrap_or_default();
    let mut far: Vec<&String> = agents.iter().filter_map(|a| a.agent.room.as_ref()).collect();
    far.extend(d.into_iter().flat_map(|d| &d.runs).map(|v| &v.run.room));
    far.sort();
    far.dedup();
    let far = far.into_iter().filter(|room| !rooms.iter().any(|(name, _)| name == *room));
    out.extend(far.map(|room| Env { name: room.clone(), folder: None, room: Some(room.clone()) }));
    if agents.iter().any(|a| a.agent.room.is_none() && !own(a)) {
        out.push(Env { name: "Other folders".into(), folder: None, room: None });
    }
    out
}

impl Shell {
    pub(super) fn envs(&self) -> Vec<Env> {
        let folders = self.chats.talks.iter().map(|t| t.thread.folder.clone());
        let folders = folders.chain(self.sessions.iter().map(|s| s.launch.folder.clone()));
        let mut all = list(self.brain.data.as_ref(), folders, |a| self.is_own(a));
        for env in &mut all {
            if env.folder.as_deref().is_some_and(|f| self.is_contact_folder(f)) {
                env.name = super::answers::NAME.into();
            }
        }
        all
    }

    /// Whether this is a conversation of this window, which has its place already.
    fn is_own(&self, a: &Seen) -> bool {
        a.session.is_some() && self.chats.talks.iter().any(|t| t.thread.session == a.session)
    }

    fn is_in(&self, folder: &std::path::Path, env: &Env) -> bool {
        match self.room_of(folder) {
            Some(room) => env.room == Some(room),
            None => env.room.is_none() && env.folder.as_deref() == Some(folder),
        }
    }

    /// Its conversations. Those that wait for the person come first, and then the newest.
    pub(super) fn talks_in(&self, env: &Env, settled: bool) -> Vec<&Talk> {
        let mut talks: Vec<&Talk> = self.chats.talks.iter().collect();
        talks.retain(|t| t.thread.settled == settled && self.is_in(&t.thread.folder, env));
        talks.sort_by_key(|t| (t.asks.is_empty(), std::cmp::Reverse(t.thread.used)));
        talks
    }

    pub(super) fn terminals_in(&self, env: &Env) -> Vec<&super::Open> {
        self.sessions.iter().filter(|s| self.is_in(&s.launch.folder, env)).collect()
    }

    /// Its other agents: those on other computers, and those here that this window has not opened itself.
    pub(super) fn agents_in<'a>(&self, d: &'a Overview, env: &Env) -> Vec<&'a Seen> {
        d.agents.iter().filter(|a| env.has_agent(a) && !self.is_own(a)).collect()
    }

    /// The other computers that take part: all of the person's own, and those of others it is shared with.
    pub(super) fn computers_in<'a>(&self, d: &'a Overview, env: &Env) -> Vec<&'a PeerStatus> {
        let Some(room) = &env.room else { return Vec::new() };
        let there = |p: &PeerStatus| {
            let end = format!("@{}", p.name);
            p.mine || p.rooms.contains(room) || d.agents.iter().any(|a| env.has_agent(a) && a.address.ends_with(&end))
        };
        d.peers.iter().filter(|p| there(p)).collect()
    }

    pub(super) fn standing(&self, env: &Env) -> Standing {
        let mut all = Standing::default();
        for talk in self.talks_in(env, false) {
            all.waits += usize::from(!talk.asks.is_empty());
            all.works += usize::from(talk.asks.is_empty() && talk.runs());
        }
        all.waits += self.terminals_in(env).iter().filter(|s| s.calls).count();
        for a in self.brain.data.iter().flat_map(|d| self.agents_in(d, env)) {
            match a.agent.status.state.as_str() {
                "works" => all.works += 1,
                // Only its own person can give what somebody else’s agent waits for.
                "waits" if a.person.is_none() => all.waits += 1,
                _ => {}
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_session_has_an_environment() {
        let folders = || ["/w/game/server", "/w/notes", "/w/notes"].map(PathBuf::from).into_iter();
        let names = |list: &[Env]| list.iter().map(|e| (e.name.clone(), e.key())).collect::<Vec<_>>();
        // Before anything is known of the background program, there are still the folders.
        assert_eq!(names(&list(None, folders(), |_| false))[1], ("notes".into(), "/w/notes".into()));
        let mut d = super::super::preview::sample();
        d.rooms = vec![("game".into(), "/w/game".into())];
        d.agents[2].agent.room = None;
        let all = list(Some(&d), folders(), |_| false);
        let known = [("game", "#game"), ("notes", "/w/notes"), ("site", "#site"), ("Other folders", "")];
        assert_eq!(names(&all), known.map(|(a, b)| (a.to_string(), b.to_string())));
        // Unless it is one of this window, which is listed by its folder.
        assert_eq!(list(Some(&d), folders(), |a| a.agent.room.is_none()).len(), 3);
        let (game, other) = (&all[0], &all[3]);
        assert_eq!(d.agents.iter().filter(|a| game.has_agent(a)).count(), 2);
        assert_eq!(d.agents.iter().filter(|a| other.has_agent(a)).count(), 1);
        assert!(!d.agents.iter().any(|a| all[1].has_agent(a)));
    }

    #[test]
    fn what_goes_on_is_said_in_a_few_words() {
        let words = |waits, works| Standing { waits, works }.words();
        assert_eq!(
            [words(0, 0), words(0, 2), words(1, 0), words(2, 1)],
            ["", "2 working", "1 needs you", "2 need you, 1 working"]
        );
    }
}
