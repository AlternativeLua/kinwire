//! Starting a session: where, with which agent, and what it should do first.

use super::{Front, Open, Place, Shell, parts, theme};
use crate::gui::terminal::pty::Launch;
use crate::gui::terminal::{Terminal, Told};
use crate::providers::{self, Login};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Styled as _, Subscription, TestSupportExt as _, Window,
    component::{
        Sizable as _,
        button::Button,
        input::{InputEvent, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::{Path, PathBuf};

pub struct Start {
    folder: Option<PathBuf>,
    /// Another agent than the project's own.
    with: Option<Login>,
    /// Every one there is on this computer, once they are known.
    logins: Option<Vec<Login>>,
    first: Entity<TextareaState>,
    _enter: Subscription,
}

impl Start {
    pub fn text(&self, cx: &App) -> String {
        self.first.read(cx).value().to_string()
    }
}

/// Whether an agent takes its first message when it is opened.
fn takes_a_message(login: &Login) -> bool {
    !matches!(login.provider.id, "grok" | "antigravity")
}

/// What `kinwire open` is told.
fn arguments(with: Option<&Login>, first: &str) -> Vec<std::ffi::OsString> {
    let mut args = vec!["open".to_string()];
    if let Some(login) = with {
        let key = login.key();
        args.extend(["--with".into(), if key.is_empty() { login.provider.id.into() } else { key }]);
    }
    let first = first.trim();
    if !first.is_empty() {
        // One that begins with a dash is still a message and no option.
        args.push(if first.starts_with('-') { format!(" {first}") } else { first.into() });
    }
    args.into_iter().map(Into::into).collect()
}

fn name_of(folder: &Path) -> String {
    folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Without the folder of the person, which says nothing.
fn short(folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let text = match folder.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => folder.display().to_string(),
    };
    crate::tui::view::middle(&text, 46)
}

impl Shell {
    fn rooms(&self) -> Vec<(String, PathBuf)> {
        self.brain.data.as_ref().map(|d| d.rooms.clone()).unwrap_or_default()
    }

    fn room_of(&self, folder: &Path) -> Option<String> {
        // The nearest one, as a folder can lie in another.
        let around = self.rooms().into_iter().filter(|(_, path)| folder.starts_with(path));
        around.max_by_key(|(_, path)| path.as_os_str().len()).map(|(name, _)| name)
    }

    /// The agent that the project in this folder uses.
    fn login_of(&self, folder: Option<&Path>) -> Login {
        let room = folder.and_then(|f| self.room_of(f));
        let data = self.brain.data.as_ref();
        let own = data.zip(room).and_then(|(d, room)| {
            d.room_settings.iter().find(|(r, key, _)| *r == room && key == "account").map(|(.., v)| v.clone())
        });
        let usual = Login { provider: &providers::ALL[0], account: String::new() };
        providers::parse(&own.unwrap_or_default()).unwrap_or(usual)
    }

    pub(super) fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.front, Some(Front::Start(_))) {
            return;
        }
        let rooms = self.rooms();
        let here = match self.place {
            Place::Session(id) => self.sessions.iter().find(|s| s.id == id).map(|s| s.launch.folder.clone()),
            Place::Page => None,
        };
        let shown = self.brain.only();
        let shown = rooms.iter().find(|(name, _)| shown.contains(name)).or(rooms.first()).map(|(_, path)| path.clone());
        let folder = here.or_else(|| self.last_folder.clone()).or(shown);
        let begun = std::mem::take(&mut self.begun);
        let first = cx.new(|cx| {
            let area = TextareaState::new(window, cx).auto_grow(4, 10).submit_on_enter(true);
            area.placeholder("What should it do? You can also tell it later").default_value(begun)
        });
        let enter = cx.subscribe_in(&first, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.start_session(window, cx);
            }
        });
        first.update(cx, |first, cx| first.focus(window, cx));
        self.front = Some(Front::Start(Start { folder, with: None, logins: None, first, _enter: enter }));
        // Asks the programs that run models here, which can take a moment.
        let found = cx.background_spawn(async {
            let installed = providers::ALL.iter().filter(|p| p.path().is_some());
            installed.flat_map(|p| p.logins()).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let logins = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Front::Start(start)) = &mut this.front {
                    start.logins = Some(logins);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose project folder".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else { return };
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(Front::Start(start)) = &mut this.front {
                    start.folder = paths.into_iter().next();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn start_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Start(start)) = &self.front else { return };
        let Some(folder) = start.folder.clone() else { return };
        let login = start.with.clone().unwrap_or_else(|| self.login_of(Some(&folder)));
        let first = if takes_a_message(&login) { start.text(cx) } else { String::new() };
        let args = arguments(start.with.as_ref(), &first);
        self.front = None;
        self.last_folder = Some(folder.clone());
        let launch = Launch { program: self.program.clone(), args, folder, path: self.path.clone() };
        self.open_session(launch, login.provider.icon, window, cx);
    }

    fn open_session(&mut self, launch: Launch, icon: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.next += 1;
        let id = self.next;
        let name = self.room_of(&launch.folder).map_or_else(|| name_of(&launch.folder), |room| format!("#{room}"));
        let view = cx.new(|cx| Terminal::new(launch.clone(), window, cx));
        let told = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            let looks = this.place == Place::Session(id) && window.is_window_active();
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
                }
                Told::Again => this.again(id, window, cx),
            }
            cx.notify();
        });
        self.sessions.push(Open { id, name, icon, title: String::new(), calls: false, over: None, launch, view, _told: told });
        self.go_to_session(id, window, cx);
    }

    /// Opens an ended session anew, in the same place and without its first message.
    fn again(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.sessions.iter().position(|s| s.id == id) else { return };
        let old = self.sessions.remove(at);
        let mut launch = old.launch.clone();
        let with = launch.args.get(1).is_some_and(|a| a == "--with");
        launch.args.truncate(if with { 3 } else { 1 });
        self.open_session(launch, old.icon, window, cx);
        if let Some(new) = self.sessions.pop() {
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
        let close = parts::icon_button("close-session", gpui_kit::assets::IconName::X, "Close this session")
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
                .child(parts::text_button("again", "Start again").on_click(cx.listener(move |this, _, window, cx| {
                    this.again(id, window, cx);
                    cx.notify();
                })))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(parts::header(title, vec![close.into_any_element()]))
            .child(div().flex_1().min_h_0().px(px(parts::EDGE)).pb_3().child(s.view.clone()))
            .children(over)
            .into_any_element()
    }

    pub(super) fn start_dialog(&self, start: &Start, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let rooms = self.rooms();
        let login = start.with.clone().unwrap_or_else(|| self.login_of(start.folder.as_deref()));
        let own = self.login_of(start.folder.as_deref());
        let room = start.folder.as_deref().and_then(|f| self.room_of(f));

        let label = match (&start.folder, &room) {
            (Some(folder), Some(room)) => format!("#{room}  {}", short(folder)),
            (Some(folder), None) => short(folder),
            (None, _) => "Choose a folder…".into(),
        };
        let chosen = start.folder.clone();
        let where_to = this.clone();
        let folders = Button::new("start-folder").small().w_full().label(label).dropdown_caret(true).dropdown_menu(
            move |mut menu, _, _| {
                for (name, path) in &rooms {
                    let (this, path) = (where_to.clone(), path.clone());
                    let here = chosen.as_ref() == Some(&path);
                    menu = menu.item(PopupMenuItem::new(format!("#{name}  {}", short(&path))).checked(here).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                if let Some(Front::Start(start)) = &mut this.front {
                                    start.folder = Some(path.clone());
                                }
                                cx.notify();
                            });
                        },
                    ));
                }
                let this = where_to.clone();
                let menu = if rooms.is_empty() { menu } else { menu.separator() };
                menu.item(PopupMenuItem::new("Another folder…").on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_folder(window, cx));
                }))
            },
        );

        let (logins, with) = (start.logins.clone(), start.with.clone());
        let usual = format!("{} (as the project says)", own.label());
        let label = if start.with.is_none() { usual.clone() } else { login.label() };
        let agents =
            Button::new("start-agent").small().w_full().label(label).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                let choose = |login: Option<Login>| {
                    let this = this.clone();
                    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(Front::Start(start)) = &mut this.front {
                                start.with = login.clone();
                            }
                            cx.notify();
                        });
                    }
                };
                let first = PopupMenuItem::new(usual.clone()).checked(with.is_none()).on_click(choose(None));
                let mut menu = menu.item(first).separator();
                if logins.is_none() {
                    menu = menu.item(PopupMenuItem::new("Looking for agents…").disabled(true));
                }
                for login in logins.iter().flatten() {
                    let here = with.as_ref() == Some(login);
                    let item = PopupMenuItem::new(login.label()).checked(here).on_click(choose(Some(login.clone())));
                    menu = menu.item(item);
                }
                menu.scrollable(true).max_h(px(360.0))
            });

        let field = |label: &'static str, field: AnyElement| {
            div().flex().flex_col().gap_1().child(parts::muted(label).text_size(px(12.0))).child(field)
        };
        let ready = start.folder.is_some();
        let go = parts::primary_button("start", "Start session")
            .when(ready, |b| b.on_click(cx.listener(|this, _, window, cx| this.start_session(window, cx))))
            .when(!ready, |b| gpui_kit::component::Disableable::disabled(b, true));
        let private = ready && room.is_none();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(field("Project", folders.into_any_element()))
            .child(field("Agent", agents.into_any_element()))
            .when(takes_a_message(&login), |form| {
                let area = Textarea::new(&start.first).aria_label("First message");
                form.child(field("First message", div().id("start-first").child(area).test_support().into_any_element()))
            })
            .when(private, |form| {
                form.child(parts::muted("This folder is in no room, so only your own computers can reach the session."))
            })
            .child(div().flex().justify_end().pt_2().child(go))
    }

    #[cfg(feature = "gui-preview")]
    pub(super) fn session_text(&self, cx: &App) -> String {
        self.sessions.last().map_or_else(String::new, |s| s.view.read(cx).text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_opened_as_the_person_said() {
        let args = |with: Option<&str>, first: &str| {
            let login = with.map(|w| providers::parse(w).unwrap());
            arguments(login.as_ref(), first).into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(args(None, "  "), ["open"]);
        assert_eq!(args(Some("claude"), ""), ["open", "--with", "claude"]);
        assert_eq!(args(Some("codex/work"), "Fix it\nnow "), ["open", "--with", "codex/work", "Fix it\nnow"]);
        // Never an option of the agent, whatever it begins with.
        assert_eq!(args(None, "--dangerous"), ["open", " --dangerous"]);
    }
}
