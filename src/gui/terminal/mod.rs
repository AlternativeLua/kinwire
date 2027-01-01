//! A session as a view: its screen, keys, mouse, selection and links.

mod keys;
mod paint;
pub mod pty;

use super::{reach, theme};
use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::index::{Column, Point as Place, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermMode, viewport_to_point};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NoAction, ParentElement as _, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    Styled as _, Subscription, Task, TestSupportExt as _, UTF16Selection, Window, canvas, div, point,
};
use keys::Mouse;
use paint::{Metrics, Screen};
use pty::{Grid, Launch, Pty};
use std::ops::Range;
use std::sync::LazyLock;

pub const CONTEXT: &str = "KinwireTerminal";

pub enum Told {
    Title(String),
    Bell,
    /// It ended, or could not start for this reason. What it showed last stays.
    Ended {
        failed: bool,
        problem: Option<String>,
    },
    /// Enter, in one that has ended.
    Again,
    /// The person typed, so whatever it asked is being answered.
    Typed,
}

/// Keys that the window or the kit binds, and that belong to the program here.
/// After this long, a shell gets its command whether it has said that it is ready or not.
const SLOW_SHELL: std::time::Duration = std::time::Duration::from_secs(3);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(["tab", "shift-tab", "escape"].map(|key| KeyBinding::new(key, NoAction, Some(CONTEXT))));
    if !cfg!(target_os = "macos") {
        cx.bind_keys(
            ["ctrl-n", "ctrl-q", "ctrl-k", "ctrl-j", "ctrl-d", "ctrl-\\"]
                .map(|key| KeyBinding::new(key, NoAction, Some(CONTEXT))),
        );
    }
}

pub struct Terminal {
    /// Until its size is known, so that the program starts with the right one.
    launch: Option<Launch>,
    pty: Option<Pty>,
    pub ended: bool,
    metrics: Option<Metrics>,
    screen: Screen,
    origin: Point<Pixels>,
    grid: Grid,
    focus: FocusHandle,
    /// What an input method has not finished, such as an accent that waits for its letter.
    composing: String,
    selecting: bool,
    /// The button the program knows is down, and the cell it heard of last.
    told: (Option<MouseButton>, (usize, usize)),
    /// What does not make a whole line yet.
    scrolled: f32,
    /// A command for the shell, until it is ready for one.
    pub wants: Option<String>,
    /// Where the last command that was run from outside began.
    ran: Option<usize>,
    _runs: Option<Task<()>>,
    _focus: [Subscription; 2],
}

impl EventEmitter<Told> for Terminal {}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn place((column, line): (usize, usize), offset: usize) -> Place {
    viewport_to_point(offset, Place::new(line, Column(column)))
}

/// The address around a character of a text, if it is one of the web.
fn address(text: &str, at: usize) -> Option<&str> {
    static WEB: LazyLock<Option<regex::Regex>> = LazyLock::new(|| regex::Regex::new(r#"https?://[^\s<>"'`│]+"#).ok());
    let found = WEB.as_ref()?.find_iter(text).find(|m| {
        let start = text[..m.start()].chars().count();
        (start..start + m.as_str().chars().count()).contains(&at)
    })?;
    // The end of a sentence is not a part of it.
    Some(found.as_str().trim_end_matches(['.', ',', ';', ':', ')', ']', '!', '?']))
}

impl Terminal {
    pub fn new(launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let told = |this: &mut Self, now: bool, cx: &mut Context<Self>| {
            if this.mode().contains(TermMode::FOCUS_IN_OUT) {
                this.send(if now { *b"\x1b[I" } else { *b"\x1b[O" });
            }
            cx.notify();
        };
        let subscriptions = [
            cx.on_focus(&focus, window, move |this, _, cx| told(this, true, cx)),
            cx.on_blur(&focus, window, move |this, _, cx| told(this, false, cx)),
        ];
        Self {
            launch: Some(launch),
            pty: None,
            ended: false,
            metrics: None,
            screen: Screen::default(),
            origin: Point::default(),
            grid: Grid { columns: 80, lines: 24, cell: (8, 18) },
            focus,
            composing: String::new(),
            selecting: false,
            told: (None, (0, 0)),
            scrolled: 0.0,
            wants: None,
            ran: None,
            _runs: None,
            _focus: subscriptions,
        }
    }

    fn start(&mut self, launch: Launch, cx: &mut Context<Self>) {
        let grid = self.grid;
        self._runs = Some(cx.spawn(async move |this, cx| {
            let started = cx.background_spawn(async move { Pty::start(&launch, grid) }).await;
            let mut events = match started {
                Ok((pty, events)) => {
                    let kept = reach(&this, cx, |this, _, cx| {
                        this.pty = Some(pty);
                        // Some never say that they are ready.
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(SLOW_SHELL).await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(command) = this.wants.take() {
                                    this.type_command(&command, cx);
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    })
                    .await;
                    if kept.is_none() {
                        return;
                    }
                    events
                }
                Err(error) => {
                    let problem = Some(format!("{error:#}"));
                    reach(&this, cx, |this, _, cx| {
                        this.ended = true;
                        cx.emit(Told::Ended { failed: true, problem });
                    })
                    .await;
                    return;
                }
            };
            while let Some(event) = events.recv().await {
                let done = reach(&this, cx, |this, _, cx| match event {
                    pty::Event::Output => {
                        // A shell turns this on when it waits for a command.
                        if this.mode().contains(TermMode::BRACKETED_PASTE)
                            && let Some(command) = this.wants.take()
                        {
                            this.type_command(&command, cx);
                        }
                        cx.notify()
                    }
                    pty::Event::Title(title) => cx.emit(Told::Title(title)),
                    pty::Event::Bell => cx.emit(Told::Bell),
                    pty::Event::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    pty::Event::Ended { failed } => {
                        this.ended = true;
                        cx.emit(Told::Ended { failed, problem: None });
                        cx.notify();
                    }
                })
                .await;
                if done.is_none() {
                    break;
                }
            }
        }));
    }

    /// What is on the screen now.
    #[cfg(feature = "gui-preview")]
    pub fn text(&self) -> String {
        self.pty.as_ref().map_or_else(String::new, |pty| {
            let term = pty.term.lock();
            term.bounds_to_string(place((0, 0), 0), place((self.grid.columns - 1, self.grid.lines - 1), 0))
        })
    }

    /// Whether a command runs in it, or nothing while the shell itself is not ready yet.
    pub fn is_busy(&self) -> Option<bool> {
        let pty = self.pty.as_ref().filter(|_| self.wants.is_none())?;
        Some(pty.is_busy() || self.mode().contains(TermMode::ALT_SCREEN))
    }

    pub fn type_command(&mut self, command: &str, cx: &mut Context<Self>) {
        if let Some(pty) = &self.pty {
            let term = pty.term.lock();
            self.ran = Some(term.history_size() + term.grid().cursor.point.line.0.max(0) as usize);
        }
        let mut bytes = keys::paste(command, self.mode());
        bytes.push(b'\r');
        self.typed(bytes, cx);
    }

    /// What is marked, or else everything since the last command that was run from outside.
    pub fn output(&self) -> String {
        let Some(pty) = &self.pty else { return String::new() };
        let term = pty.term.lock();
        if let Some(text) = term.selection_to_string().filter(|t| !t.trim().is_empty()) {
            return text;
        }
        let kept = term.history_size() as i32;
        let from = self.ran.map_or(0, |ran| ran as i32 - kept).clamp(-kept, self.grid.lines as i32 - 1);
        let end = Place::new(alacritty_terminal::index::Line(self.grid.lines as i32 - 1), Column(self.grid.columns - 1));
        term.bounds_to_string(Place::new(alacritty_terminal::index::Line(from), Column(0)), end)
    }

    fn mode(&self) -> TermMode {
        self.pty.as_ref().map_or(TermMode::NONE, |pty| *pty.term.lock().mode())
    }

    fn send(&self, bytes: impl Into<Vec<u8>>) {
        if let Some(pty) = self.pty.as_ref().filter(|_| !self.ended) {
            pty.send(bytes);
        }
    }

    /// What the person typed. The newest output comes back into sight.
    fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(pty) = &self.pty {
            let mut term = pty.term.lock();
            if term.grid().display_offset() != 0 || term.selection.is_some() {
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
        }
        self.send(bytes);
        cx.emit(Told::Typed);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (key, mode) = (&event.keystroke, self.mode());
        let held = key.modifiers;
        let clipboard = if cfg!(target_os = "macos") { held.platform } else { held.control && held.shift };
        let pages = held.shift && !mode.contains(TermMode::ALT_SCREEN);
        match key.key.as_str() {
            "c" if clipboard => {
                let text = self.pty.as_ref().and_then(|pty| pty.term.lock().selection_to_string());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            "v" if clipboard => match cx.read_from_clipboard().map(|item| item.text().filter(|t| !t.is_empty())) {
                Some(Some(text)) => self.typed(keys::paste(&text, mode), cx),
                // Claude Code takes a picture from the clipboard itself when it sees ctrl-v.
                Some(None) => self.typed(vec![0x16], cx),
                None => {}
            },
            "enter" if self.ended => cx.emit(Told::Again),
            "pageup" if pages => self.scroll(Scroll::PageUp, cx),
            "pagedown" if pages => self.scroll(Scroll::PageDown, cx),
            _ => match keys::encode(key, mode) {
                Some(bytes) => self.typed(bytes, cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if let Some(pty) = &self.pty {
            pty.term.lock().scroll_display(scroll);
            cx.notify();
        }
    }

    /// The cell under a place on the screen, and which half of it.
    fn cell_at(&self, position: Point<Pixels>) -> ((usize, usize), Side) {
        let Some(metrics) = &self.metrics else { return ((0, 0), Side::Left) };
        let at = position - self.origin;
        let (x, y) = ((at.x / metrics.cell.width).max(0.0), (at.y / metrics.cell.height).max(0.0));
        let last = self.grid.columns.saturating_sub(1);
        let side = if x.fract() < 0.5 && x as usize <= last { Side::Left } else { Side::Right };
        ((last.min(x as usize), self.grid.lines.saturating_sub(1).min(y as usize)), side)
    }

    fn link_at(&self, cell: (usize, usize)) -> Option<String> {
        let term = self.pty.as_ref()?.term.lock();
        let at = place(cell, term.grid().display_offset());
        if let Some(link) = term.grid()[at].hyperlink() {
            return Some(link.uri().to_string()).filter(|l| l.starts_with("https://") || l.starts_with("http://"));
        }
        // An address can go on in the next line.
        let (start, end) = (term.line_search_left(at), term.line_search_right(at));
        let columns = self.grid.columns;
        let mut text = String::new();
        for line in start.line.0..=end.line.0 {
            text.extend((0..columns).map(|c| term.grid()[Place::new(alacritty_terminal::index::Line(line), Column(c))].c));
        }
        address(&text, (at.line.0 - start.line.0) as usize * columns + at.column.0).map(String::from)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.prevent_default();
        cx.stop_propagation();
        let (cell, side) = self.cell_at(event.position);
        let left = event.button == MouseButton::Left;
        if left && event.modifiers.secondary(cx) {
            if let Some(link) = self.link_at(cell) {
                cx.open_url(&link);
            }
            return;
        }
        if !event.modifiers.shift && self.report(Mouse::Press(event.button), cell, event.modifiers) {
            self.told = (Some(event.button), cell);
            return;
        }
        let Some(pty) = self.pty.as_ref().filter(|_| left) else { return };
        let kind = match event.click_count {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        let mut term = pty.term.lock();
        let at = place(cell, term.grid().display_offset());
        term.selection = Some(Selection::new(kind, at, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, inside: bool, cx: &mut Context<Self>) {
        let (cell, side) = self.cell_at(event.position);
        if self.selecting {
            let (Some(pty), Some(metrics)) = (&self.pty, &self.metrics) else { return };
            let mut term = pty.term.lock();
            let bottom = self.origin.y + metrics.cell.height * self.grid.lines as f32;
            if event.position.y < self.origin.y {
                term.scroll_display(Scroll::Delta(1));
            } else if event.position.y > bottom {
                term.scroll_display(Scroll::Delta(-1));
            }
            let at = place(cell, term.grid().display_offset());
            if let Some(selection) = &mut term.selection {
                selection.update(at, side);
            }
            return cx.notify();
        }
        let (button, last) = self.told;
        if (inside || button.is_some()) && cell != last {
            self.told.1 = cell;
            self.report(Mouse::Move(button), cell, event.modifiers);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.selecting && event.button == MouseButton::Left {
            self.selecting = false;
            if let Some(pty) = &self.pty {
                let mut term = pty.term.lock();
                if term.selection.as_ref().is_some_and(Selection::is_empty) {
                    term.selection = None;
                }
            }
            cx.notify();
        }
        if self.told.0 == Some(event.button) {
            self.told.0 = None;
            self.report(Mouse::Release(event.button), self.cell_at(event.position).0, event.modifiers);
        }
    }

    /// Tells the program about the mouse. False where it does not want to know.
    fn report(&self, event: Mouse, cell: (usize, usize), held: gpui_kit::Modifiers) -> bool {
        let bytes = keys::mouse(event, cell, held, self.mode()).filter(|_| !self.ended);
        bytes.map(|bytes| self.send(bytes)).is_some()
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(metrics) = &self.metrics else { return };
        self.scrolled += match event.delta {
            ScrollDelta::Pixels(delta) => delta.y / metrics.cell.height,
            ScrollDelta::Lines(delta) => delta.y,
        };
        let lines = self.scrolled.trunc();
        self.scrolled -= lines;
        let (up, count) = (lines > 0.0, lines.abs() as usize);
        if count == 0 {
            return;
        }
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
            let (cell, _) = self.cell_at(event.position);
            for _ in 0..count {
                self.report(Mouse::Wheel { up }, cell, event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let app = if mode.contains(TermMode::APP_CURSOR) { 'O' } else { '[' };
            self.send(format!("\x1b{app}{}", if up { 'A' } else { 'B' }).repeat(count));
        } else {
            self.scroll(Scroll::Delta(lines as i32), cx);
        }
    }

    /// Fits it to its place, and reads what changed.
    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let metrics = Metrics::new(window);
        let cell = metrics.cell;
        let fit = |space: Pixels, one: Pixels, least: usize| ((space / one) as usize).clamp(least, 1000);
        self.origin = bounds.origin;
        self.grid = Grid {
            columns: fit(bounds.size.width, cell.width, 10),
            lines: fit(bounds.size.height, cell.height, 2),
            cell: (f32::from(cell.width) as u16, f32::from(cell.height) as u16),
        };
        if let Some(launch) = self.launch.take() {
            self.start(launch, cx);
        }
        if let Some(pty) = &self.pty {
            pty.resize(self.grid);
            self.screen = Screen::read(pty, &metrics);
            if self.ended {
                self.screen.hide_cursor();
            }
        }
        self.metrics = Some(metrics);
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(metrics) = &self.metrics else { return };
        let focused = self.focus.is_focused(window) && window.is_window_active();
        self.screen.paint(bounds.origin, metrics, focused, window, cx);
        if let Some(at) = self.cursor_bounds().filter(|_| !self.composing.is_empty()) {
            paint::composing(&self.composing, at.origin, metrics, window, cx);
        }
    }

    fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        let ((column, line), cell) = (self.screen.cursor()?, self.metrics.as_ref()?.cell);
        Some(Bounds::new(self.origin + point(cell.width * column as f32, cell.height * line as f32), cell))
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, painted) = (cx.entity(), cx.entity());
        let screen = canvas(
            move |bounds, window, cx| this.update(cx, |this, cx| this.layout(bounds, window, cx)),
            move |bounds, (), window, cx| {
                painted.update(cx, |this, cx| this.paint(bounds, window, cx));
                let focus = painted.read(cx).focus.clone();
                window.handle_input(&focus, ElementInputHandler::new(bounds, painted.clone()), cx);
                // On the window, as a drag can leave the terminal before it ends.
                let moved = painted.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved.update(cx, |this, cx| this.mouse_moved(event, bounds.contains(&event.position), cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        painted.update(cx, |this, cx| this.mouse_up(event, cx));
                    }
                });
            },
        );
        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .when(!theme::is_glass(), |t| t.bg(theme::bg()))
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::wheel))
            .child(screen.size_full())
            .test_support()
    }
}

/// Only what an input method needs: the program itself keeps the text.
impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.composing.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        self.typed(text.as_bytes().to_vec(), cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = text.to_owned();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.cursor_bounds()
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn an_address_is_found_where_one_clicks() {
        let text = "See (https://a.dev/x?y=1). Or not http";
        assert_eq!(address(text, 8), Some("https://a.dev/x?y=1"));
        assert_eq!(address(text, 1), None);
        assert_eq!(address("é https://b.dev", 2), Some("https://b.dev"));
        assert_eq!(address("file:///etc/passwd", 3), None);
    }
}
