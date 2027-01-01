//! The few building blocks every page uses, so that they look like one app. The rules behind them: one left edge, space
//! before lines, two text colours, and at most three quiet actions in a header.

use super::theme::Tone;
use super::{CONTEXT, morph, motion, theme};
use crate::tui::view::Sign;
use gpui_kit::{
    Action, AnyElement, AnyView, App, AppContext as _, ClickEvent, ClipboardItem, Context, DispatchPhase, Div, ElementId,
    FontFeatures, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, ParentElement as _, Pixels, PlatformInput,
    Point, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    assets::IconName,
    base::{SelectableText, TextSelection},
    canvas,
    component::{
        Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        tooltip::{Tooltip, TooltipDefaults},
    },
    div,
    prelude::FluentBuilder as _,
    px, radians,
};
use std::f32::consts::FRAC_PI_2;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Height of the strip at the top, level with the window's own buttons.
pub const HEADER: f32 = 52.0;
/// From the edge of the window to the button for the sidebar, beside the window's own buttons.
pub const CORNER: f32 = if cfg!(target_os = "macos") { 84.0 } else { 12.0 };
/// From the edge of a page to what is on it.
pub const EDGE: f32 = 24.0;
pub const SIDEBAR: f32 = 256.0;
/// From the edge of a quiet button to its words. A button at the edge of something goes out by this, so that its words stand in
/// line with everything else there.
pub const INSET: f32 = 8.0;
/// Between the sign of a button and its words, as in every row.
pub const SIGN_GAP: f32 = 8.0;
/// The same for a button that is only an icon.
pub const ICON_INSET: f32 = 5.0;
static SIDE: AtomicBool = AtomicBool::new(true);

/// Whether the sidebar is there. Without it, the top of a page makes room for the window's own buttons.
pub fn side_shown() -> bool {
    SIDE.load(Ordering::Relaxed)
}

pub fn set_side(shown: bool) {
    SIDE.store(shown, Ordering::Relaxed);
}

static AT_CORNER: AtomicBool = AtomicBool::new(true);

/// Whether what is drawn next is at the left edge of the window, once the sidebar is away.
pub fn set_corner(there: bool) {
    AT_CORNER.store(there, Ordering::Relaxed);
}

static OWN_FRAME: AtomicBool = AtomicBool::new(false);

/// Whether the window has to draw its own buttons, as the system draws none around it.
pub fn own_frame() -> bool {
    OWN_FRAME.load(Ordering::Relaxed)
}

pub fn set_own_frame(own: bool) {
    OWN_FRAME.store(own, Ordering::Relaxed);
}

static AWAY: AtomicBool = AtomicBool::new(false);

/// Whether what is drawn next is the side the person is not in. Its title steps back then.
pub fn set_away(away: bool) {
    AWAY.store(away, Ordering::Relaxed);
}

/// How wide the sidebar is now.
pub fn side() -> f32 {
    if side_shown() { SIDEBAR } else { 0.0 }
}

/// The widest a column of text gets.
pub const READING: f32 = 720.0;

/// What stands before a word that says a state. Told apart by shape, as not everybody sees colours or wants them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// Turns: something goes on right now.
    Works,
    /// Full: it is there, or new.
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
            "works" => Mark::Works,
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
        Mark::Works => place.child(motion::works(12.0, theme::sign(Tone::Works))),
        Mark::Full => place.child(dot.bg(theme::sign(Tone::Good))),
        Mark::Waits => place.child(dot.border_2().border_color(theme::sign(Tone::Waits))),
        Mark::Empty => place.child(dot.border_1().border_color(theme::muted())),
        Mark::Good => place.child(Icon::new(IconName::Check).size(px(12.0)).text_color(theme::sign(Tone::Good))),
        Mark::Bad => place.child(Icon::new(IconName::TriangleAlert).size(px(12.0)).text_color(theme::sign(Tone::Bad))),
        Mark::None => place,
    }
}

/// A mark and its word.
pub fn state(sign: Mark, word: impl Into<SharedString>) -> Div {
    div().flex().items_center().gap(px(6.0)).min_w_0().child(mark(sign)).child(muted(word).truncate())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(theme::muted()).child(text.into())
}

/// Every figure as wide as the next, for numbers that run or stand below each other.
pub fn figures<E: Styled>(element: E) -> E {
    element.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
}

/// Opens a page of the web in the browser of the person. An address from an agent, a page or a stranger can also be one of a file or
/// of another program, and a press on it would start that.
pub fn open_page(address: &str, cx: &mut App) {
    if is_page(address) {
        cx.open_url(address);
    }
}

fn is_page(address: &str) -> bool {
    let kind = address.split_once(':').map(|(kind, _)| kind.to_ascii_lowercase());
    matches!(kind.as_deref(), Some("http" | "https" | "mailto"))
        && !address.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Text that can be marked and copied, together with what stands before and after it.
pub fn text(id: impl Into<ElementId>, words: impl Into<SharedString>) -> SelectableText {
    SelectableText::new(id, words).in_paint_order()
}

/// Whether some text is marked. A press that only marked something is no click on what lies below it.
pub fn is_marked(window: &mut Window, cx: &mut App) -> bool {
    TextSelection::has_selection(window, cx)
}

/// Files that are dragged in count as the mouse. After a key was pressed, the toolkit takes nothing for being under the mouse
/// until that moves by itself, so what was let go there would be lost.
pub fn hears_files() -> impl IntoElement {
    let paint = |_, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(|event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && cx.has_active_drag() && window.last_input_was_keyboard() {
                let event = event.clone();
                window.defer(cx, move |window, cx| {
                    window.dispatch_event(PlatformInput::MouseMove(event), cx);
                });
            }
        });
    };
    canvas(|_, _, _| (), paint).absolute().size_0()
}

/// What stands before the words of a row. All of them have the same middle, and the words begin at the same place.
pub fn lead(sign: impl IntoElement) -> Div {
    div().flex().flex_none().items_center().justify_center().size(px(16.0)).child(sign)
}

/// The logo of an agent, known by the sign that stands for it in a terminal. One without a logo keeps that sign.
pub fn agent_icon(sign: &'static str) -> Div {
    let known = crate::providers::ALL.iter().find(|p| p.icon == sign).map(|p| format!("brands/{}", p.id));
    match known.filter(|path| super::brand(path).is_some()) {
        Some(path) => lead(Icon::default().path(path).size(px(15.0)).text_color(theme::muted())),
        None => lead(sign).text_color(theme::muted()),
    }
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
pub fn header(title: impl IntoElement, actions: Vec<AnyElement>) -> impl IntoElement {
    // What can be pressed keeps the press, or the window would move with it.
    let actions = div().flex().flex_none().items_center().gap_1().occlude().children(actions);
    let title = div().flex_1().min_w_0().truncate().text_size(theme::letters(15.0)).font_medium().child(title);
    let strip = drags_window(div())
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_4()
        .h(px(HEADER))
        .pr(px(EDGE - 6.0))
        .child(title.when(AWAY.load(Ordering::Relaxed), |title| title.text_color(theme::muted())))
        .child(actions);
    // It goes along with the sidebar, and leaves room for what stands at the corner of the window.
    let away = if side_shown() || !AT_CORNER.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
    motion::follow(strip, "header", away, None, |strip, away| strip.pl(px(EDGE + away * (CORNER + 70.0 - EDGE))))
}

/// An icon alone. The tooltip names it, for people and for screen readers.
pub fn icon_button(id: impl Into<ElementId>, icon: IconName, name: &'static str) -> Button {
    Button::new(id).ghost().small().icon(icon).accessibility_label(name).tooltip(name)
}

/// An icon that turns into another one when what it does changes.
pub fn morph_button(id: &'static str, icon: IconName, name: &'static str) -> Button {
    let sign = morph::morph(id, icon, 14.0, theme::text());
    Button::new(id).ghost().small().size(px(24.0)).p_0().child(sign).accessibility_label(name).tooltip(name)
}

/// What was copied last, and when.
static COPIED: Mutex<Option<(SharedString, Instant)>> = Mutex::new(None);
/// For how long the button says so.
const SAYS_SO: Duration = Duration::from_millis(1600);

pub fn copy_button(id: impl Into<SharedString>, text: SharedString) -> Button {
    let id = id.into();
    let known = COPIED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let done = known.is_some_and(|(last, since)| last == id && since.elapsed() < SAYS_SO);
    let sign = if done { IconName::Check } else { IconName::Copy };
    let name = if done { "Copied" } else { "Copy" };
    let button = Button::new(id.clone()).ghost().small().size(px(24.0)).p_0().accessibility_label(name).tooltip(name);
    button.child(morph::morph(id.clone(), sign, 14.0, theme::muted())).on_click(move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        *COPIED.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.clone(), Instant::now()));
        window.refresh();
        let back = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(SAYS_SO).await;
            let _ = cx.update(|window, _| window.refresh());
        });
        back.detach();
    })
}

/// The same for what has a key as well, which the tooltip shows.
pub fn key_button(id: impl Into<ElementId>, icon: IconName, name: &'static str, does: &dyn Action) -> Button {
    icon_button(id, icon, name).tooltip_with_action(name, does, Some(CONTEXT))
}

pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).ghost().small().label(label)
}

/// A button around the place where one writes: its sign, its words, and an arrow if a menu comes out of it. All of them have the
/// same distances, whether the sign is an icon or the logo of an agent.
pub fn sign_button(id: impl Into<ElementId>, sign: impl IntoElement, label: impl Into<SharedString>, opens: bool) -> Button {
    let label = label.into();
    let caret = opens.then(|| Icon::new(IconName::ChevronDown).size(px(14.0)).text_color(theme::muted()));
    let words = div().max_w(px(260.0)).truncate().child(label.clone());
    let all = div().flex().items_center().gap(px(SIGN_GAP)).child(lead(sign)).child(words).children(caret);
    quiet(Button::new(id)).child(all).accessibility_label(label)
}

/// The sign of such a button, unless it is a logo.
pub fn small_sign(name: IconName) -> Icon {
    Icon::new(name).size(px(15.0))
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
        .min_h(theme::high(34.0))
        .mx(px(-8.0))
        .px_2()
        .rounded(theme::corner(8.0))
        .when(chosen, |row| row.bg(theme::selected()))
        .when(!chosen, |row| row.hover(|row| row.bg(theme::hover())))
        .active(|row| row.bg(theme::selected()))
}

/// Above a few lines that belong together, further from what stands before it than from them.
pub fn section(text: impl Into<SharedString>) -> Div {
    div().flex().flex_none().items_end().pt_5().pb_1().font_medium().child(text.into())
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().flex().flex_none().items_center().min_h(theme::high(34.0)).font_medium().child(text.into())
}

/// A button whose words are its children.
pub fn quiet(button: Button) -> Button {
    button.ghost().small()
}

/// Points down, and up while what belongs to it is open above.
pub fn turned_chevron(id: impl Into<ElementId>, open: bool) -> impl IntoElement {
    let icon = Icon::new(IconName::ChevronDown).size(px(14.0)).text_color(theme::muted());
    motion::follow(icon, id, if open { 1.0 } else { 0.0 }, None, |icon, t| icon.rotate(radians(t * 2.0 * FRAC_PI_2)))
}

/// Points to the right, and down once what belongs to it is shown.
pub fn chevron(id: impl Into<ElementId>, open: bool) -> impl IntoElement {
    let icon = Icon::new(IconName::ChevronRight).size(px(14.0)).text_color(theme::muted());
    motion::follow(icon, id, if open { 1.0 } else { 0.0 }, None, |icon, t| icon.rotate(radians(t * FRAC_PI_2)))
}

/// Shown when there is nothing yet: one line, and the way to change that.
pub fn empty(sign: IconName, hint: impl Into<SharedString>, action: Option<Button>) -> Div {
    div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .p_6()
        .child(icon(sign).size_6())
        .child(muted(hint).max_w(px(380.0)).text_center())
        .children(action)
}

/// Where the mouse was pressed last.
static PRESSED: Mutex<Option<Point<Pixels>>> = Mutex::new(None);

pub fn pressed(at: Point<Pixels>) {
    *PRESSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
}

/// How long the mouse rests on something before it is said what that is.
const RESTS: Duration = Duration::from_millis(450);
/// As soon as this for the next thing, once one was said.
const SOON: Duration = Duration::from_millis(40);
/// For how long after a tooltip the next one still comes that soon.
const WARM: Duration = Duration::from_millis(700);

/// When a tooltip was there last, and whether one is there now.
static TOLD: Mutex<(Option<Instant>, usize)> = Mutex::new((None, 0));

fn is_warm() -> bool {
    let (last, now) = *TOLD.lock().unwrap_or_else(|e| e.into_inner());
    now > 0 || last.is_some_and(|last| last.elapsed() < WARM)
}

/// How long the tooltips of the kit wait, which buttons have.
pub fn time_tooltips(cx: &mut App) {
    let wait = if is_warm() { SOON } else { RESTS };
    TooltipDefaults::new().with_show_delay(wait).install(cx);
}

/// Comes like the tooltips of the buttons do. Whoever has pressed something knows what it is, and what they opened may lie
/// there by now, so nothing comes until the mouse has moved on.
struct Tip {
    words: Option<AnyView>,
    there: bool,
}

impl Tip {
    fn view(words: Tooltip, window: &mut Window, cx: &mut App) -> AnyView {
        let pressed = *PRESSED.lock().unwrap_or_else(|e| e.into_inner());
        let words = (pressed != Some(window.mouse_position())).then(|| words.build(window, cx));
        let some = words.is_some();
        let tip = cx.new(|_| Tip { words, there: false });
        if some {
            let wait = if is_warm() { Duration::ZERO } else { RESTS - SOON };
            let later = tip.downgrade();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(wait).await;
                let shown = later.update(cx, |tip, cx| {
                    tip.there = true;
                    TOLD.lock().unwrap_or_else(|e| e.into_inner()).1 += 1;
                    time_tooltips(cx);
                    cx.notify();
                });
                // Back to the usual, once none was there for a while.
                while shown.is_ok() {
                    cx.background_executor().timer(WARM).await;
                    if !is_warm() {
                        return cx.update(time_tooltips);
                    }
                }
            })
            .detach();
        }
        tip.into()
    }
}

impl Drop for Tip {
    fn drop(&mut self) {
        if self.there {
            let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
            *told = (Some(Instant::now()), told.1.saturating_sub(1));
        }
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let words = div().children(self.words.clone().filter(|_| self.there));
        motion::come(words, if self.there { "tip" } else { "no-tip" }, 0)
    }
}

/// Says what something is, once the mouse rests on it.
pub trait Tipped: StatefulInteractiveElement {
    fn tipped(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        let tip = move |window: &mut Window, cx: &mut App| Tip::view(Tooltip::new(text.clone()).max_w(px(380.0)), window, cx);
        self.tooltip(tip).tooltip_show_delay(SOON)
    }

    /// The same with the key that does it.
    fn key_tipped(self, text: &'static str, does: Box<dyn Action>) -> Self {
        let tip = move |window: &mut Window, cx: &mut App| {
            Tip::view(Tooltip::new(text).action(does.as_ref(), Some(CONTEXT)), window, cx)
        };
        self.tooltip(tip).tooltip_show_delay(SOON)
    }
}

impl<E: StatefulInteractiveElement> Tipped for E {}

/// Says more about a part of a row. Only for what the row leaves out or cuts off.
pub fn told(id: impl Into<ElementId>, part: Div, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    let quiet = text.is_empty();
    part.id(id).when(!quiet, |part| part.tipped(text))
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
        .min_h(theme::high(30.0))
        .child(lead)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .on_click(press)
}

#[cfg(test)]
mod tests {
    use super::is_page;

    #[test]
    fn only_pages_are_opened() {
        assert!(
            ["https://example.com/a?b#c", "http://localhost:3000", "HTTPS://x.dev", "mailto:ann@example.com"]
                .into_iter()
                .all(is_page)
        );
        let not = [
            "file:///tmp/setup.command",
            "FILE:///x",
            "smb://x/y",
            "vscode://x",
            "javascript:alert(1)",
            "setup.command",
            "",
            "https://x y",
        ];
        assert!(!not.into_iter().any(is_page));
    }
}
