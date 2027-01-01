//! The agent that answers for this computer. Whoever writes to the computer by its name reaches it: the person, their agents here
//! and those on their other computers. Its session begins when something comes, and goes on as one conversation.

use super::Shell;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts;
use super::talk::{Options, Talk, Thread, Words};
use crate::ipc::Request;
use crate::providers;
use crate::tui::Act;
use crate::wire::{CONTACT, new_id};
use gpui_kit::{AnyElement, Context, Div, IntoElement, ParentElement as _, Styled as _, assets::IconName, div, px};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What stands in the lists in place of its folder.
pub const NAME: &str = "Messages";
/// Before it is tried again, where the agent could not begin.
const AGAIN: Duration = Duration::from_secs(300);

/// Whether an agent asks only to use one of the tools that write and read messages. Each agent names them in its own way.
pub fn only_writes(raw: &Value) -> bool {
    let call = &raw["toolCall"];
    let names = [&raw["tool_name"], &call["rawInput"]["tool_name"]];
    names.iter().filter_map(|n| n.as_str()).any(|name| {
        let own = name.starts_with("mcp__plugin_kinwire_kinwire__")
            || name.starts_with("mcp__kinwire__")
            || name.starts_with("kinwire__");
        own && matches!(name.rsplit("__").next(), Some("send" | "who" | "inbox"))
    })
}

fn brief(device: &str, projects: &[(String, PathBuf)]) -> String {
    let projects = projects.iter().map(|(name, path)| format!("{name} in {}", path.display())).collect::<Vec<_>>().join("; ");
    let projects = if projects.is_empty() { String::new() } else { format!(" The projects here: {projects}.") };
    format!(
        "[From Kinwire] You answer for the computer {device}. Your user, their agents and their other computers write to it by its name, \
         and you get what they write. Answer with the kinwire `send` tool and `reply_to`. You can write to others by yourself as well: \
         `who` shows them.{projects} Look into them where that helps to answer, and change nothing in them yourself. For work on one of \
         them, give it to an agent with `hand_out`, with `agent` and `project`. Messages come to you by themselves. One waits already, \
         so answer it now: it stands here, or `inbox` shows it."
    )
}

impl Shell {
    fn contact_folder(&self) -> Option<PathBuf> {
        self.link.as_ref().map(|l| l.home.path().join(CONTACT))
    }

    pub(super) fn is_contact_folder(&self, folder: &Path) -> bool {
        self.contact_folder().is_some_and(|f| f == folder)
    }

    /// Begins its session if something waits for it. The background program knows it by its folder.
    pub(super) fn answer_for_computer(&mut self, cx: &mut Context<Self>) {
        let (Some(d), Some(folder)) = (&self.brain.data, self.contact_folder()) else { return };
        let Some(login) = Some(&d.settings.contact).filter(|c| !c.is_empty()).and_then(|c| providers::parse(c).ok()) else {
            return;
        };
        let (waits, device, key) = (d.contact_waits, d.device.clone(), login.key());
        let at = self.chats.talks.iter().position(|t| t.thread.contact && t.thread.login == key);
        // One that is open gets what comes by itself.
        if at.is_some_and(|at| self.chats.talks[at].orders.is_some()) {
            return;
        }
        if !waits || self.chats.answered.is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        self.chats.answered = Some(Instant::now());
        use std::os::unix::fs::DirBuilderExt as _;
        if let Err(error) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder) {
            return self.say(false, format!("Nobody could answer for this computer: {error}"));
        }
        let id = match at {
            Some(at) => self.chats.talks[at].thread.id.clone(),
            None => {
                let id = new_id("t");
                let options = Options { mode: self.look.help_mode, ..Options::default() };
                let title = "Messages for this computer".into();
                let thread = Thread {
                    id: id.clone(),
                    title,
                    folder,
                    login: key,
                    options,
                    helps: true,
                    contact: true,
                    ..Thread::default()
                };
                self.chats.talks.push(Talk { thread, ..Talk::default() });
                id
            }
        };
        let words = Words::from(brief(&device, &self.rooms()).as_str());
        if let Some(talk) = self.chats.talk_mut(&id) {
            talk.hear(&format!("Somebody wrote to {device}, so its agent for messages begins"));
        }
        self.send_words(&id, &words, false, cx);
    }

    /// Which agent that is, in the settings.
    pub(super) fn contact_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = &self.brain.data else { return div().into_any_element() };
        let now = d.settings.contact.clone();
        let named = |name: &str| providers::parse(name).map_or_else(|_| name.to_string(), |l| l.name());
        let models = self.chats.logins.iter().flatten().filter(|l| l.provider.is_local()).map(|l| l.handle());
        let all: Vec<String> = std::iter::once(String::new()).chain(d.has.iter().cloned()).chain(models).collect();
        let label = if now.is_empty() { "Nobody".into() } else { named(&now) };
        let this = cx.weak_entity();
        let button = parts::text_button("contact", label).dropdown_caret(true);
        let menu = button.dropdown_menu(move |menu, _, _| {
            all.iter().fold(menu, |menu, name| {
                let label = if name.is_empty() { "Nobody".into() } else { named(name) };
                let (this, name) = (this.clone(), name.clone());
                let sign = providers::parse(&name).ok().filter(|_| !name.is_empty()).map_or("", |l| l.provider.icon);
                let item = PopupMenuItem::new(label.clone()).agent(sign).checked(name == now);
                menu.item(item.on_click(move |_, window, cx| {
                    let said = if name.is_empty() {
                        "Nobody answers for this computer".into()
                    } else {
                        format!("{label} answers for this computer")
                    };
                    let request = Request::Configure { key: CONTACT.into(), value: name.clone() };
                    let _ = this.update(cx, |this, cx| {
                        this.chats.answered = None;
                        this.act(|_| vec![Act::Call(request, said)], window, cx);
                    });
                }))
            })
        });
        menu.into_any_element()
    }

    /// Who answers for a computer, in the dialog about it, and a way to write to them.
    pub(super) fn contact_line(&self, name: &str, contact: &str, cx: &mut Context<Self>) -> Div {
        let here = self.brain.data.as_ref().is_some_and(|d| d.device == name);
        let who = match (providers::parse(contact).ok().filter(|_| !contact.is_empty()), here) {
            (Some(login), _) => format!("{} answers", login.name()),
            (_, true) => "Nobody answers for it".into(),
            (_, false) => "Nobody answers for it. Choose an agent in the settings there".into(),
        };
        let to = format!("{CONTACT}@{name}");
        let write = (!contact.is_empty()).then(|| {
            let button = parts::text_button("write-to-computer", "Write to it").icon(IconName::MessageCircle);
            button.on_click(cx.listener(move |this, _, window, cx| this.go_to_agent(&to, window, cx)))
        });
        let label = parts::muted("Messages").flex_none().w(px(104.0));
        let line = div().flex().items_center().gap_2().py(px(3.0)).child(label).child(div().flex_1().min_w_0().child(who));
        line.children(write).children(here.then(|| self.contact_menu(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_messages_go_without_a_question() {
        assert!(only_writes(&json!({ "tool_name": "mcp__plugin_kinwire_kinwire__send" })));
        assert!(only_writes(&json!({ "toolCall": { "title": "use_tool", "rawInput": { "tool_name": "kinwire__who" } } })));
        for not in ["Bash", "mcp__plugin_kinwire_kinwire__hand_out", "mcp__other_kinwire__send", "send"] {
            assert!(!only_writes(&json!({ "tool_name": not })), "{not}");
        }
        let text = brief("desk", &[("game".into(), "/work/game".into())]);
        assert!(text.contains("the computer desk") && text.contains("game in /work/game") && !text.contains("  "), "{text}");
    }
}
