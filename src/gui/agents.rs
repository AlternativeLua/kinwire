//! The coding agents that can work here, and whether Kinwire is a part of each: to add it, to sign in, and to begin with one.

use super::parts::{self, Mark, Tipped as _};
use super::{Front, Shell};
use crate::providers::{self, Kind, Login, Provider};
use crate::{claude, connect};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, IntoElement, ParentElement as _, SharedString, Styled as _,
    TestSupportExt as _, Window, assets::IconName, div, px,
};

/// How an agent stands on this computer.
#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    Missing,
    /// Its app is there, but not the command.
    OnlyApp,
    /// It is there, but its sessions do not take part in anything.
    Alone,
    Connected,
    /// With models on this computer, how many there are.
    Models(usize),
    /// What would start the program that has them.
    Asleep(&'static str),
}

/// Reads files, and asks the programs that run models. That can take a moment.
pub fn look() -> Vec<(Login, Standing)> {
    let login = |provider, account: &str| Login { provider, account: account.into() };
    let each = providers::ALL.iter().flat_map(|provider: &'static Provider| match &provider.kind {
        Kind::Local { start, .. } => {
            let models = provider.models().map(|m| Standing::Models(m.len()));
            vec![(login(provider, ""), models.unwrap_or(Standing::Asleep(start)))]
        }
        _ if provider.only_app() => vec![(login(provider, ""), Standing::OnlyApp)],
        _ if provider.path().is_none() => vec![(login(provider, ""), Standing::Missing)],
        _ => {
            let stands = |l: &Login| match l.provider.hooked() {
                true => connect::connected(l),
                false => l.folder().is_ok_and(|f| claude::has_plugin(&f)),
            };
            let all = provider.logins().into_iter();
            all.map(|l| if stands(&l) { (l, Standing::Connected) } else { (l, Standing::Alone) }).collect()
        }
    });
    each.collect()
}

/// The program that makes an agent of this account sign in.
fn signs_in(provider: &Provider) -> &'static str {
    match provider.id {
        "codex" | "grok" => "Opens it in a terminal. To sign in, follow what it says, or end it and run its login command",
        _ => "Opens it in a terminal, where it asks you to sign in if that is needed",
    }
}

impl Shell {
    /// Looks again at all of them, for whoever opens the settings or has changed something.
    pub(super) fn look_at_agents(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "gui-preview")]
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        let found = cx.background_spawn(async { look() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            super::reach(&this, cx, |this, _, cx| {
                this.chats.agents = Some(found);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// A session with this agent, for its first message.
    fn begin_with(&mut self, login: Login, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session(window, cx);
        (self.chats.draft.options.model, self.chats.draft.options.effort) = Default::default();
        let own = self.login_of(self.chats.draft.folder.as_deref());
        // A model on this computer has to be named, which its menu does.
        self.chats.draft.login = (login.key() != own.key() && !login.provider.is_local()).then_some(login);
        self.ask_models(cx);
        cx.notify();
    }

    fn open_in_terminal(&mut self, login: &Login, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.chats.draft.folder.clone().or_else(|| self.rooms().first().map(|(_, path)| path.clone()));
        let folder = folder.or_else(std::env::home_dir).unwrap_or_else(|| "/".into());
        let args = super::start::arguments(Some(login), &[]);
        let launch = super::Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.front = None;
        self.open_session(launch, login.provider.icon, window, cx);
    }

    /// Adds Kinwire to an agent or takes it out again, which changes that agent’s own settings.
    pub(super) fn connect_agent(&mut self, login: Login, on: bool, cx: &mut Context<Self>) {
        let name = login.name();
        self.say(true, format!("{} {name}…", if on { "Adding Kinwire to" } else { "Taking Kinwire out of" }));
        let done = cx.background_spawn(async move { if on { connect::connect(&login) } else { connect::disconnect(&login) } });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            super::reach(&this, cx, |this, _, cx| {
                match done {
                    Ok(()) if on => this.say(true, format!("Kinwire is part of {name} now. It counts for new sessions")),
                    Ok(()) => this.say(true, format!("Kinwire is no longer part of {name}")),
                    Err(error) => this.say(false, super::pages::sentence(&format!("{error:#}"))),
                }
                this.look_at_agents(cx);
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    /// What is said before Kinwire changes the settings of an agent.
    pub(super) fn connect_dialog(&self, login: &Login, cx: &mut Context<Self>) -> Div {
        let to = login.clone();
        let no = parts::text_button("no", "Not now").on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let yes = parts::primary_button("connect-it", "Add it").icon(IconName::Plus);
        let yes = yes.on_click(cx.listener(move |this, _, window, cx| {
            this.front = None;
            this.open_settings_at(super::settings::AGENTS, window, cx);
            this.connect_agent(to.clone(), true, cx);
        }));
        let words = parts::muted(connect::means(login.provider));
        div().flex().flex_col().child(words).child(div().flex().justify_end().gap_2().pt_6().child(no).child(yes))
    }

    /// A line for each agent, with what there is to do next, and the words it is found by.
    pub(super) fn agent_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        let Some(all) = &self.chats.agents else {
            let line = parts::muted("Looking for agents…").py_2().into_any_element();
            return vec![("agents providers".into(), line)];
        };
        let lines = all.iter().map(|(login, stands)| {
            let provider = login.provider;
            let key = if login.key().is_empty() { "claude".to_string() } else { login.key() };
            let id = |what: &str| SharedString::from(format!("{what}-{key}"));
            let (sign, word, about) = match stands {
                Standing::Missing => (Mark::Empty, "Not installed".to_string(), "Install it, and it can work here as well"),
                Standing::OnlyApp => (Mark::Waits, "Command missing".into(), ""),
                Standing::Alone if provider.hooked() => {
                    (Mark::Waits, "Not connected".into(), "Its sessions run here, but without messages, locks and tasks")
                }
                Standing::Alone => (Mark::Waits, "Without the plugin".into(), "Run in it: /plugin install kinwire@kinwire"),
                Standing::Connected => (Mark::Good, "Connected".into(), "Takes part in messages, locks and tasks"),
                Standing::Models(0) => (Mark::Empty, "No models yet".into(), "Get a model there first"),
                Standing::Models(n) => {
                    let word = if *n == 1 { "1 model".to_string() } else { format!("{n} models") };
                    (Mark::Good, word, "Models on this computer, with Claude Code as the agent")
                }
                Standing::Asleep(_) => (Mark::Empty, "Not running".into(), "Runs models on this computer"),
            };
            let about = match stands {
                Standing::Asleep(start) => format!("{about}. Start it with: {start}"),
                Standing::OnlyApp => format!("The app is here. Kinwire also needs its command, {}", provider.program),
                _ => about.to_string(),
            };
            let words = div().flex().flex_col().flex_1().min_w_0().child(login.name());
            let words = words.child(parts::muted(about.clone()).text_size(px(12.0)).line_height(px(17.0)));
            let site = provider.site;
            let get = || {
                let button = parts::text_button(id("get"), "Get it").icon(IconName::ExternalLink);
                button.on_click(move |_, _, cx: &mut App| cx.open_url(site)).into_any_element()
            };
            let mut does: Vec<AnyElement> = Vec::new();
            match stands {
                Standing::Missing | Standing::OnlyApp | Standing::Asleep(_) => does.push(get()),
                Standing::Alone if provider.hooked() => {
                    let to = login.clone();
                    let button = parts::text_button(id("connect"), "Connect…").icon(IconName::Plus);
                    does.push(
                        button
                            .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                                this.front = Some(Front::Connect(to.clone()));
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                }
                Standing::Connected if provider.hooked() => {
                    let to = login.clone();
                    let button = parts::text_button(id("disconnect"), "Disconnect");
                    does.push(
                        button
                            .on_click(cx.listener(move |this, _, _, cx| this.connect_agent(to.clone(), false, cx)))
                            .into_any_element(),
                    );
                }
                _ => {}
            }
            let there = matches!(stands, Standing::Alone | Standing::Connected);
            if there {
                let to = login.clone();
                let button =
                    parts::icon_button(id("terminal"), IconName::SquareTerminal, "Open in a terminal, for example to sign in");
                does.push(
                    button
                        .on_click(cx.listener(move |this, _, window, cx| this.open_in_terminal(&to, window, cx)))
                        .into_any_element(),
                );
            }
            if there || matches!(stands, Standing::Models(1..)) {
                let to = login.clone();
                let button = parts::icon_button(id("begin"), IconName::SquarePen, "Start a session with it");
                does.push(
                    button
                        .on_click(cx.listener(move |this, _, window, cx| this.begin_with(to.clone(), window, cx)))
                        .into_any_element(),
                );
            }
            let row = parts::row(id("agent-line"), false)
                .py_2()
                .child(parts::agent_icon(provider.icon))
                .child(words)
                .child(parts::state(sign, word.clone()).flex_none())
                .child(div().flex().flex_none().items_center().gap_1().children(does))
                .tipped(if there { signs_in(provider).to_string() } else { provider.site.to_string() });
            let found = format!("{} {word} {about} agent provider ai connect sign in", login.name());
            (found, row.test_support().into_any_element())
        });
        lines.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_has_a_line() {
        let found = look();
        for provider in &providers::ALL {
            assert!(found.iter().any(|(login, _)| login.provider.id == provider.id), "{} is missing", provider.name);
        }
        // In tests nothing is asked that runs on this computer.
        assert!(found.iter().filter(|(l, _)| l.provider.is_local()).all(|(_, s)| matches!(s, Standing::Asleep(_))));
    }
}
