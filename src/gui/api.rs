//! Accounts that are paid for by use, with an API key instead of a plan: adding one and taking it away again.

use super::parts::{self, Mark};
use super::{Front, Shell, theme};
use crate::providers::{self, Login, Provider};
use crate::{keys, setup};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _,
        input::{Input, InputEvent, InputState},
    },
    div, px,
};

/// A key that is being added.
pub struct Adding {
    provider: &'static Provider,
    name: Entity<InputState>,
    key: Entity<InputState>,
    problem: String,
    busy: bool,
}

impl Adding {
    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        // Never the key, not even here.
        format!("key for {}, {:?}", self.provider.id, self.problem)
    }
}

/// The first name that is not taken.
fn free_name(provider: &'static Provider) -> String {
    let taken = |name: &str| Login { provider, account: name.into() }.folder().is_ok_and(|f| f.exists());
    let more = (2..).map(|n| format!("api-{n}"));
    std::iter::once("api".to_string()).chain(more).take(50).find(|name| !taken(name)).unwrap_or_default()
}

impl Shell {
    pub(super) fn ask_for_key(&mut self, login: Option<Login>, window: &mut Window, cx: &mut Context<Self>) {
        let provider = login.as_ref().map_or(&providers::ALL[0], |l| l.provider);
        let name = login.map_or_else(|| free_name(provider), |l| l.account);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste it here"));
        for field in [&name, &key] {
            cx.subscribe_in(field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_key(window, cx);
                }
            })
            .detach();
        }
        key.update(cx, |key, cx| key.focus(window, cx));
        self.front = Some(Front::Key(Adding { provider, name, key, problem: String::new(), busy: false }));
        cx.notify();
    }

    fn add_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Key(adding)) = &mut self.front else { return };
        if adding.busy {
            return;
        }
        let login = Login { provider: adding.provider, account: adding.name.read(cx).value().trim().to_string() };
        let key = adding.key.read(cx).value().to_string();
        (adding.busy, adding.problem) = (true, String::new());
        let tries = self.chats.engine.stand_in.is_some();
        let done = cx.background_spawn(async move {
            anyhow::ensure!(!tries, "Nothing is kept in a preview");
            keys::add(&login, &key)?;
            // Without it the account works as well, only for itself.
            let alone = (!setup::takes_part(&login)).then(|| match login.provider.is_claude() {
                true => setup::plugin(&login),
                false => crate::connect::connect(&login),
            });
            anyhow::Ok((login, alone.and_then(Result::err)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            super::reach(&this, cx, |this, window, cx| {
                match done {
                    Ok((login, alone)) => {
                        let name = login.name();
                        match alone {
                            None => this.say(true, format!("{name} is ready. Choose it beside the model")),
                            Some(_) => this.say(false, format!("{name} is ready, but Kinwire is not part of it yet")),
                        }
                        this.look_at_agents(cx);
                        this.look_for_logins(cx);
                        if matches!(this.front, Some(Front::Key(_))) {
                            this.front = None;
                            this.open_settings_at(super::settings::ACCOUNTS, window, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(Front::Key(adding)) = &mut this.front {
                            (adding.busy, adding.problem) = (false, super::pages::sentence(&format!("{error:#}")));
                        }
                    }
                }
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    pub(super) fn key_dialog(&self, adding: &Adding, cx: &mut Context<Self>) -> Div {
        let (provider, busy) = (adding.provider, adding.busy);
        let agents = providers::ALL.iter().filter(|p| keys::takes(p)).map(|p| {
            let there = p.path().is_some() || self.chats.engine.stand_in.is_some();
            let button = parts::text_button(SharedString::from(format!("key-for-{}", p.id)), p.name).disabled(!there || busy);
            let button = gpui_kit::component::Selectable::selected(button, p.id == provider.id);
            button.on_click(cx.listener(move |this, _, window, cx| {
                if let Some(Front::Key(adding)) = &mut this.front {
                    (adding.provider, adding.problem) = (p, String::new());
                    let name = free_name(p);
                    adding.name.clone().update(cx, |line, cx| line.set_value(name, window, cx));
                }
                cx.notify();
            }))
        });
        let (maker, site) = keys::maker(provider);
        let get = parts::text_button("get-key", format!("Get one from {maker}")).icon(IconName::ExternalLink);
        let get = get.on_click(move |_, _, cx: &mut App| cx.open_url(site));
        let kept = match (provider.id, cfg!(target_os = "macos")) {
            ("codex", _) => "Codex keeps the key itself, in the folder of this account.",
            (_, true) => "The key is kept in the keychain of this Mac.",
            _ => "The key is kept in the keyring of this computer.",
        };
        let about = format!(
            "Every message of a session with this account is paid for by use, and {maker} sends you the bill. {kept} Kinwire never \
             switches to it by itself unless you turn that on."
        );
        let label = |text: &'static str| parts::muted(text).text_size(theme::letters(12.0)).pt_4().pb_1();
        let problem = (!adding.problem.is_empty()).then(|| {
            let line = div().flex().items_start().gap_2().pt_3().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
            line.child(div().flex_1().min_w_0().child(adding.problem.clone()))
        });
        let add = parts::primary_button("add-key", if busy { "One moment…" } else { "Add key" }).disabled(busy);
        let add = add.on_click(cx.listener(|this, _, window, cx| this.add_key(window, cx)));
        div()
            .flex()
            .flex_col()
            .child(parts::muted(about))
            .child(label("Agent"))
            .child(div().flex().gap_1().ml(px(-parts::INSET)).children(agents))
            .child(label("Name of the account"))
            .child(Input::new(&adding.name).id("key-name").aria_label("Name of the account"))
            .child(label("API key"))
            .child(Input::new(&adding.key).id("key-itself").aria_label("API key"))
            .children(problem)
            .child(div().flex().items_center().justify_between().pt_6().child(div().ml(px(-parts::INSET)).child(get)).child(add))
    }

    fn remove_key(&mut self, login: Login, cx: &mut Context<Self>) {
        let name = login.name();
        let done = cx.background_spawn(async move { keys::remove(&login) });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            super::reach(&this, cx, |this, _, cx| {
                match done {
                    Ok(()) => this.say(true, format!("The key of {name} is gone here. It works elsewhere until you revoke it")),
                    Err(error) => this.say(false, super::pages::sentence(&format!("{error:#}"))),
                }
                this.look_at_agents(cx);
                this.look_for_logins(cx);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// The accounts with a key, and the way to another one. Each with the words it is found by.
    pub(super) fn key_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        let about = "Sessions with an API key are paid for by use, and need no plan.";
        let words = div().flex().flex_col().child("API keys");
        let words = words.child(parts::muted(about).font_weight(gpui_kit::FontWeight::NORMAL).text_size(theme::letters(12.0)));
        let head = div().pt_1().pb_1().font_weight(gpui_kit::FontWeight::MEDIUM).child(words).into_any_element();
        let mut lines = vec![(format!("API keys tokens pay by use {about}"), head)];
        for (login, _) in self.chats.agents.iter().flatten().filter(|(login, _)| keys::is_keyed(login)) {
            let id = |what: &str| SharedString::from(format!("{what}-{}", login.key()));
            let (other, gone) = (login.clone(), login.clone());
            let other = parts::text_button(id("other-key"), "Replace…")
                .on_click(cx.listener(move |this, _, window, cx| this.ask_for_key(Some(other.clone()), window, cx)));
            let gone = parts::icon_button(id("remove-key"), IconName::Trash, "Remove the key from this computer")
                .on_click(cx.listener(move |this, _, _, cx| this.remove_key(gone.clone(), cx)));
            let row = parts::row(id("key-line"), false).py_2().child(parts::agent_icon(login.provider.icon));
            let row = row.child(div().flex_1().min_w_0().truncate().child(login.name())).child(other).child(gone);
            lines.push((format!("{} API key account", login.name()), row.test_support().into_any_element()));
        }
        let add = parts::text_button("new-key", "Add an API key").icon(IconName::KeyRound);
        let add = add.on_click(cx.listener(|this, _, window, cx| this.ask_for_key(None, window, cx)));
        lines.push(("add API key token".into(), div().flex().pt_1().ml(px(-parts::INSET)).child(add).into_any_element()));
        lines
    }
}

/// $0.42, or that it is less than a cent.
pub fn money(dollars: f64) -> String {
    match dollars {
        d if d <= 0.0 => "$0.00".into(),
        d if d < 0.01 => "under $0.01".into(),
        d => format!("${d:.2}"),
    }
}

/// What something has used: tokens, and what they cost where they are paid for one by one. With what stands behind it in words.
pub fn spent_words(spent: &super::talk::Spent, login: &str) -> Option<(String, String)> {
    let short = crate::tui::view::short;
    if spent.tokens() == 0 {
        return None;
    }
    let login = providers::parse(login).ok()?;
    let parts = [(spent.input, "read"), (spent.cached, "read again, which costs less"), (spent.output, "written")];
    let parts = parts.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{} {what}", short(*n)));
    let mut about = format!("Tokens: {}", parts.collect::<Vec<_>>().join(", "));
    let mut words = format!("{} tokens", short(spent.tokens()));
    if spent.dollars > 0.0 && !login.provider.is_local() {
        let cost = money(spent.dollars);
        match keys::is_keyed(&login) {
            true => {
                words = format!("{words}, {cost}");
                about = format!("{about}\nAn estimate by the agent. The bill can differ a little");
            }
            false => about = format!("{about}\nYour plan covers it. With an API key it would cost about {cost}"),
        }
    }
    Some((words, about))
}

/// A quiet line of it, with the rest in its tooltip.
pub fn spent_line(id: &'static str, spent: &super::talk::Spent, login: &str) -> Option<AnyElement> {
    if !theme::look().tokens {
        return None;
    }
    let (words, about) = spent_words(spent, login)?;
    let line = parts::figures(div().flex_none().text_color(theme::muted()).text_size(theme::letters(12.0)).child(words));
    Some(parts::told(id, line, about).test_support().into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::talk::Spent;

    #[test]
    fn costs_are_said_only_to_who_pays_them() {
        assert_eq!([0.0, 0.004, 0.416, 12.0].map(money), ["$0.00", "under $0.01", "$0.42", "$12.00"]);
        let spent = Spent { input: 1_000, cached: 80_000, output: 3_000, dollars: 0.42 };
        let (words, about) = spent_words(&spent, "").unwrap();
        assert!(!words.contains('$') && about.contains("about $0.42") && about.contains("Your plan"), "{words} {about}");
        let (words, about) = spent_words(&spent, "ollama/qwen3").unwrap();
        assert!(!words.contains('$') && !about.contains('$'), "{words} {about}");
        assert!(spent_words(&Spent::default(), "").is_none());
    }
}
