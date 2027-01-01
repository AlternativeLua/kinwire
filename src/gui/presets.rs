//! Who works on something and what each does, kept under a name, so that the next session has it with one press.

use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::talk::Team;
use super::{Place, Shell, parts};
use crate::providers;
use gpui_kit::{
    AnyElement, Context, Div, IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, assets::IconName, div, px,
};
use serde::{Deserialize, Serialize};

const HERE: &str = "@here";
const OUT: &str = "-";
const FREE: &str = "+";
const MOST: usize = 50;
pub const LONGEST: usize = 40;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    /// The agent of the session itself, and what it does beside leading.
    pub agent: String,
    pub own: Option<String>,
    /// The others. This computer is not in it by its name, as that can change.
    pub team: Team,
}

impl Preset {
    pub fn new(name: &str, agent: &str, device: &str, mut team: Team) -> Self {
        let own = team.parts.remove(device);
        Self { name: name.trim().into(), agent: agent.into(), own, team }
    }

    /// The same people for a session with this agent, which may be another one than that of the preset. Then the two change places:
    /// the one of the preset becomes one of the others.
    pub fn team_for(&self, agent: &str, device: &str) -> Team {
        let mut team = self.team.clone();
        let mut own = self.own.clone();
        if self.agent != agent {
            let (first, me) = (format!("{}{HERE}", self.agent), format!("{agent}{HERE}"));
            own = team.parts.remove(&me).filter(|part| part != OUT && part != FREE);
            if team.lead.is_empty() {
                team.lead = first.clone();
            } else if team.lead == me {
                team.lead.clear();
            }
            team.parts.insert(first, self.own.clone().unwrap_or_else(|| FREE.into()));
        }
        team.parts.extend(own.map(|part| (device.to_string(), part)));
        team
    }

    /// Those it names that are not there now. Whoever is left out is missed by nobody.
    pub fn missing(team: &Team, known: &[String]) -> Vec<String> {
        let named = team.parts.iter().filter(|(_, part)| *part != OUT).map(|(key, _)| key);
        let mut all: Vec<&String> =
            named.chain(Some(&team.lead).filter(|l| !l.is_empty())).filter(|k| !known.contains(k)).collect();
        all.sort();
        all.dedup();
        all.into_iter().map(|key| key.strip_suffix(HERE).unwrap_or(key).to_string()).collect()
    }

    /// In a few words, below its name.
    fn about(&self) -> String {
        let name = |key: &str| {
            let agent = key.strip_suffix(HERE).and_then(|a| providers::parse(a).ok());
            agent.map_or_else(|| key.to_string(), |l| l.name())
        };
        let own = providers::parse(&self.agent).map_or_else(|_| self.agent.clone(), |l| l.name());
        let lead = if self.team.lead.is_empty() { own } else { name(&self.team.lead) };
        let others = self.team.parts.iter().filter(|(key, part)| *part != OUT && **key != self.team.lead);
        let others = others.map(|(key, part)| if part == FREE { name(key) } else { format!("{}: {part}", name(key)) });
        std::iter::once(format!("{lead} leads"))
            .chain(others)
            .chain(self.team.servers.iter().cloned())
            .collect::<Vec<_>>()
            .join(". ")
    }
}

/// Puts it in its place, or in that of the one with the same name.
pub fn keep(all: &mut Vec<Preset>, preset: Preset) -> Result<(), String> {
    if preset.name.is_empty() {
        return Err("Give it a name first".into());
    }
    if preset.name.chars().count() > LONGEST || preset.name.chars().any(char::is_control) {
        return Err(format!("A name has up to {LONGEST} letters"));
    }
    let full = all.len() >= MOST;
    match all.iter_mut().find(|p| p.name.to_lowercase() == preset.name.to_lowercase()) {
        Some(known) => *known = preset,
        None if full => return Err(format!("There are {MOST} presets already")),
        None => all.push(preset),
    }
    all.sort_by_key(|p| p.name.to_lowercase());
    Ok(())
}

impl Shell {
    pub(super) fn keep_preset(&mut self, name: &str, team: Team, cx: &mut Context<Self>) -> bool {
        let preset = Preset::new(name, &self.own_login().handle(), &self.device(), team);
        let mut all = self.chats.presets.clone();
        let (good, words) = match keep(&mut all, preset) {
            Err(why) => (false, why),
            Ok(()) => match self.chats.store.set_presets(&all) {
                Ok(()) => {
                    self.chats.presets = all;
                    (true, format!("The preset “{}” is kept", name.trim()))
                }
                Err(error) => (false, format!("Not kept: {error:#}")),
            },
        };
        self.say(good, words);
        cx.notify();
        good
    }

    fn drop_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut all = self.chats.presets.clone();
        all.retain(|p| p.name != name);
        match self.chats.store.set_presets(&all) {
            Ok(()) => {
                self.chats.presets = all;
                self.say(true, format!("The preset “{name}” is gone"));
            }
            Err(error) => self.say(false, format!("Not removed: {error:#}")),
        }
        cx.notify();
    }

    /// Everyone in it works on what begins next, or on the open session from its next message on.
    pub(super) fn use_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(preset) = self.chats.presets.iter().find(|p| p.name == name).cloned() else { return };
        if self.place == Place::New
            && let Ok(login) = providers::parse(&preset.agent)
            && login.provider.path().is_some()
            && login.key() != self.own_login().key()
        {
            self.choose_agent(login, cx);
        }
        let mut team = preset.team_for(&self.own_login().handle(), &self.device());
        let known = self.member_keys();
        let mut missing = Preset::missing(&team, &known);
        if !known.contains(&team.lead) {
            team.lead.clear();
        }
        team.servers.retain(|name| {
            let there = self.chats.servers.iter().any(|s| s.name == *name);
            missing.extend((!there).then(|| name.clone()));
            there
        });
        self.choose_team(|now| *now = team, cx);
        match missing.is_empty() {
            false => self.say(false, format!("“{name}” is set, but not there now: {}", missing.join(", "))),
            true if self.place != Place::New => self.say(true, "Its agent hears of it with your next message".into()),
            true => self.say(true, format!("“{name}” is set")),
        }
        cx.notify();
    }

    /// Beside those who work on it.
    pub(super) fn presets_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let (this, names) = (cx.weak_entity(), self.chats.presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>());
        let button = parts::sign_button("presets", parts::small_sign(IconName::Bookmark), "Presets", false);
        let button = button.tooltip("Roles and computers that you kept under a name");
        let menu = button.dropdown_menu(move |menu, _, _| {
            let none = names.is_empty();
            let menu = names.iter().fold(menu, |menu, name| {
                let (this, to) = (this.clone(), name.clone());
                let item = PopupMenuItem::new(name.clone()).icon(IconName::Bookmark);
                menu.item(item.on_click(move |_, _, cx| drop(this.update(cx, |this, cx| this.use_preset(&to, cx)))))
            });
            let menu = if none { menu } else { menu.separator() };
            let this = this.clone();
            let item = PopupMenuItem::new("Make or change presets…").icon(IconName::Pencil);
            menu.item(item.on_click(move |_, window, cx| drop(this.update(cx, |this, cx| this.open_setup(window, cx)))))
        });
        menu.into_any_element()
    }

    /// In the dialog for who does what: those there are, to take one or remove it.
    pub(super) fn preset_lines(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.chats.presets.is_empty() {
            return None;
        }
        let rows = self.chats.presets.iter().map(|preset| {
            let (name, gone) = (preset.name.clone(), preset.name.clone());
            let id = |what: &str| SharedString::from(format!("{what}-{name}"));
            let about = parts::muted(preset.about()).text_size(super::theme::letters(12.0)).truncate();
            let words = div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(about);
            let trash = parts::icon_button(id("drop-preset"), IconName::Trash, "Remove it");
            let trash = trash.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.drop_preset(&gone, cx);
            }));
            let to = name.clone();
            let row =
                parts::row(id("preset"), false).py(px(6.0)).child(parts::lead(parts::icon(IconName::Bookmark))).child(words);
            row.child(trash)
                .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                    this.use_preset(&to, cx);
                    // The dialog shows what was chosen now.
                    this.open_setup(window, cx);
                }))
                .test_support()
        });
        let rows: Vec<_> = rows.collect();
        Some(div().flex().flex_col().child(parts::section("Presets")).children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(lead: &str, parts: &[(&str, &str)]) -> Team {
        let parts = parts.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        Team { lead: lead.into(), parts, ..Team::default() }
    }

    #[test]
    fn it_fits_a_session_with_the_same_agent_on_a_computer_with_another_name() {
        let chosen = team("", &[("studio", "Build it"), ("desk", "Test what is done"), ("grok@here", "-")]);
        let preset = Preset::new(" Release ", "claude", "studio", chosen);
        assert_eq!((preset.name.as_str(), preset.own.as_deref()), ("Release", Some("Build it")));
        let now = preset.team_for("claude", "tower");
        assert_eq!(now, team("", &[("tower", "Build it"), ("desk", "Test what is done"), ("grok@here", "-")]));
    }

    #[test]
    fn with_another_agent_the_two_change_places() {
        let preset =
            Preset::new("x", "claude", "studio", team("", &[("studio", "Build it"), ("codex@here", "Review the changes")]));
        let now = preset.team_for("codex", "studio");
        assert_eq!(now, team("claude@here", &[("claude@here", "Build it"), ("studio", "Review the changes")]));
        // Where the other one leads already, it is that of the session.
        let preset = Preset::new("x", "claude", "studio", team("codex@here", &[("codex@here", "+")]));
        assert_eq!(preset.team_for("codex", "studio"), team("", &[("claude@here", "+")]));
    }

    #[test]
    fn whoever_is_not_there_is_named() {
        let team = team("rack", &[("desk", "+"), ("grok@here", "Build it"), ("old", "-"), ("studio", "Build it")]);
        assert_eq!(Preset::missing(&team, &["studio".into(), "desk".into()]), ["grok", "rack"]);
    }

    #[test]
    fn one_name_is_one_preset() {
        let mut all = Vec::new();
        let named = |name: &str| Preset::new(name, "claude", "studio", Team::default());
        keep(&mut all, named("b")).unwrap();
        keep(&mut all, named("A")).unwrap();
        keep(&mut all, Preset { own: Some("Build it".into()), ..named("a") }).unwrap();
        assert_eq!(all.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(all[0].own.is_some());
        assert!(keep(&mut all, named("  ")).is_err() && keep(&mut all, named(&"x".repeat(41))).is_err());
    }
}
