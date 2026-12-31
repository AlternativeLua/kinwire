//! The few building blocks every page uses, so that they look like one app. The rules behind them: one left edge, space
//! before lines, two text colours, and at most three quiet actions in a header.

use super::theme;
use crate::tui::view::Sign;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FontFeatures, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Height of the strip at the top, level with the window's own buttons.
pub const HEADER: f32 = 52.0;
/// From the edge of a page to what is on it.
pub const EDGE: f32 = 24.0;
pub const SIDEBAR: f32 = 256.0;
static SIDE: AtomicBool = AtomicBool::new(true);

/// Whether the sidebar is there. Without it, the top of a page makes room for the window's own buttons.
pub fn side_shown() -> bool {
    SIDE.load(Ordering::Relaxed)
}

pub fn set_side(shown: bool) {
    SIDE.store(shown, Ordering::Relaxed);
}

/// How wide the sidebar is now.
pub fn side() -> f32 {
    if side_shown() { SIDEBAR } else { 0.0 }
}

/// The widest a column of text gets.
pub const READING: f32 = 720.0;

/// What stands before a word that says a state. Told apart by shape, as there are no colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// Full: something goes on.
    Full,
    /// A thick ring: it waits for something.
    Waits,
    /// A thin ring: nothing goes on.
    Empty,
    Good,
    Bad,
    None,
}

impl Mark {
    pub fn of_state(state: &str) -> Self {
        match state {
            "works" => Mark::Full,
            "waits" => Mark::Waits,
            "idle" => Mark::Empty,
            _ => Mark::None,
        }
    }
}

impl From<Sign> for Mark {
    fn from(sign: Sign) -> Self {
        match sign {
            Sign::News => Mark::Full,
            Sign::Good => Mark::Good,
            Sign::Waits => Mark::Waits,
            Sign::Bad => Mark::Bad,
        }
    }
}

pub fn mark(mark: Mark) -> Div {
    let place = div().flex().flex_none().items_center().justify_center().size(px(12.0));
    let dot = div().size(px(8.0)).rounded_full();
    match mark {
        Mark::Full => place.child(dot.bg(theme::text())),
        Mark::Waits => place.child(dot.border_2().border_color(theme::text())),
        Mark::Empty => place.child(dot.border_1().border_color(theme::muted())),
        Mark::Good => place.child(Icon::new(IconName::Check).size(px(12.0)).text_color(theme::text())),
        Mark::Bad => place.child(Icon::new(IconName::TriangleAlert).size(px(12.0)).text_color(theme::text())),
        Mark::None => place,
    }
}

/// A mark and its word.
pub fn state(sign: Mark, word: impl Into<SharedString>) -> Div {
    div().flex().items_center().gap_1().min_w_0().child(mark(sign)).child(muted(word).truncate())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(theme::muted()).child(text.into())
}

/// Every figure as wide as the next, for numbers that run or stand below each other.
pub fn figures<E: Styled>(element: E) -> E {
    element.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
}

/// What stands before the words of a row. All of them have the same middle, and the words begin at the same place.
pub fn lead(sign: impl IntoElement) -> Div {
    div().flex().flex_none().items_center().justify_center().size(px(16.0)).child(sign)
}

/// The sign of an agent. Always its own, never recoloured or replaced.
pub fn agent_icon(icon: &'static str) -> Div {
    lead(icon).text_color(theme::muted())
}

pub fn icon(name: IconName) -> Icon {
    Icon::new(name).size_4().text_color(theme::muted())
}

/// Makes the empty space of a strip at the top move the window, and a double click there zoom it.
pub fn drags_window(strip: Div) -> Div {
    strip.on_mouse_down(MouseButton::Left, |event, window, _| match event.click_count {
        1 => window.start_window_move(),
        2 if cfg!(target_os = "macos") => window.titlebar_double_click(),
        2 => window.zoom_window(),
        _ => {}
    })
}

/// The top of a page: what this is on the left, and at most three quiet actions on the right.
pub fn header(title: impl IntoElement, actions: Vec<AnyElement>) -> Div {
    // What can be pressed keeps the press, or the window would move with it.
    let actions = div().flex().flex_none().items_center().gap_1().occlude().children(actions);
    drags_window(div())
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_4()
        .h(px(HEADER))
        .pl(px(if side_shown() || !cfg!(target_os = "macos") { EDGE } else { EDGE + 64.0 }))
        .pr(px(EDGE - 6.0))
        .child(div().flex_1().min_w_0().truncate().text_size(px(15.0)).font_medium().child(title))
        .child(actions)
}

/// An icon alone. The tooltip names it, for people and for screen readers.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, name: &'static str) -> Button {
    Button::new(id).ghost().small().icon(icon).accessibility_label(name).tooltip(name)
}

pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).ghost().small().label(label)
}

/// The one thing to do. Never two at once.
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).primary().small().label(label)
}

/// A line in a list, whose text stays at the left edge while its ground goes over it.
pub fn row(id: impl Into<ElementId>, chosen: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .min_h(px(34.0))
        .mx(px(-8.0))
        .px_2()
        .rounded(px(8.0))
        .when(chosen, |row| row.bg(theme::selected()))
        .when(!chosen, |row| row.hover(|row| row.bg(theme::hover())))
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().flex().flex_none().items_center().min_h(px(34.0)).font_medium().child(text.into())
}

/// Shown when there is nothing yet: one line, and the way to change that.
pub fn empty(hint: impl Into<SharedString>, action: Option<Button>) -> Div {
    div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .child(muted(hint).max_w(px(380.0)).text_center())
        .children(action)
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// A place in the sidebar.
pub fn side_row(
    id: impl Into<ElementId>,
    lead: impl IntoElement,
    label: impl Into<SharedString>,
    chosen: bool,
    press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    row(id, chosen)
        .mx_0()
        .min_h(px(30.0))
        .child(lead)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .on_click(press)
}
