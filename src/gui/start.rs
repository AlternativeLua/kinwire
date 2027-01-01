//! Where sessions are opened and with which agent, and those that run in a terminal: agents that cannot be talked to in
//! another way, and conversations that the person rather goes on with there.

use super::{Open, Place, Shell, parts, theme};
use crate::gui::terminal::pty::Launch;
use crate::gui::terminal::{Terminal, Told};
use crate::providers::{self, Login};
#[cfg(feature = "gui-preview")]
use gpui_kit::App;
use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, AppContext as _, Context, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use std::path::{Path, PathBuf};

/// Whether an agent can be talked to in a conversation, and not only in a terminal.
pub fn converses(login: &Login) -> bool {
    !login.provider.id.is_empty()
}

/// Whether its models can be asked for before a session begins. The others tell them with their first one, or not at all.
pub fn tells_models(login: &Login) -> bool {
    matches!(login.provider.id, "claude" | "codex")
}

/// What `kinwire open` is told. The rest goes to the agent, for example to go on with a conversation.
pub fn arguments(with: Option<&Login>, rest: &[&str]) -> Vec<std::ffi::OsString> {
    let mut args = vec!["open".to_string()];
    if let Some(login) = with {
        let key = login.key();
        args.extend(["--with".into(), if key.is_empty() { login.provider.id.into() } else { key }]);
    }
    args.extend(rest.iter().map(ToString::to_string));
    args.into_iter().map(Into::into).collect()
}

pub fn name_of(folder: &Path) -> String {
    folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Without the folder of the person, which says nothing.
pub fn short(folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let text = match folder.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => folder.display().to_string(),
    };
    crate::tui::view::middle(&text, 46)
}

impl Shell {
    pub(super) fn rooms(&self) -> Vec<(String, PathBuf)> {
        self.brain.data.as_ref().map(|d| d.rooms.clone()).unwrap_or_default()
    }

    pub(super) fn room_of(&self, folder: &Path) -> Option<String> {
        // The nearest one, as a folder can lie in another.
        let around = self.rooms().into_iter().filter(|(_, path)| folder.starts_with(path));
        around.max_by_key(|(_, path)| path.as_os_str().len()).map(|(name, _)| name)
    }

    /// The agent that the project in this folder uses.
    pub(super) fn login_of(&self, folder: Option<&Path>) -> Login {
        let room = folder.and_then(|f| self.room_of(f));
        let data = self.brain.data.as_ref();
        let own = data.zip(room).and_then(|(d, room)| {
            d.room_settings.iter().find(|(r, key, _)| *r == room && key == "account").map(|(.., v)| v.clone())
        });
        let usual = Login { provider: &providers::ALL[0], account: String::new() };
        providers::parse(&own.unwrap_or_default()).unwrap_or(usual)
    }

    pub(super) fn open_session(&mut self, launch: Launch, icon: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.next += 1;
        let id = self.next;
        let name = self.room_of(&launch.folder).map_or_else(|| name_of(&launch.folder), |room| format!("#{room}"));
        let view = cx.new(|cx| Terminal::new(launch.clone(), window, cx));
        let told = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            let looks = this.place == Place::Terminal(id) && window.is_window_active();
            let Some(session) = this.sessions.iter_mut().find(|s| s.id == id) else { return };
            match event {
                // The sign in front of it moves while the agent works, and says nothing here.
                Told::Title(title) => {
                    let title = title.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
                    if session.title == title {
                        return;
                    }
                    session.title = title.into();
                }
                Told::Bell if looks => return,
                Told::Bell => session.calls = true,
                Told::Typed if !session.calls => return,
                Told::Typed => session.calls = false,
                Told::Ended { failed, problem } => {
                    let words = if *failed { "It stopped with an error" } else { "It has ended" };
                    session.over = Some(problem.clone().unwrap_or_else(|| words.into()));
                    if let (false, Some(login)) = (*failed, session.sets_up.clone()) {
                        return this.is_set_up(id, login, window, cx);
                    }
                }
                Told::Again => this.again(id, window, cx),
            }
            cx.notify();
        });
        self.sessions.push(Open {
            id,
            name,
            icon,
            title: String::new(),
            calls: false,
            over: None,
            sets_up: None,
            launch,
            view,
            _told: told,
        });
        self.go_to_session(id, window, cx);
    }

    /// Opens an ended session anew, in the same place.
    fn again(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.sessions.iter().position(|s| s.id == id) else { return };
        let old = self.sessions.remove(at);
        self.open_session(old.launch.clone(), old.icon, window, cx);
        if let Some(mut new) = self.sessions.pop() {
            (new.title, new.sets_up) = (old.title, old.sets_up);
            self.sessions.insert(at, new);
        }
    }

    pub(super) fn session_page(&mut self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = self.sessions.iter().find(|s| s.id == id) else { return div().into_any_element() };
        let place = short(&s.launch.folder);
        let title = div()
            .flex()
            .items_baseline()
            .gap_2()
            .child(div().flex_none().child(s.name.clone()))
            .child(parts::muted(place).min_w_0().truncate().font_weight(gpui_kit::FontWeight::NORMAL).text_size(px(13.0)));
        let close = parts::icon_button("close-session", IconName::X, "Close this session")
            .on_click(cx.listener(move |this, _, window, cx| this.close_session(id, window, cx)));
        let over = s.over.clone().map(|why| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .px(px(parts::EDGE))
                .py_2()
                .border_t_1()
                .border_color(theme::line())
                .child(parts::muted(why).flex_1().min_w_0())
                .child(parts::text_button("again", "Start again").icon(IconName::RotateCcw).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.again(id, window, cx);
                        cx.notify();
                    },
                )))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(parts::header(title, [close.into_any_element()].into_iter().chain(self.side_buttons(cx)).collect()))
            .child(match theme::is_glass() {
                // Programs choose their own greys, which count on a calm ground.
                true => {
                    let well = div().flex().flex_col().flex_1().min_h_0().mx(px(parts::EDGE - 12.0)).mb_3().px(px(12.0));
                    well.py_2().rounded(px(12.0)).bg(theme::well()).child(s.view.clone())
                }
                false => div().flex_1().min_h_0().px(px(parts::EDGE)).pb_3().child(s.view.clone()),
            })
            .children(over)
            .into_any_element()
    }

    #[cfg(feature = "gui-preview")]
    pub(super) fn session_text(&self, cx: &App) -> String {
        let all = self.sessions.last().map(|s| &s.view).into_iter().chain(self.chats.shells.values().map(|(view, _)| view));
        all.map(|view| view.read(cx).text()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_opened_as_the_person_said() {
        let args = |with: Option<&str>, rest: &[&str]| {
            let login = with.map(|w| providers::parse(w).unwrap());
            arguments(login.as_ref(), rest).into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(args(None, &[]), ["open"]);
        assert_eq!(args(Some("claude"), &["--resume", "s-1"]), ["open", "--with", "claude", "--resume", "s-1"]);
        assert_eq!(args(Some("codex/work"), &[]), ["open", "--with", "codex/work"]);
    }
}
