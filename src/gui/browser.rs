//! The browser beside a session, as the person sees and uses it. The page itself is drawn by the browser behind it.

use super::layers::small_icon;
use super::parts;
use super::web::{Told, Web, keys};
use super::{Front, Place, Shell, reach, theme};
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, Image,
    ImageFormat, InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NoAction, ParentElement as _, Pixels, Point, Render, RenderImage, ScrollDelta, ScrollEvent, SharedString,
    Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{
        Disableable as _, Sizable as _,
        input::{Input, InputEvent, InputState},
    },
    div, img, point, px, size,
};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedReceiver;

const CONTEXT: &str = "KinwireBrowser";
/// How long one sees where the agent clicked.
const POINTS: Duration = Duration::from_millis(900);
const LINE: f64 = 40.0;

/// Keys that mean something in a page, and would do something else here.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(["tab", "shift-tab", "escape"].map(|key| KeyBinding::new(key, NoAction, Some(CONTEXT))));
    let edits = match cfg!(target_os = "macos") {
        true => ["cmd-a", "cmd-c", "cmd-v", "cmd-x"],
        false => ["ctrl-a", "ctrl-c", "ctrl-v", "ctrl-x"],
    };
    cx.bind_keys(edits.map(|key| KeyBinding::new(key, NoAction, Some(CONTEXT))));
}

/// What the window hears of it.
pub enum Asks {
    Close,
}

pub struct Screen {
    web: Web,
    tokio: Handle,
    talk: String,
    focus: FocusHandle,
    line: Entity<InputState>,
    address: String,
    title: String,
    loads: bool,
    problem: String,
    picture: Option<Arc<RenderImage>>,
    /// How large the page is for itself, and where it is on the screen.
    page: (f32, f32),
    at: Bounds<Pixels>,
    /// The newest picture that was not drawn yet, while another one is made ready.
    next: Option<Vec<u8>>,
    draws: bool,
    pointer: Option<(Point<f32>, Instant)>,
    /// The button that went down in the page.
    down: Option<MouseButton>,
    _typed: Subscription,
}

impl EventEmitter<Asks> for Screen {}

impl Focusable for Screen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn held(m: gpui_kit::Modifiers) -> keys::Held {
    keys::Held { alt: m.alt, control: m.control, command: m.platform, shift: m.shift }
}

fn button(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Navigate(_) => "none",
    }
}

impl Screen {
    fn new(web: Web, tokio: Handle, talk: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let line = cx.new(|cx| InputState::new(window, cx).placeholder("localhost:3000 or an address"));
        let typed = cx.subscribe_in(&line, window, |this, line, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let to = line.read(cx).value().to_string();
                this.go(to, cx);
                window.focus(&this.focus, cx);
            }
        });
        Self {
            web,
            tokio,
            talk,
            focus: cx.focus_handle(),
            line,
            address: String::new(),
            title: String::new(),
            loads: false,
            problem: String::new(),
            picture: None,
            page: (0.0, 0.0),
            at: Bounds::default(),
            next: None,
            draws: false,
            pointer: None,
            down: None,
            _typed: typed,
        }
    }

    /// Opens an address, or goes `back`, `forward` or loads again with `reload`.
    fn go(&mut self, to: String, cx: &mut Context<Self>) {
        (self.loads, self.problem) = (true, String::new());
        let (web, talk) = (self.web.clone(), self.talk.clone());
        let done = self.tokio.spawn(async move { web.open(&talk, &to).await });
        cx.spawn(async move |this, cx| {
            let done = done.await.unwrap_or_else(|_| Err(anyhow::anyhow!("The browser has ended")));
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = done {
                    (this.loads, this.problem) = (false, super::pages::sentence(&format!("{error:#}")));
                }
                // It was not there yet when its place was known first.
                this.take_place(true);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Tells the page how much room it has, or that nobody looks at it.
    fn take_place(&self, seen: bool) {
        let (wide, high) = (f32::from(self.at.size.width), f32::from(self.at.size.height));
        self.web.show(&self.talk, (seen && wide > 1.0 && high > 1.0).then_some((wide as u32, high as u32)));
    }

    fn hears(&mut self, told: Told, window: &mut Window, cx: &mut Context<Self>) {
        match told {
            Told::Used => {}
            Told::Page { address, title, loads } => {
                let blank = address == "about:blank";
                let moved = std::mem::replace(&mut self.address, if blank { String::new() } else { address });
                (self.title, self.loads) = (title, loads);
                // What the person is typing there is not taken away from them.
                if moved != self.address && !self.line.focus_handle(cx).is_focused(window) {
                    let address = self.address.clone();
                    self.problem.clear();
                    self.line.update(cx, |line, cx| line.set_value(address, window, cx));
                }
                self.take_place(true);
            }
            Told::Frame { jpeg, size } => {
                self.page = size;
                self.next = Some(jpeg);
                self.draw_next(window, cx);
                return;
            }
            Told::Pointer(x, y) => {
                self.pointer = Some((point(x, y), Instant::now()));
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(POINTS).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            Told::Gone => {
                (self.loads, self.address) = (false, String::new());
                self.problem = "The browser has ended. Open a page to start it again".into();
                self.forget_picture(window);
            }
        }
        cx.notify();
    }

    fn forget_picture(&mut self, window: &mut Window) {
        if let Some(old) = self.picture.take() {
            let _ = window.drop_image(old);
        }
    }

    /// Makes the newest picture ready beside the window. Those that came in between are left out.
    fn draw_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jpeg) = self.next.take_if(|_| !self.draws) else { return };
        self.draws = true;
        let svg = cx.svg_renderer();
        let ready = cx.background_spawn(async move { Image::from_bytes(ImageFormat::Jpeg, jpeg).to_image_data(svg) });
        cx.spawn_in(window, async move |this, cx| {
            let ready = ready.await;
            reach(&this, cx, |this, window, cx| {
                this.draws = false;
                if let Ok(picture) = ready {
                    this.forget_picture(window);
                    this.picture = Some(picture);
                }
                this.draw_next(window, cx);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// How much smaller the page is drawn than it is, and where its corner is.
    fn fit(&self) -> (f32, Point<Pixels>) {
        let (wide, high) = (f32::from(self.at.size.width), f32::from(self.at.size.height));
        if self.page.0 < 1.0 || self.page.1 < 1.0 {
            return (1.0, self.at.origin);
        }
        let scale = (wide / self.page.0).min(high / self.page.1).min(1.0);
        let left = (wide - self.page.0 * scale) / 2.0;
        (scale, self.at.origin + point(px(left.max(0.0)), px(0.0)))
    }

    /// A place on the screen as the page counts it.
    fn inside(&self, position: Point<Pixels>) -> (f32, f32) {
        let (scale, corner) = self.fit();
        let at = position - corner;
        (f32::from(at.x) / scale, f32::from(at.y) / scale)
    }

    fn mouse(&self, kind: &str, position: Point<Pixels>, which: &str, times: usize, m: gpui_kit::Modifiers) {
        let (x, y) = self.inside(position);
        let buttons = match self.down {
            Some(MouseButton::Left) => 1,
            Some(MouseButton::Right) => 2,
            Some(MouseButton::Middle) => 4,
            _ => 0,
        };
        let with = json!({ "type": kind, "x": x, "y": y, "button": which, "buttons": buttons, "clickCount": times,
            "modifiers": held(m).bits() });
        self.web.input(&self.talk, "Input.dispatchMouseEvent", with);
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.prevent_default();
        cx.stop_propagation();
        match event.button {
            MouseButton::Navigate(way) => {
                let to = if way == gpui_kit::NavigationDirection::Back { "back" } else { "forward" };
                self.go(to.into(), cx);
            }
            which => {
                self.down = Some(which);
                self.mouse("mousePressed", event.position, button(which), event.click_count, event.modifiers);
            }
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let main = if cfg!(target_os = "macos") { m.platform } else { m.control };
        cx.stop_propagation();
        match key {
            "l" if main => return self.line.update(cx, |line, cx| line.focus(window, cx)),
            "r" if main => return self.go("reload".into(), cx),
            "[" if main => return self.go("back".into(), cx),
            "]" if main => return self.go("forward".into(), cx),
            "v" if main => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.web.input(&self.talk, "Input.insertText", json!({ "text": text }));
                }
                return;
            }
            "c" | "x" if main => {
                let (web, talk, cut) = (self.web.clone(), self.talk.clone(), key == "x");
                let marked = self.tokio.spawn(async move { web.marked(&talk).await });
                return cx
                    .spawn(async move |this, cx| {
                        let Some(text) = marked.await.ok().filter(|t| !t.is_empty()) else { return };
                        let _ = this.update(cx, |this, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            if cut {
                                let strokes = keys::strokes("backspace", None, keys::Held::default());
                                this.strokes(strokes);
                            }
                        });
                    })
                    .detach();
            }
            _ => {}
        }
        self.strokes(keys::strokes(key, event.keystroke.key_char.as_deref(), held(m)));
    }

    fn strokes(&self, strokes: Option<[serde_json::Value; 2]>) {
        for stroke in strokes.into_iter().flatten() {
            self.web.input(&self.talk, "Input.dispatchKeyEvent", stroke);
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let (right, down) = match event.delta {
            ScrollDelta::Pixels(delta) => (f64::from(f32::from(delta.x)), f64::from(f32::from(delta.y))),
            ScrollDelta::Lines(delta) => (f64::from(delta.x) * LINE, f64::from(delta.y) * LINE),
        };
        let (x, y) = self.inside(event.position);
        let with = json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": -right, "deltaY": -down, "modifiers": held(event.modifiers).bits() });
        self.web.input(&self.talk, "Input.dispatchMouseEvent", with);
    }

    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        format!("{:?} at {:?}, drawn: {}, {:?}", self.title, self.address, self.picture.is_some(), self.problem)
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let there = !self.address.is_empty();
        let way = |id: &'static str, icon: IconName, name: &'static str, to: &'static str, cx: &mut Context<Self>| {
            let button = parts::icon_button(id, icon, name).disabled(!there);
            button.on_click(cx.listener(move |this, _, _, cx| this.go(to.into(), cx)))
        };
        let sign = if self.loads { parts::mark(parts::Mark::Works) } else { div().child(small_icon(IconName::Globe)) };
        let field =
            div().flex().flex_1().min_w_0().items_center().h(px(28.0)).pl_2().rounded(theme::corner(8.0)).bg(theme::raised());
        let field = field.child(parts::lead(sign));
        let field = field.child(Input::new(&self.line).id("web-address").aria_label("Address").small().appearance(false));
        let address = self.address.clone();
        let outside = parts::icon_button("web-outside", IconName::ExternalLink, "Open it in your own browser").disabled(!there);
        let outside = outside.on_click(move |_, _, cx: &mut App| parts::open_page(&address, cx));
        let close = parts::key_button("web-close", IconName::X, "Hide the browser", &super::Browser);
        let close = close.on_click(cx.listener(|_, _, _, cx| cx.emit(Asks::Close)));
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .pb_2()
            .child(way("web-back", IconName::ArrowLeft, "Back", "back", cx))
            .child(way("web-forward", IconName::ArrowRight, "Forward", "forward", cx))
            .child(way("web-reload", IconName::RotateCw, "Load it again", "reload", cx))
            .child(field)
            .child(outside)
            .child(close);

        let (scale, corner) = self.fit();
        let corner = corner - self.at.origin;
        let drawn = size(px(self.page.0 * scale), px(self.page.1 * scale));
        let picture = self
            .picture
            .clone()
            .filter(|_| there)
            .map(|picture| img(picture).absolute().left(corner.x).top(corner.y).w(drawn.width).h(drawn.height));
        let pointer = self.pointer.filter(|(_, since)| since.elapsed() < POINTS).map(|(at, _)| {
            let ring = div().absolute().size(px(22.0)).rounded_full().border_2().border_color(theme::sign(theme::Tone::Works));
            ring.left(corner.x + px(at.x * scale - 11.0)).top(corner.y + px(at.y * scale - 11.0))
        });
        let hint = (!there).then(|| {
            let words = match self.problem.is_empty() {
                true => "Type an address above, or ask the agent to open a page. It has no sign-ins yet, and is apart from your own browser.",
                false => &self.problem,
            };
            div().absolute().inset_0().flex().child(parts::empty(IconName::Globe, words.to_string(), None))
        });
        let wrong = (there && !self.problem.is_empty()).then(|| {
            let card = div().px_3().py_2().rounded(theme::corner(10.0)).bg(theme::floating()).shadow(theme::shadow());
            div().absolute().top_2().left_2().right_2().flex().justify_center().child(card.child(self.problem.clone()))
        });
        let (this, heard) = (cx.entity(), cx.entity());
        let place = canvas(
            move |bounds, _, cx| {
                this.update(cx, |this, _| {
                    if this.at != bounds {
                        this.at = bounds;
                        this.take_place(true);
                    }
                });
            },
            move |bounds, (), window, _| {
                // On the window, as what was begun in the page can end beside it.
                let moved = heard.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    let this = moved.read(cx);
                    if phase == DispatchPhase::Bubble && (this.down.is_some() || bounds.contains(&event.position)) {
                        this.mouse("mouseMoved", event.position, this.down.map_or("none", button), 0, event.modifiers);
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && heard.read(cx).down == Some(event.button) {
                        heard.update(cx, |this, _| {
                            this.down = None;
                            this.mouse("mouseReleased", event.position, button(event.button), event.click_count, event.modifiers);
                        });
                    }
                });
            },
        );
        let page = div()
            .id("web-page")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .child(place.absolute().inset_0().size_full())
            .children(picture)
            .children(pointer)
            .children(hint)
            .children(wrong)
            .test_support();
        div().flex().flex_col().size_full().child(bar).child(page)
    }
}

impl Shell {
    /// Hears of every page for as long as the window is open.
    pub(super) fn hear_web(&mut self, mut told: UnboundedReceiver<(String, Told)>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some((talk, told)) = told.recv().await {
                let heard = reach(&this, cx, |this, window, cx| {
                    if this.chats.talk(&talk).is_none() {
                        return;
                    }
                    // The person sees what an agent does there, once for each session.
                    if matches!(told, Told::Used)
                        && this.chats.seen_web.insert(talk.clone())
                        && this.wide(window).0 >= super::chat_view::ROOM
                    {
                        this.chats.web_open.insert(talk.clone());
                        cx.notify();
                    }
                    let screen = this.screen_of(&talk, window, cx);
                    screen.update(cx, |screen, cx| screen.hears(told, window, cx));
                });
                if heard.await.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn screen_of(&mut self, talk: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<Screen> {
        if let Some((screen, _)) = self.chats.screens.get(talk) {
            return screen.clone();
        }
        let (web, tokio, id) = (self.chats.web.clone(), self.chats.engine.tokio.clone(), talk.to_string());
        let screen = cx.new(|cx| Screen::new(web, tokio, id.clone(), window, cx));
        let asks = cx.subscribe_in(&screen, window, move |this, _, event, window, cx| match event {
            Asks::Close => {
                this.chats.web_open.remove(&id);
                this.chats.web.show(&id, None);
                this.focus_back(window, cx);
                cx.notify();
            }
        });
        self.chats.screens.insert(talk.into(), (screen.clone(), asks));
        screen
    }

    /// Shows the browser of the open session, or hides it. The page stays as it is.
    pub(super) fn toggle_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Place::Talk(id) = self.place.clone() else { return };
        if self.chats.web_open.remove(&id) {
            self.chats.web.show(&id, None);
            self.focus_back(window, cx);
        } else {
            self.chats.web_open.insert(id.clone());
            let screen = self.screen_of(&id, window, cx);
            let fresh = !self.chats.web.is_open(&id);
            screen.update(cx, |screen, cx| {
                screen.take_place(true);
                match fresh {
                    true => screen.line.update(cx, |line, cx| line.focus(window, cx)),
                    false => window.focus(&screen.focus, cx),
                }
            });
        }
        cx.notify();
    }

    /// Makes place where the browser of the open session stands. Returns whether it was there.
    pub(super) fn hide_web(&mut self) -> bool {
        let Place::Talk(id) = &self.place else { return false };
        let was = self.chats.web_open.remove(id);
        if was {
            self.chats.web.show(id, None);
        }
        was
    }

    /// Takes the page of a session away for good.
    pub(super) fn close_web(&mut self, id: &str) {
        self.chats.web.close(id);
        self.chats.web_open.remove(id);
        self.chats.seen_web.remove(id);
        self.chats.screens.remove(id);
    }

    pub(super) fn ask_to_forget_web(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.front = Some(Front::ClearWeb);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn forget_web(&mut self, cx: &mut Context<Self>) {
        self.front = None;
        let web = self.chats.web.clone();
        let done = self.chats.engine.tokio.spawn(async move { web.forget().await });
        cx.spawn(async move |this, cx| {
            let done = done.await;
            reach(&this, cx, |this, _, cx| {
                match done {
                    Ok(Ok(())) => this.say(true, "The browser has forgotten everything".into()),
                    Ok(Err(error)) => this.say(false, super::pages::sentence(&format!("{error:#}"))),
                    Err(_) => {}
                }
                cx.notify();
            })
            .await;
        })
        .detach();
        cx.notify();
    }

    /// Where its pages are not in sight any more, they need not be drawn.
    pub(super) fn rest_webs(&self) {
        for id in self.chats.screens.keys() {
            if !(self.chats.web_open.contains(id) && self.shows(&Place::Talk(id.clone()))) {
                self.chats.web.show(id, None);
            }
        }
    }

    pub(super) fn web_button(&self, id: &str, cx: &mut Context<Self>) -> gpui_kit::component::button::Button {
        let button = parts::key_button("browser", IconName::Globe, "Browser, for you and the agent", &super::Browser);
        let button = gpui_kit::component::Selectable::selected(button, self.chats.web_open.contains(id));
        button.on_click(cx.listener(|this, _, window, cx| this.toggle_web(window, cx)))
    }

    /// What an agent needs to reach the browser and the apps of this computer: the program that hands on what it wants, and what that
    /// is told.
    pub(super) fn window_tools(home: &std::path::Path, talk: &str, browser: bool, computer: bool) -> Vec<super::talk::Server> {
        let program = std::env::current_exe().ok().and_then(|p| Some(p.to_str()?.to_string()));
        let socket = home.join(format!("browser-{}.sock", std::process::id())).to_str().map(String::from);
        let Some((program, socket)) = program.zip(socket) else { return Vec::new() };
        let all = [(browser, crate::browse::NAME, "browser"), (computer, crate::operate::NAME, "computer")];
        let wanted = all.into_iter().filter(|(on, ..)| *on);
        wanted.map(|(_, name, way)| (name, program.clone(), [way.into(), socket.clone(), talk.into()])).collect()
    }
}

/// For the settings.
pub fn clear_button(cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let button = parts::text_button(SharedString::from("clear-web"), "Forget everything…");
    button.on_click(cx.listener(|this, _, window, cx| this.ask_to_forget_web(window, cx)))
}
