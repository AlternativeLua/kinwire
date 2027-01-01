//! Menus that open from a button or with the other mouse button. Like everything that floats here they have no outline, only a
//! shadow, which the menus of the kit cannot do.

use super::layers::small_icon;
use super::parts;
use super::theme::Tone;
use super::{motion, theme};
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Pixels, Point, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, anchored,
    assets::IconName,
    component::{Icon, Selectable as _, button::Button},
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;

type Does = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Build = Rc<dyn Fn(PopupMenu, &mut Window, &mut App) -> PopupMenu>;

#[derive(Clone)]
pub struct PopupMenuItem {
    label: SharedString,
    icon: Option<IconName>,
    /// The sign of an agent, in the place of an icon.
    agent: &'static str,
    checked: bool,
    disabled: bool,
    stays: bool,
    does: Option<Does>,
}

impl PopupMenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), icon: None, agent: "", checked: false, disabled: false, stays: false, does: None }
    }

    pub fn icon(self, icon: IconName) -> Self {
        Self { icon: Some(icon), ..self }
    }

    pub fn agent(self, sign: &'static str) -> Self {
        Self { agent: sign, ..self }
    }

    pub fn checked(self, checked: bool) -> Self {
        Self { checked, ..self }
    }

    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// The menu stays open, for one where several can be chosen.
    pub fn stays(self) -> Self {
        Self { stays: true, ..self }
    }

    pub fn on_click(self, does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { does: Some(Rc::new(does)), ..self }
    }
}

/// None is a line between two groups.
#[derive(Clone, Default)]
pub struct PopupMenu(Vec<Option<PopupMenuItem>>);

impl PopupMenu {
    pub fn item(mut self, item: PopupMenuItem) -> Self {
        self.0.push(Some(item));
        self
    }

    pub fn separator(mut self) -> Self {
        // Never at the top, and never two of them.
        if matches!(self.0.last(), Some(Some(_))) {
            self.0.push(None);
        }
        self
    }
}

/// Where it opened, and which row the keys are on.
struct Open {
    at: Point<Pixels>,
    row: Option<usize>,
    before: Option<FocusHandle>,
}

struct State {
    open: Option<Open>,
    /// Where the press was that closed it, as that can be on its own button.
    closed: Option<Point<Pixels>>,
    focus: FocusHandle,
}

impl State {
    fn close(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(open) = self.open.take() {
            if let Some(before) = open.before {
                window.focus(&before, cx);
            }
            window.refresh();
        }
    }
}

fn state(id: ElementId, window: &mut Window, cx: &mut App) -> Entity<State> {
    window.use_keyed_state(id, cx, |_, cx| State { open: None, closed: None, focus: cx.focus_handle() })
}

fn show(state: &Entity<State>, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let before = window.focused(cx);
    state.update(cx, |state, cx| {
        if state.closed.take() == Some(at) {
            return;
        }
        state.open = Some(Open { at, row: None, before });
        window.focus(&state.focus, cx);
        window.refresh();
    });
}

fn pane(state: &Entity<State>, menu: PopupMenu, cx: &mut App) -> AnyElement {
    let now = state.read(cx);
    let (row, focus) = (now.open.as_ref().and_then(|o| o.row), now.focus.clone());
    let icons = menu.0.iter().flatten().any(|i| i.icon.is_some() || !i.agent.is_empty());
    let rows = menu.0.clone();
    let take = |item: &PopupMenuItem, state: &Entity<State>| {
        let (state, stays) = (state.clone(), item.stays);
        let does = item.does.clone().filter(|_| !item.disabled);
        move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            let Some(does) = &does else { return };
            if !stays {
                state.update(cx, |state, cx| state.close(window, cx));
            }
            does(event, window, cx);
        }
    };
    let lines = menu.0.iter().enumerate().map(|(n, item)| {
        let Some(item) = item else {
            return div().flex_none().h(px(1.0)).mx_2().my_1().bg(theme::line()).into_any_element();
        };
        let check = item.checked.then(|| Icon::new(IconName::Check).size(px(14.0)).text_color(theme::sign(Tone::Works)));
        parts::row(("menu-item", n), row == Some(n))
            .mx_0()
            .min_h(px(30.0))
            .aria_label(item.label.clone())
            .when(icons, |row| {
                row.child(match item.agent {
                    "" => parts::lead(div().children(item.icon.map(small_icon))),
                    sign => parts::agent_icon(sign),
                })
            })
            .child(div().flex_1().min_w_0().truncate().child(item.label.clone()))
            .children(check)
            .when(item.disabled, |row| row.text_color(theme::muted()).cursor_default())
            .on_click(take(item, state))
            .test_support()
            .into_any_element()
    });
    let lines: Vec<AnyElement> = lines.collect();
    let (keys, out, back) = (state.clone(), state.clone(), state.clone());
    let pane = div()
        .id("menu")
        .track_focus(&focus)
        .occlude()
        .flex()
        .flex_col()
        .min_w(px(180.0))
        .max_w(px(420.0))
        .max_h(px(380.0))
        .overflow_y_scroll()
        .p_1()
        .rounded(theme::corner(12.0))
        .bg(theme::floating())
        .shadow(theme::shadow())
        .children(lines)
        // Escape is the key for that everywhere in the window, so it comes as what it does.
        .on_action(move |_: &super::Back, window, cx| back.update(cx, |state, cx| state.close(window, cx)))
        .on_mouse_down_out(move |event, window, cx| {
            out.update(cx, |state, cx| {
                state.close(window, cx);
                state.closed = Some(event.position);
            })
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            cx.stop_propagation();
            let at = keys.read(cx).open.as_ref().and_then(|o| o.row);
            let can = |n: &usize| rows[*n].as_ref().is_some_and(|i| !i.disabled);
            let to = match event.keystroke.key.as_str() {
                "down" => (at.map_or(0, |at| at + 1)..rows.len()).find(can).or_else(|| (0..rows.len()).find(can)),
                "up" => (0..at.unwrap_or(rows.len())).rev().find(can).or_else(|| (0..rows.len()).rev().find(can)),
                "enter" | "space" => {
                    if let Some(item) = at.and_then(|at| rows[at].as_ref()) {
                        take(item, &keys)(&ClickEvent::default(), window, cx);
                    }
                    return;
                }
                _ => return,
            };
            keys.update(cx, |state, _| {
                if let Some(open) = &mut state.open {
                    open.row = to;
                }
            });
            window.refresh();
        });
    motion::come(pane, "menu-comes", 0).into_any_element()
}

/// Above or below a button that is its parent, and towards the left or the right of it. Where the window ends before that, it
/// moves as far as it has to.
pub fn beside(up: bool, left: bool, away: f32, pane: impl IntoElement) -> Div {
    let corner = match (up, left) {
        (true, true) => Anchor::BottomRight,
        (true, false) => Anchor::BottomLeft,
        (false, true) => Anchor::TopRight,
        (false, false) => Anchor::TopLeft,
    };
    let place = div().absolute().size_0();
    let place = if up { place.bottom(px(away)) } else { place.top(px(away)) };
    let place = if left { place.right_0() } else { place.left_0() };
    place.child(anchored().anchor(corner).snap_to_window_with_margin(px(8.0)).child(pane))
}

/// A button with its menu, which opens towards where there is more room.
#[derive(gpui_kit::IntoElement)]
pub struct DropButton {
    id: ElementId,
    button: Button,
    build: Build,
}

impl RenderOnce for DropButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = state(ElementId::from((self.id, "menu")), window, cx);
        let opens = state.clone();
        let at = state.read(cx).open.as_ref().map(|o| o.at);
        let button = self.button.selected(at.is_some()).on_click(move |event, window, cx| {
            cx.stop_propagation();
            show(&opens, event.position(), window, cx);
        });
        let menu = at.map(|at| {
            let menu = (self.build)(PopupMenu::default(), window, cx);
            let size = window.viewport_size();
            let (up, left) = (at.y > size.height * 0.5, at.x > size.width * 0.6);
            deferred(beside(up, left, 28.0, pane(&state, menu, cx))).with_priority(3)
        });
        div().relative().flex_none().child(button).children(menu)
    }
}

pub trait DropdownMenu {
    fn dropdown_menu(self, build: impl Fn(PopupMenu, &mut Window, &mut App) -> PopupMenu + 'static) -> DropButton;
}

impl DropdownMenu for Button {
    fn dropdown_menu(self, build: impl Fn(PopupMenu, &mut Window, &mut App) -> PopupMenu + 'static) -> DropButton {
        let mut button = self;
        let id = button.interactivity().element_id.clone().unwrap_or(0.into());
        let build: Build = Rc::new(build);
        DropButton { id, button, build }
    }
}

/// Something with a menu for the other mouse button.
#[derive(gpui_kit::IntoElement)]
pub struct WithMenu {
    id: SharedString,
    inside: AnyElement,
    build: Build,
}

impl RenderOnce for WithMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = state(ElementId::from(SharedString::from(format!("{}-menu", self.id))), window, cx);
        let opens = state.clone();
        let at = state.read(cx).open.as_ref().map(|o| o.at);
        let menu = at.map(|at| {
            let menu = (self.build)(PopupMenu::default(), window, cx);
            let place = anchored().position(at).snap_to_window_with_margin(px(8.0));
            deferred(place.child(pane(&state, menu, cx))).with_priority(3)
        });
        div()
            .flex()
            .flex_none()
            .flex_col()
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                show(&opens, event.position, window, cx);
            })
            .child(self.inside)
            .children(menu)
    }
}

pub fn with_menu(
    id: impl Into<SharedString>,
    inside: impl IntoElement,
    build: impl Fn(PopupMenu, &mut Window, &mut App) -> PopupMenu + 'static,
) -> WithMenu {
    WithMenu { id: id.into(), inside: inside.into_any_element(), build: Rc::new(build) }
}
