//! What one can do by writing a slash: the commands of this window, beside those of the agent.

use super::start::name_of;
use super::suggest::{Offer, rank};
use super::talk::{Item, Mode};
use super::{Place, Shell, signs};
use crate::tui::Tab;
use gpui_kit::{ClipboardItem, Context, Window, assets::IconName};

pub struct Own {
    pub name: &'static str,
    pub about: &'static str,
    pub icon: IconName,
    /// Whether something comes after it.
    more: bool,
    /// Whether it is about a session that is open, and not also about the next one.
    here: bool,
}

const fn own(name: &'static str, about: &'static str, icon: IconName, more: bool, here: bool) -> Own {
    Own { name, about, icon, more, here }
}

pub const ALL: [Own; 19] = [
    own("model", "Choose the model", IconName::Cpu, true, false),
    own("effort", "Choose how long it thinks", IconName::Gauge, true, false),
    own("mode", "Choose what it may do without asking", IconName::Hand, true, false),
    own("lead", "Choose which computer leads", IconName::Crown, true, false),
    own("computers", "Say which computer does what", IconName::Users, false, false),
    own("new", "Start another session here", IconName::SquarePen, false, false),
    own("resume", "Go on with an earlier session", IconName::Clock, false, false),
    own("copy", "Copy the last answer", IconName::Copy, false, true),
    own("changes", "Show or hide what was changed", IconName::FileDiff, false, true),
    own("commit", "Choose files and commit them", IconName::GitCommitHorizontal, false, true),
    own("terminal", "Open or close the terminal below", IconName::SquareTerminal, false, true),
    own("split", "Open a second session beside this", IconName::Columns2, false, false),
    own("rename", "Give this session another name", IconName::Pencil, false, true),
    own("settle", "Put this session aside", IconName::Archive, false, true),
    own("remote", "Go on with this session in the Claude app", IconName::Radio, false, true),
    own("dictate", "Write by speaking", IconName::Mic, false, false),
    own("usage", "See tokens and plan limits", IconName::Gauge, false, false),
    own("overview", "See every environment", IconName::LayoutDashboard, false, false),
    own("settings", "Open the settings", IconName::Settings, false, false),
];

/// The command at the beginning of a text and what comes after it, if it is one of these.
pub fn read(text: &str) -> Option<(&'static Own, &str)> {
    let rest = text.strip_prefix('/')?;
    let (name, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let own = ALL.iter().find(|o| o.name == name)?;
    // A message that only begins like one goes to the agent, such as a path.
    (own.more || more.trim().is_empty()).then_some((own, more.trim()))
}

impl Shell {
    /// Those that make sense where the person is.
    pub(super) fn own_commands(&self) -> Vec<Offer> {
        let open = self.open_talk().is_some();
        let offer = |o: &Own| Offer {
            label: format!("/{}", o.name),
            about: o.about.into(),
            text: format!("/{} ", o.name),
            icon: o.icon,
            runs: !o.more,
        };
        ALL.iter().filter(|o| open || !o.here).filter(|o| super::dictate::THERE || o.name != "dictate").map(offer).collect()
    }

    /// What can come after such a command.
    pub(super) fn after_command(&self, name: &str, wanted: &str) -> Vec<Offer> {
        let options = self.open_talk().map_or(&self.chats.draft.options, |t| &t.thread.options);
        let login = self.open_talk().map_or_else(|| self.draft_login().key(), |t| t.thread.login.clone());
        let models = self.chats.models.get(&login).cloned().unwrap_or_default();
        let offer = |label: String, about: String, value: &str, icon: IconName| Offer {
            label,
            about,
            text: format!("/{name} {value}"),
            icon,
            runs: true,
        };
        let now = |on: bool| if on { "Chosen now".to_string() } else { String::new() };
        let all: Vec<Offer> = match name {
            "model" => models
                .iter()
                .map(|m| {
                    let value = if m.id.is_empty() { "default" } else { &m.id };
                    offer(m.name.clone(), now(m.id == options.model), value, signs::of_model(&format!("{} {}", m.name, m.id)))
                })
                .collect(),
            "effort" => {
                let model = models.iter().find(|m| m.id == options.model);
                let efforts = model.into_iter().flat_map(|m| &m.efforts);
                let all = std::iter::once("default").chain(efforts.map(String::as_str));
                all.map(|e| {
                    let id = if e == "default" { "" } else { e };
                    offer(super::chat_view::effort_name(id), now(id == options.effort), e, signs::of_effort(id))
                })
                .collect()
            }
            "mode" => Mode::ALL
                .into_iter()
                .map(|m| offer(m.name().into(), super::pages::sentence(m.about()), &word_of(m), signs::of_mode(m)))
                .collect(),
            "lead" => {
                let team = self.open_talk().map_or(&self.chats.draft.team, |t| &t.thread.team);
                let d = self.brain.data.as_ref();
                let here = d.map(|d| (d.device.clone(), String::new(), "This computer".to_string()));
                let others = d.into_iter().flat_map(|d| &d.helpers).map(|h| (h.name.clone(), h.name.clone(), h.specs.clone()));
                let all = here.into_iter().chain(others);
                all.map(|(name, lead, about)| {
                    offer(name.clone(), if lead == team.lead { now(true) } else { about }, &name, IconName::Monitor)
                })
                .collect()
            }
            _ => Vec::new(),
        };
        let mut fit: Vec<_> = all
            .into_iter()
            .enumerate()
            .filter_map(|(n, o)| {
                let value = o.text.rsplit(' ').next().unwrap_or_default();
                let best = [rank(&o.label, wanted), rank(value, wanted)].into_iter().flatten().min();
                best.map(|(rank, _)| ((rank, n), o))
            })
            .collect();
        fit.sort_by_key(|(at, _)| *at);
        fit.into_iter().map(|(_, o)| o).collect()
    }

    /// Does what was written, if it is a command of this window. Returns whether it was one.
    pub(super) fn run_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((own, more)) = read(text).filter(|(own, _)| self.open_talk().is_some() || !own.here) else { return false };
        // What is meant is the first that fits, and without a word for it nothing is changed.
        let chosen = self.after_command(own.name, more).into_iter().next();
        let chosen = chosen.map(|o| (o.label, o.text.rsplit(' ').next().unwrap_or_default().to_string()));
        if own.more {
            let Some((label, value)) = chosen.filter(|_| !more.is_empty()) else {
                let words = if more.is_empty() {
                    "Say which one after it".to_string()
                } else {
                    format!("There is no {} called {more}", own.name)
                };
                self.say(false, words);
                cx.notify();
                return true;
            };
            if own.name == "lead" {
                let here = self.brain.data.as_ref().is_some_and(|d| d.device == value);
                self.choose_team(|team| team.lead = if here { String::new() } else { value.clone() }, cx);
                self.clear_words(window, cx);
                self.say(true, format!("{label} leads"));
                return true;
            }
            let id = if value == "default" { String::new() } else { value };
            let login = self.open_talk().map_or_else(|| self.draft_login().key(), |t| t.thread.login.clone());
            let efforts = self.chats.models.get(&login).into_iter().flatten().find(|m| m.id == id).map(|m| m.efforts.clone());
            self.choose_options(
                |o| match own.name {
                    "model" => {
                        if !efforts.unwrap_or_default().contains(&o.effort) {
                            o.effort.clear();
                        }
                        o.model = id;
                    }
                    "effort" => o.effort = id,
                    _ => o.mode = Mode::ALL.into_iter().find(|m| word_of(*m) == id).unwrap_or(o.mode),
                },
                cx,
            );
            self.clear_words(window, cx);
            self.say(true, format!("{}: {label}", super::pages::sentence(own.name)));
            cx.notify();
            return true;
        }
        self.clear_words(window, cx);
        let id = if let Place::Talk(id) = &self.place { id.clone() } else { String::new() };
        match own.name {
            "new" => self.new_session(window, cx),
            "computers" => self.open_setup(window, cx),
            "dictate" => self.dictate(window, cx),
            "resume" => {
                let folder = self.open_talk().map(|t| t.thread.folder.clone()).or(self.chats.draft.folder.clone());
                match folder {
                    Some(folder) => self.earlier(folder, window, cx),
                    None => self.say(false, "Choose a project first".into()),
                }
            }
            "copy" => {
                let items = self.open_talk().map(|t| t.thread.items.as_slice()).unwrap_or_default();
                let said = items.iter().rev().find_map(|i| if let Item::Said { text } = i { Some(text.clone()) } else { None });
                match said {
                    Some(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.say(true, "The last answer is copied".into());
                    }
                    None => self.say(false, "It has not said anything yet".into()),
                }
            }
            "changes" => self.toggle_changes(cx),
            "commit" => self.ask_to_commit(window, cx),
            "terminal" => self.toggle_drawer(window, cx),
            "split" => self.split(window, cx),
            "rename" => self.ask_name(&id, window, cx),
            "settle" => {
                self.settle_talk(&id, cx);
                let name = self.open_talk().map_or_else(String::new, |t| name_of(&t.thread.folder));
                self.say(true, format!("It is under “Settled” in {name}"));
            }
            "remote" => self.follow_talk(&id, true, cx),
            "usage" => self.go(Tab::Usage, window, cx),
            "overview" => self.go(Tab::Overview, window, cx),
            _ => self.open_settings(window, cx),
        }
        cx.notify();
        true
    }

    fn clear_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chats.suggest = None;
        if let Some(words) = self.words() {
            words.text.clear();
        }
        self.empty_composer(window, cx);
    }
}

fn word_of(mode: Mode) -> String {
    mode.name().split(' ').next().unwrap_or_default().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_commands_are_taken() {
        let name = |text: &str| read(text).map(|(own, more)| (own.name, more.to_string()));
        assert_eq!(name("/model haiku"), Some(("model", "haiku".into())));
        assert_eq!(name("/new"), Some(("new", String::new())));
        // These are for the agent.
        for text in ["/new york is large", "/compact", "/usr/bin/env", "new", "/commits", "see /new"] {
            assert!(name(text).is_none(), "{text}");
        }
        let mut words: Vec<_> = Mode::ALL.map(word_of).into();
        words.dedup();
        assert_eq!(words.len(), Mode::ALL.len());
    }
}
