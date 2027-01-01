//! The coding agents that can work here, and whether Kinwire is a part of each: to add it, to sign in, and to begin with one.

use super::parts::{self, Mark, Tipped as _};
use super::{Front, Place, Shell};
use crate::providers::{self, Kind, Login, Provider};
use crate::{connect, setup};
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
            let all = provider.logins().into_iter();
            all.map(|l| if setup::takes_part(&l) { (l, Standing::Connected) } else { (l, Standing::Alone) }).collect()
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
        self.choose_agent(login, cx);
    }

    /// The agent of the next session.
    pub(super) fn choose_agent(&mut self, login: Login, cx: &mut Context<Self>) {
        (self.chats.draft.options.model, self.chats.draft.options.effort) = Default::default();
        let own = self.login_of(self.chats.draft.folder.as_deref());
        // A model on this computer has to be named, which its menu does.
        self.chats.draft.login = (login.key() != own.key() && !login.provider.is_local()).then_some(login);
        self.ask_models(cx);
        cx.notify();
    }

    /// The one a session would begin in, so that no other folder turns up among the projects.
    fn some_project(&self) -> std::path::PathBuf {
        let folder = self.chats.draft.folder.clone().or_else(|| self.rooms().first().map(|(_, path)| path.clone()));
        folder.or_else(std::env::home_dir).unwrap_or_else(|| "/".into())
    }

    fn open_in_terminal(&mut self, login: &Login, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.some_project();
        let args = super::start::arguments(Some(login), &[]);
        let launch = super::Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.front = None;
        self.open_session(launch, login.provider.icon, window, cx);
    }

    /// Takes Kinwire out of an agent again, which changes that agent’s own settings.
    fn disconnect_agent(&mut self, login: Login, cx: &mut Context<Self>) {
        let name = login.name();
        self.say(true, format!("Taking Kinwire out of {name}…"));
        let done = cx.background_spawn(async move { connect::disconnect(&login) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            super::reach(&this, cx, |this, _, cx| {
                match done {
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

    /// What will happen, before any of it does.
    pub(super) fn setup_agent_dialog(&self, login: &Login, steps: &[String], cx: &mut Context<Self>) -> Div {
        let to = login.clone();
        let no = parts::text_button("no", "Not now").on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let yes = parts::primary_button("set-it-up", "Set up").on_click(cx.listener(move |this, _, window, cx| {
            this.set_up(to.clone(), window, cx);
        }));
        let steps = steps.iter().enumerate().map(|(n, step)| {
            let number = parts::muted(format!("{}", n + 1)).w(px(12.0)).flex_none();
            div().flex().gap_2().child(number).child(div().flex_1().min_w_0().child(step.clone()))
        });
        let after = parts::muted("You see each step as it happens. Then a session with it opens.").pt_2();
        let buttons = div().flex().justify_end().gap_2().pt_6().child(no).child(yes);
        div().flex().flex_col().gap_2().children(steps.collect::<Vec<_>>()).child(after).child(buttons)
    }

    /// Runs in a terminal of the window, as the installer and the sign-in may ask something.
    fn set_up(&mut self, login: Login, window: &mut Window, cx: &mut Context<Self>) {
        let key = if login.key().is_empty() { login.provider.id.to_string() } else { login.key() };
        let args = ["connect", key.as_str(), "--yes"].map(Into::into).into();
        let folder = self.some_project();
        let launch = super::Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.front = None;
        self.open_session(launch, login.provider.icon, window, cx);
        if let Some(session) = self.sessions.last_mut() {
            session.title = format!("Set up {}", login.name());
            session.sets_up = Some(login);
        }
    }

    /// It went well, so the first session with it is next, unless the person went on to something else.
    pub(super) fn is_set_up(&mut self, id: u64, login: Login, window: &mut Window, cx: &mut Context<Self>) {
        let waits = self.place == Place::Terminal(id) && self.front.is_none();
        self.look_at_agents(cx);
        self.look_for_logins(cx);
        self.say(true, format!("{} is ready", login.name()));
        if waits {
            self.end_session(id, window, cx);
            self.begin_with(login, window, cx);
        }
        cx.notify();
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
                Standing::Missing => (Mark::Empty, "Not set up".to_string(), "Kinwire can get it for you"),
                Standing::OnlyApp => {
                    (Mark::Waits, "Not set up".into(), "Its app is here. Kinwire also needs its command, and can get it")
                }
                Standing::Alone => {
                    (Mark::Waits, "Not connected".into(), "Its sessions run here, but without messages, locks and tasks")
                }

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
                _ => about.to_string(),
            };
            let words = div().flex().flex_col().flex_1().min_w_0().child(login.name());
            let words = words.child(
                parts::muted(about.clone()).text_size(super::theme::letters(12.0)).line_height(super::theme::letters(17.0)),
            );
            let site = provider.site;
            let get = || {
                let button = parts::text_button(id("get"), "Get it").icon(IconName::ExternalLink);
                button.on_click(move |_, _, cx: &mut App| cx.open_url(site)).into_any_element()
            };
            let mut does: Vec<AnyElement> = Vec::new();
            match stands {
                Standing::Asleep(_) => does.push(get()),
                Standing::Missing | Standing::OnlyApp | Standing::Alone => {
                    let to = login.clone();
                    let button = parts::text_button(id("set-up"), "Set up…").icon(IconName::Plus);
                    does.push(
                        button
                            .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                                this.front = Some(Front::SetUp(to.clone(), setup::steps(&to)));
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
                            .on_click(cx.listener(move |this, _, _, cx| this.disconnect_agent(to.clone(), cx)))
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
                .child(parts::agent_icon(provider.icon).h(px(20.0)).self_start())
                .child(words)
                .child(parts::state(sign, word.clone()).flex_none())
                .child(div().flex().flex_none().items_center().gap_1().mr(px(-parts::ICON_INSET)).children(does))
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
