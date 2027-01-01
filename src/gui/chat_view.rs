//! How conversations look: their cards in the sidebar, the conversation itself, the place to write, and what was changed.

use super::chat::{LOOKED, Row, looked_at};
use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use super::parts::{self, Mark, Tipped as _};
use super::start::{converses, name_of, short};
use super::talk::{Change, Item, Mode, Question, Reply, State, Step, Talk, Wants, Words};
use super::theme::Tone;
use super::{Place, Shell, code, morph, motion, signs, theme};
use super::{SuggestAway, SuggestDown, SuggestTake, SuggestUp};
use crate::providers::{self, Login};
use crate::tui::view;
use gpui_kit::component::Selectable;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, ExternalPaths, Focusable as _, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    base::ElementExt as _,
    component::{
        Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        input::Textarea,
        text::{TextView, TextViewStyle},
    },
    div, img, list,
    prelude::FluentBuilder as _,
    px,
};
use std::path::Path;

/// The column of a conversation, which text and the place to write share.
const PANEL: f32 = 420.0;
/// From how much room on, a session and something beside it fit next to each other.
pub(super) const ROOM: f32 = 860.0;
/// With less than this, a session is named without its project.
const NAMES_PROJECT: f32 = 520.0;
/// How high the terminal below a conversation is.
const DRAWER: f32 = 240.0;
/// How many lines of output a step shows, however long it is.
const MOST_OUTPUT: usize = 400;
const MOST_LINES: usize = 3000;

/// 8 s, 2 min 14 s, 1 h 5 min.
fn lasted(ms: i64) -> String {
    let s = (ms / 1000).max(1);
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

fn sum(changes: &[Change]) -> (usize, usize) {
    changes.iter().map(Change::count).fold((0, 0), |(a, b), (c, d)| (a + c, b + d))
}

fn count((more, less): (usize, usize)) -> Stateful<Div> {
    let part = match theme::has_color() {
        false => parts::muted(format!("+{more} −{less}")),
        true => div()
            .flex()
            .gap_1()
            .child(div().text_color(theme::sign(Tone::Good)).child(format!("+{more}")))
            .child(div().text_color(theme::sign(Tone::Bad)).child(format!("−{less}"))),
    };
    let part = parts::figures(part.flex_none());
    parts::told(
        "count",
        part,
        format!("{} added, {less} removed", if more == 1 { "1 line".into() } else { format!("{more} lines") }),
    )
}

/// What a step does, or did once it is over.
fn verb(step: &Step) -> String {
    let now = match (step.state, step.verb.as_str()) {
        (State::Runs, "Ran") => "Run",
        (State::Runs, "Edited") => "Edit",
        (State::Runs, "Wrote") => "Write",
        (State::Runs, "Searched for") => "Search for",
        (State::Runs, "Searched the web for") => "Search the web for",
        (State::Runs, "Asked") => "Ask",
        (State::Runs, "Asked a helper:") => "Ask a helper:",
        (State::Runs, "Used the skill") => "Use the skill",
        (State::Runs, "Used") => "Use",
        (State::Runs, "Made a plan") => "Make a plan",
        // Declined, or it did not fit. Either way the file is as it was.
        (State::Failed, "Edited") => "Did not edit",
        (State::Failed, "Wrote") => "Did not write",
        (_, verb) => verb,
    };
    now.into()
}

pub(super) fn effort_name(effort: &str) -> String {
    match effort {
        "" => "Usual effort".into(),
        "xhigh" => "Extra high".into(),
        other => super::pages::sentence(other),
    }
}

impl Shell {
    pub(super) fn project_of(&self, folder: &Path) -> String {
        if self.is_contact_folder(folder) {
            return super::answers::NAME.into();
        }
        self.room_of(folder).unwrap_or_else(|| name_of(folder))
    }

    pub(super) fn talk_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(talk) = self.open_talk() else { return div().into_any_element() };
        let t = &talk.thread;
        let changes = talk.changes(0..t.items.len());
        let room = self.wide(window).0;
        let wide = room >= ROOM;
        let web = self.chats.web_open.contains(&t.id);
        // There is place for one of them.
        let panel = self.chats.changes && !web;
        // Keys would go to a place that is not there, and do nothing.
        let hidden = !wide && (panel || web);
        if hidden && self.chats.composer.as_ref().is_some_and(|c| c.area.focus_handle(cx).is_focused(window)) {
            window.focus(&self.focus, cx);
        }
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            // Where there is little room, the name of the session is what counts.
            .when(room >= NAMES_PROJECT, |title| {
                let project = parts::muted(self.project_of(&t.folder)).flex_none().font_weight(gpui_kit::FontWeight::NORMAL);
                let project = parts::told("project-name", project, short(t.place()));
                title.child(small_icon(IconName::Folder)).child(project).child(parts::muted("/").flex_none())
            })
            .child(div().min_w_0().truncate().child(t.title.clone()))
            .children(talk.remote.is_some().then(|| {
                let about = "Also in the Claude app and on claude.ai. Open it there under “More”";
                parts::told("remote", parts::lead(small_icon(IconName::Radio)), about)
            }))
            .children(self.pull_sign(cx));
        let (id, has_session, this) = (t.id.clone(), t.session.is_some(), cx.weak_entity());
        let stands = (t.settled, t.favourite);
        let remote = talk.remote.clone();
        let mut actions = Vec::new();
        let drawer = self.chats.drawers.contains(&t.id);
        let terminal = parts::key_button("drawer", IconName::SquareTerminal, "Terminal in its folder", &super::Drawer);
        let terminal = gpui_kit::component::Selectable::selected(terminal, drawer);
        let terminal = terminal.on_click(cx.listener(|this, _, window, cx| this.toggle_drawer(window, cx)));
        let (more, less) = sum(&changes);
        let label = if changes.is_empty() { "Changes".to_string() } else { format!("+{more} −{less}") };
        let button = parts::text_button("changes", label).icon(IconName::FileDiff);
        let button = gpui_kit::component::Selectable::selected(button, panel);
        let button = button
            .tooltip_with_action(
                if panel { "Hide the changes" } else { "Show what it changed, and commit it" },
                &super::Changes,
                Some(super::CONTEXT),
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)));
        actions.extend([button.into_any_element(), self.web_button(&t.id, cx).into_any_element(), terminal.into_any_element()]);
        let more = parts::icon_button("talk-more", IconName::Ellipsis, "More");
        let more = more.dropdown_menu(move |menu, _, _| talk_menu(menu, &id, stands, has_session, remote.clone(), &this));
        actions.push(more.into_any_element());
        actions.extend(self.side_buttons(cx));
        let lines = {
            // Rows are only asked for later, when the person’s own side is the one that counts again.
            let (this, left) = (cx.weak_entity(), self.left);
            list(self.chats.shown.list.clone(), move |n, _, cx| {
                let row = this.update(cx, |this, cx| this.on_side(left, |this| this.row_view(n, cx)));
                row.unwrap_or_else(|_| div().into_any_element())
            })
        };
        let writing = self.composer(cx);
        // The one that answers for this computer works alone.
        let who = (!t.contact).then(|| {
            // All in one, as half of the window can be narrow. What adds others stands at the end of the last line.
            let all = self.team_row(cx).unwrap_or_else(|| div().flex().flex_wrap().items_center().gap_1());
            below(all.child(self.team_actions(cx).ml_auto()), None)
        });
        // Back to the newest, for whoever reads further up.
        let up = self.chats.shown.list.is_scrolled_to_end() == Some(false);
        let newest = up.then(|| {
            let down =
                parts::icon_button("newest", IconName::ArrowDown, "Go to the newest").on_click(cx.listener(|this, _, _, cx| {
                    this.chats.shown.list.scroll_to_end();
                    cx.notify();
                }));
            let round = div().rounded_full().bg(theme::floating()).shadow(theme::shadow());
            let round = motion::come(round.child(down), "newest-comes", 0);
            div().absolute().bottom_2().left_0().right_0().flex().justify_center().child(round)
        });
        let shell = self.chats.shells.get(&t.id).filter(|_| drawer).map(|(view, _)| {
            let place = div().flex().flex_none().flex_col().h(px(DRAWER)).w_full();
            match theme::is_glass() {
                true => {
                    let well = div().flex_1().min_h_0().mx(px(parts::EDGE - 12.0)).mb_3().px(px(12.0)).py_2();
                    place.child(well.rounded(theme::corner(12.0)).bg(theme::well()).child(view.clone()))
                }
                false => {
                    let place = place.border_t_1().border_color(theme::line());
                    place.px(px(parts::EDGE)).pt_2().pb_1().child(view.clone())
                }
            }
        });
        let shell = shell.map(|shell| {
            let add = parts::text_button("add-output", "Add output to message").icon(IconName::TextQuote);
            let add = add.tooltip("What the last command wrote, or what is marked");
            let add = add.on_click(cx.listener(|this, _, window, cx| this.add_output(window, cx)));
            let close = parts::key_button("close-drawer", IconName::X, "Close the terminal", &super::Drawer);
            let close = close.on_click(cx.listener(|this, _, window, cx| this.toggle_drawer(window, cx)));
            let add = div().flex().items_center().rounded(theme::corner(8.0)).bg(theme::floating()).child(add).child(close);
            shell.relative().child(div().absolute().top_2().right(px(parts::EDGE)).occlude().child(add))
        });
        // The terminal keeps its size while the place for it opens and closes, or its program would draw itself anew.
        let place = div().flex().flex_none().flex_col().w_full().overflow_hidden().children(shell);
        let open = if drawer { 1.0 } else { 0.0 };
        let shell = motion::follow(place, "drawer-place", open, None, |place, t| place.h(px(DRAWER * t)));
        let talking = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(lines.flex_1().min_h_0().w_full().pt_2())
                            .contain_text_selection("said-text"),
                    )
                    .children(newest),
            )
            .child(column(div().pb(px(if who.is_some() { 8.0 } else { 16.0 })).child(writing).children(who)))
            .child(shell);
        let body = div().flex().flex_1().min_h_0().w_full();
        let screen = self.chats.screens.get(&t.id).filter(|_| web).map(|(screen, _)| screen.clone());
        // A question is never hidden behind what stands in the place of the conversation.
        let asked = hidden.then(|| self.ask_card(cx)).flatten();
        let alone = |inside: AnyElement| {
            let inside = div().flex().flex_1().min_h_0().w_full().child(inside);
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(inside)
                .children(asked.map(|ask| column(div().pt_2().child(ask))))
        };
        let body = match (panel, wide) {
            _ if let Some(screen) = screen => {
                let place = div().id("web").flex().flex_none().flex_col().h_full().child(screen);
                match wide {
                    true => {
                        let place = place.w(px((room * 0.5).floor())).border_l_1().border_color(theme::line());
                        body.child(talking).child(place)
                    }
                    false => body.child(alone(place.w_full().into_any_element())),
                }
            }
            (true, false) => body.child(alone(self.changes_panel(&changes, true, cx))),
            _ => {
                let inside = panel.then(|| self.changes_panel(&changes, false, cx));
                let place = div().flex().flex_none().h_full().overflow_hidden().children(inside);
                let open = if panel { 1.0 } else { 0.0 };
                body.child(talking).child(motion::follow(place, "changes-place", open, None, |place, t| place.w(px(PANEL * t))))
            }
        };
        let page = div().id("talk").flex().flex_col().flex_1().min_h_0();
        let page = page.child(parts::header(title, actions)).child(body);
        self.takes_files(page, "Drop files to add them to your message", cx).test_support().into_any_element()
    }

    /// Files from another program can be let go anywhere on the page, and it says so while they are held over it.
    fn takes_files(&self, page: Stateful<Div>, words: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let left = self.left;
        let card = div().flex().items_center().gap_2().px_5().py_3().rounded(theme::corner(12.0)).bg(theme::floating());
        let card = card.shadow(theme::shadow()).child(parts::icon(IconName::FilePlus)).child(words);
        let over =
            div().absolute().inset_3().rounded(theme::corner(14.0)).border_1().border_dashed().border_color(theme::muted());
        let over = over.bg(theme::hover()).flex().items_center().justify_center().child(card);
        let over = over.opacity(0.0).drag_over::<ExternalPaths>(|over, _, _, _| over.opacity(1.0));
        page.relative().child(gpui_kit::deferred(over)).on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
            this.go_to_side(left, window, cx);
            this.dropped(paths.paths().to_vec(), window, cx);
        }))
    }

    fn row_view(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(talk) = self.open_talk() else { return div().into_any_element() };
        let Some(row) = self.chats.shown.rows.get(n).cloned() else { return div().into_any_element() };
        let items = &talk.thread.items;
        let (name, new) = (row.name(), self.chats.shown.came.contains_key(&row.name()));
        let line = match row {
            Row::You(n) => {
                let Some(Item::You { text, images, .. }) = items.get(n) else { return div().into_any_element() };
                // Code in it looks like code. Everything else stays as it was typed.
                let words: Vec<AnyElement> = match text.contains('`') {
                    true => vec![markdown(format!("{}-{n}", talk.thread.id), text).into_any_element()],
                    false => vec![parts::text("words", text.clone()).into_any_element()],
                };
                let bubble = div().max_w(theme::column() * 0.8).rounded(theme::corner(14.0)).bg(theme::raised()).px_4().py_3();
                let pictures = images.iter().map(|path| {
                    img(path.clone())
                        .max_h(px(220.0))
                        .max_w(px(320.0))
                        .rounded(theme::corner(10.0))
                        .object_fit(ObjectFit::Contain)
                });
                let pictures = div().flex().flex_wrap().justify_end().gap_2().children(pictures);
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_2()
                    .py_3()
                    .when(!images.is_empty(), |line| line.child(pictures))
                    .when(!text.is_empty(), |line| line.child(bubble.children(words)))
            }
            Row::Said(n) => {
                let Some(Item::Said { text }) = items.get(n) else { return div().into_any_element() };
                let id = SharedString::from(format!("{}-{n}", talk.thread.id));
                // While it is still being written, a command in it is not whole.
                let whole = !(talk.writes && n + 1 == items.len());
                let this = whole.then(|| cx.weak_entity());
                div().py_2().child(answer(id, text, this))
            }
            Row::Note(n) => {
                let Some(Item::Note { text, bad }) = items.get(n) else { return div().into_any_element() };
                let sign = bad.then(|| div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
                let words = div().flex_1().min_w_0().child(parts::text("words", text.clone()));
                let words = if *bad { words } else { words.text_color(theme::muted()) };
                div().flex().items_start().gap_2().py_2().children(sign).child(words)
            }
            Row::Step(n) => {
                let Some(Item::Step(step)) = items.get(n) else { return div().into_any_element() };
                self.step_view(n, step, cx)
            }
            Row::Thought(n) => {
                let Some(Item::Thought { text }) = items.get(n) else { return div().into_any_element() };
                self.thought_view(n, text, cx)
            }
            Row::Looked { from, to, open } => {
                let press = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.unfold(from + LOOKED, cx);
                    this.focus_back(window, cx);
                });
                let row = parts::row(("looked", from), false).min_h(px(28.0)).text_color(theme::muted()).on_click(press);
                let row = row.child(parts::lead(small_icon(IconName::Search))).child(looked_at(&items[from..to]));
                let row = row.child(parts::chevron("sign", open));
                div().child(row.test_support())
            }
            Row::Foot { said, end } => {
                let (Some(Item::Said { text }), Some(Item::End { at, spent, .. })) = (items.get(said), items.get(end)) else {
                    return div().into_any_element();
                };
                let text = text.clone();
                let copy = parts::copy_button(format!("copy-answer-{said}"), text.into());
                let when = (*at > 0).then(|| match view::ago(*at).as_str() {
                    "now" => "Just now".to_string(),
                    time => format!("{time} ago"),
                });
                let foot = div().flex().items_center().gap_2().ml(px(-6.0)).pb_2().child(copy);
                let used = super::api::spent_line("turn-used", spent, &talk.thread.login);
                foot.children(when.map(|w| parts::muted(w).text_size(theme::letters(12.0)))).children(used)
            }
            Row::Fold { end, open } => {
                let Some(Item::End { ms, .. }) = items.get(end) else { return div().into_any_element() };
                let press = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.unfold(end, cx);
                    this.focus_back(window, cx);
                });
                let from = items[..end].iter().rposition(|i| matches!(i, Item::End { .. })).map_or(0, |n| n + 1);
                let steps = items[from..end].iter().filter(|i| matches!(i, Item::Step(_))).count();
                let steps = if steps == 1 { ", 1 step".to_string() } else { format!(", {steps} steps") };
                let row = parts::row(("fold", end), false).text_color(theme::muted()).on_click(press);
                let row = row.tipped(if open { "Show less" } else { "Show all it did on the way" });
                let row = row.child(parts::lead(small_icon(IconName::Clock)));
                div().py_1().child(
                    row.child(format!("Worked for {}{steps}", lasted(*ms))).child(parts::chevron("sign", open)).test_support(),
                )
            }
            Row::Changes { from, to } => {
                let changes = talk.changes(from..to);
                self.changed_files(&changes, cx)
            }
            Row::Works => {
                if !talk.asks.is_empty() {
                    let sign = parts::lead(parts::mark(Mark::Waits));
                    let line = div().flex().items_center().gap_2().py_2().child(sign).child(parts::muted("Waiting for you"));
                    return column(line).into_any_element();
                }
                let time = talk.began.map(|began| lasted(crate::wire::now() - began));
                let doing = talk.doing();
                let sign = motion::works(16.0, theme::sign(Tone::Works));
                // The word comes anew whenever it does something else, and the time beside it stays where it is.
                let word = motion::come(div().flex_none().child(doing), SharedString::from(format!("doing-{doing}")), 0);
                let line = div().flex().items_center().gap_2().py_2().child(sign).child(word);
                line.children(time.map(|time| parts::figures(parts::muted(time))))
            }
        };
        let line = div().id(SharedString::from(format!("row-{}-{}", name.0, name.1))).child(line);
        motion::come_if(column(div().child(line.test_support())), name, new).into_any_element()
    }

    fn unfold(&mut self, item: usize, cx: &mut Context<Self>) {
        let open = &mut self.chats.shown.open;
        if !open.remove(&item) {
            open.insert(item);
        }
        self.chats.shown.came.insert(("more", item), std::time::Instant::now());
        self.draw_again();
        self.chats.shown.list.remeasure();
        cx.notify();
    }

    fn step_view(&self, n: usize, step: &Step, cx: &mut Context<Self>) -> Div {
        let open = self.chats.shown.open.contains(&n);
        // What it is, once it is done. Until then, and when it went wrong, that is what counts.
        let (sign, about) = match step.state {
            State::Runs => (parts::mark(Mark::Works), "Goes on right now"),
            State::Done => (div().child(small_icon(signs::of_step(step))), "Done"),
            State::Failed => (parts::mark(Mark::Bad), "Went wrong"),
        };
        let has_more = !step.output.trim().is_empty() || !step.changes.is_empty();
        let first = step.what.lines().next().unwrap_or_default().to_string();
        let wrong = code::in_words(code::troubles(&step.output)).filter(|_| step.verb == "Ran");
        let row = parts::row(("step", n), false)
            .min_h(px(28.0))
            .text_color(theme::muted())
            .child(parts::told("sign", parts::lead(sign), about))
            .child(div().flex_none().child(verb(step)))
            .child(parts::told(
                "what",
                div().min_w_0().truncate().font_family(theme::mono()).text_size(theme::letters(12.5)).child(first),
                step.what.chars().take(600).collect::<String>(),
            ))
            .when(!step.changes.is_empty(), |row| row.child(count(sum(&step.changes))))
            .when_some(wrong, |row, words| row.child(parts::state(Mark::Bad, words).flex_none().text_color(theme::text())))
            .when(has_more, |row| {
                row.child(parts::chevron("chevron", open)).on_click(cx.listener(move |this, _, window, cx| {
                    this.unfold(n, cx);
                    this.focus_back(window, cx);
                }))
            });
        let more = (open && has_more).then(|| {
            let body = div().ml(px(24.0)).my_1().rounded(theme::corner(8.0)).bg(theme::raised()).py_2().overflow_hidden();
            match step.changes.is_empty() {
                false => body.children(step.changes.iter().enumerate().map(|(n, c)| div().id(("change", n)).child(hunks(c)))),
                true => {
                    let all = step.output.lines().count();
                    let body =
                        body.px_3().font_family(theme::mono()).text_size(theme::letters(12.0)).line_height(theme::letters(18.0));
                    // The line above shows only its beginning, and cannot be marked.
                    let whole = (step.verb == "Ran" || step.what.contains('\n'))
                        .then(|| div().pb_2().child(div().id("command").child(listing("a.sh", &step.what))));
                    let body = body.children(whole).child(output(step));
                    body.when(all > MOST_OUTPUT, |b| b.child(parts::muted(format!("{} more lines", all - MOST_OUTPUT))))
                }
            }
        });
        let new = self.chats.shown.came.get(&("more", n)).is_some_and(|since| motion::is_new(*since));
        div().child(row.test_support()).children(more.map(|more| motion::come_if(more, ("more", n), new)))
    }

    /// The beginning of a thought, or all of it.
    fn thought_view(&self, n: usize, text: &str, cx: &mut Context<Self>) -> Div {
        let open = self.chats.shown.open.contains(&n);
        // Some agents give each part a heading, which says nothing more here.
        let plain = text.replace("**", "");
        let plain = plain.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>();
        let long = plain.len() > 1 || plain.first().is_some_and(|l| l.chars().count() > 180);
        let words = match open {
            true => div().children(plain.iter().enumerate().map(|(n, l)| div().pb_1().child(parts::text(n, l.to_string())))),
            false => div().line_clamp(2).text_ellipsis().child(plain.join(" ")),
        };
        let row = parts::row(("thought", n), false)
            .items_start()
            .py_1()
            .text_color(theme::muted())
            .child(parts::told("sign", parts::lead(small_icon(IconName::Brain)), "What it thought"))
            .child(words.flex_1().min_w_0().text_size(theme::letters(13.0)).line_height(theme::letters(20.0)));
        let row = row.when(long, |row| {
            row.child(parts::chevron("chevron", open)).on_click(cx.listener(move |this, _, window, cx| {
                if open && parts::is_marked(window, cx) {
                    return;
                }
                this.unfold(n, cx);
                this.focus_back(window, cx);
            }))
        });
        div().child(row.test_support())
    }

    /// Which files a turn changed, below its answer.
    fn changed_files(&self, changes: &[Change], cx: &mut Context<Self>) -> Div {
        const MOST: usize = 6;
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(parts::lead(parts::icon(IconName::FileDiff)))
            .child(div().font_medium().child(match changes.len() {
                1 => "1 changed file".to_string(),
                n => format!("{n} changed files"),
            }))
            .child(count(sum(changes)))
            .child(div().flex_1())
            .child(
                parts::text_button("commit", "Commit…")
                    .icon(IconName::GitCommitHorizontal)
                    .tooltip("Choose files and write a message first")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_to_commit(window, cx))),
            )
            .child(
                parts::text_button("open-changes", "Show changes")
                    .icon(IconName::Eye)
                    .on_click(cx.listener(|this, _, _, cx| {
                        (this.chats.all_changes, this.chats.shows_pull) = (false, false);
                        if !this.chats.changes {
                            this.toggle_changes(cx);
                        }
                    }))
                    .mr(px(-parts::INSET)),
            );
        let files = changes.iter().take(MOST).map(|c| {
            let name = div().flex_1().min_w_0().truncate().text_color(theme::muted()).child(c.path.clone());
            let sign = parts::lead(small_icon(IconName::FileText));
            div().flex().items_center().gap_2().min_h(px(26.0)).child(sign).child(name).child(count(c.count()))
        });
        let card = div().rounded(theme::corner(12.0)).bg(theme::raised()).px_4().py_3().child(head).children(files);
        let rest = changes.len().saturating_sub(MOST);
        div().py_3().child(card.when(rest > 0, |card| card.child(parts::muted(format!("and {rest} more")))))
    }

    /// What this session changed, or everything that is not committed, whoever changed it.
    fn changes_panel(&self, own: &[Change], alone: bool, cx: &mut Context<Self>) -> AnyElement {
        let all = self.chats.all_changes;
        let known = self.open_talk().and_then(|t| self.chats.uncommitted.get(t.thread.place()));
        let nothing = Vec::new();
        let (changes, note) = match (all, known) {
            (false, _) if own.is_empty() => (own, Some("This session has changed no file yet".to_string())),
            (false, _) => (own, None),
            (_, None) => (&nothing[..], Some("Looking…".into())),
            (_, Some(Err(error))) => (&nothing[..], Some(super::pages::sentence(error))),
            (_, Some(Ok(list))) if list.is_empty() => (&nothing[..], Some("Everything is committed".into())),
            (_, Some(Ok(list))) => (&list[..], None),
        };
        let pull = self.open_pull();
        let shows = pull.filter(|_| self.chats.shows_pull);
        let side = |id: &'static str, label: &'static str, about: &'static str, to: bool| {
            let there = shows.is_none() && all == to;
            let button = parts::text_button(id, label).tooltip(about).map(|b| Selectable::selected(b, there));
            let button = button.when(!there, |b| b.text_color(theme::muted()));
            button.on_click(cx.listener(move |this, _, _, cx| {
                (this.chats.all_changes, this.chats.shows_pull) = (to, false);
                this.look_at_changes(cx);
                cx.notify();
            }))
        };
        let close = parts::key_button("close-changes", IconName::X, "Hide the changes", &super::Changes)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)));
        let head = div().flex().flex_none().items_center().gap_1().pl_2().pr_3().pb_2();
        let head = head.child(side("own-changes", "This session", "What this session changed", false));
        let head = head.child(side("all-changes", "Not committed", "Everything not committed here, whoever changed it", true));
        let head = head.children(pull.map(|pull| {
            let button = parts::text_button("pull-side", format!("#{}", pull.number)).icon(IconName::GitPullRequest);
            let button = button
                .tooltip("Its pull request")
                .map(|b| Selectable::selected(b, shows.is_some()))
                .when(shows.is_none(), |b| b.text_color(theme::muted()));
            button.on_click(cx.listener(|this, _, _, cx| {
                this.chats.shows_pull = true;
                this.look_at_pull(true, cx);
                cx.notify();
            }))
        }));
        let sums = (shows.is_none() && !changes.is_empty()).then(|| count(sum(changes)));
        let head = head.child(div().flex_1().flex().justify_end().children(sums)).child(close);
        let page = shows.map(|pull| self.pull_page(pull, cx));
        let (note, changes) = if page.is_some() { (None, &[][..]) } else { (note, changes) };
        let files = changes.iter().map(|c| {
            let name = div().flex().items_center().gap_2().px_4().pt_3().pb_1();
            let path = div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(c.path.clone());
            let path = parts::told(SharedString::from(c.path.clone()), path, c.path.clone());
            let name = name.child(parts::lead(small_icon(IconName::FileText)));
            let body = if c.hunks.is_empty() { parts::muted("Not a text").px_4() } else { hunks(c) };
            let whole = div().id(SharedString::from(format!("change-{}", c.path)));
            whole.child(name.child(path.flex_1()).child(count(c.count()))).child(body).test_support()
        });
        let some = page.is_none() && matches!(known, Some(Ok(list)) if !list.is_empty());
        let commit = parts::primary_button("commit-panel", "Commit…")
            .icon(IconName::GitCommitHorizontal)
            .on_click(cx.listener(|this, _, window, cx| this.ask_to_commit(window, cx)));
        div()
            .id("changes-panel")
            .flex()
            .flex_col()
            .min_h_0()
            .map(|panel| match alone {
                true => panel.flex_1(),
                false => panel.flex_none().w(px(PANEL)).border_l_1().border_color(theme::line()),
            })
            .child(head)
            .child(
                div()
                    .id("changes-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb_6()
                    .children(note.map(|n| parts::muted(n).px_4().pt_3()))
                    .children(files)
                    .children(page.into_iter().flatten()),
            )
            .when(some, |panel| panel.child(div().flex().flex_none().justify_end().px_4().py_3().child(commit)))
            .test_support()
            .contain_text_selection("changes-text")
            .into_any_element()
    }

    /// What the agent waits for, above the place to write.
    fn ask_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let talk = self.open_talk()?;
        let ask = talk.asks.first()?;
        let more = talk.asks.len() - 1;
        let head = div().flex().items_center().gap_2().child(parts::mark(Mark::Waits));
        let head = head.child(div().flex_1().font_medium().child(ask.title.clone()));
        let head = head.when(more > 0, |head| head.child(parts::muted(format!("{more} more after this"))));
        let press = |reply: Reply, cx: &mut Context<Self>| {
            Box::new(cx.listener(move |this, _: &ClickEvent, _: &mut Window, cx| this.reply(reply.clone(), cx)))
                as Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>
        };
        // Writing is an answer too, and nothing else would say so.
        // Its buttons go to a line of their own where both do not fit beside each other.
        let foot = |hint: &'static str, does: Vec<AnyElement>| {
            let hint = parts::muted(hint).flex_none().whitespace_nowrap().text_size(theme::letters(12.0));
            let does = div().flex().flex_wrap().justify_end().gap_1().ml_auto().children(does);
            div().flex().flex_wrap().items_center().gap_2().pt_3().pl(px(20.0)).child(hint).child(does)
        };
        let card = div().flex().flex_col().rounded(theme::corner(14.0)).bg(theme::raised()).px_4().py_3().mb_2().child(head);
        let card = match &ask.wants {
            Wants::Leave { always } => {
                let detail = (!ask.detail.is_empty()).then(|| {
                    // Below the words of the question, and not below its sign.
                    let words = div().id("ask-detail").ml(px(20.0)).mt_2().max_h(px(160.0)).overflow_y_scroll();
                    if super::desk::asked_for(ask).is_some() {
                        return words.text_color(theme::muted()).child(ask.detail.clone());
                    }
                    let words = words.font_family(theme::mono()).text_size(theme::letters(12.5)).text_color(theme::muted());
                    let rest = ask.detail.lines().count().saturating_sub(MOST_OUTPUT);
                    words
                        .child(match ask.title.as_str() {
                            "Run this command?" => listing("a.sh", &ask.detail),
                            "Change this file?" | "Write this file?" => proposed(&ask.detail),
                            _ => listing("", &ask.detail),
                        })
                        // Nobody should allow what they were not shown without knowing that.
                        .when(rest > 0, |words| words.child(format!("{rest} more lines are not shown")))
                });
                let no = parts::text_button("decline", "Decline").icon(IconName::X).tooltip("It goes on without this");
                let no = no.on_click(press(Reply::No(String::new()), cx));
                let session = always.then(|| {
                    let button = parts::text_button("allow-session", "Allow for this session").icon(IconName::CheckCheck);
                    button.tooltip("It does not ask about this again here").on_click(press(Reply::Always, cx))
                });
                let (word, about) = match super::desk::asked_for(ask) {
                    Some(_) => ("Allow", "Until you stop it, in this session"),
                    None => ("Allow once", "It asks the next time"),
                };
                let yes = parts::primary_button("allow", word).icon(IconName::Check).tooltip(about);
                let yes = yes.on_click(press(Reply::Yes, cx));
                let does = [Some(no), session, Some(yes)].into_iter().flatten().map(|b| b.into_any_element());
                card.children(detail).child(foot("Or write what it should do instead", does.collect()))
            }
            Wants::Plan(plan) => {
                let words = div().id("plan").ml(px(20.0)).mt_2().max_h(px(320.0)).overflow_y_scroll();
                let words = words.child(markdown("plan-text", plan));
                let no = parts::text_button("decline", "Keep planning")
                    .icon(IconName::ListTodo)
                    .on_click(press(Reply::No(String::new()), cx));
                let yes = parts::primary_button("allow", "Go on").icon(IconName::Play).on_click(press(Reply::Yes, cx));
                card.child(words)
                    .child(foot("Or write what should be different", vec![no.into_any_element(), yes.into_any_element()]))
            }
            Wants::Answers(questions) => {
                let one = questions.len() == 1 && !questions[0].several;
                let card = card.children(questions.iter().enumerate().map(|(n, q)| self.question(n, q, cx)));
                let picks = &self.chats.shown.picks;
                let ready = picks.len() == questions.len() && picks.iter().all(|p| !p.is_empty());
                let answer = parts::primary_button("answer", "Answer").disabled(!ready);
                let answer = answer.on_click(cx.listener(|this, _, _, cx| this.answer_picked(cx)));
                card.child(match one {
                    true => foot("Or write your own answer", Vec::new()),
                    false => foot("", vec![answer.into_any_element()]),
                })
            }
        };
        let id = SharedString::from(format!("ask-{}-{more}", ask.title));
        Some(motion::come(card, id, 0).into_any_element())
    }

    fn question(&self, n: usize, question: &Question, cx: &mut Context<Self>) -> Div {
        let picked = self.chats.shown.picks.get(n);
        let options = question.options.iter().enumerate().map(|(o, (label, about))| {
            let on = picked.is_some_and(|p| p.contains(&o));
            let row = parts::row(SharedString::from(format!("answer-{n}-{o}")), false)
                .child(parts::mark(if on { Mark::Good } else { Mark::Empty }))
                .child(div().flex_none().child(label.clone()));
            let row = row.when(about != label, |row| row.child(parts::muted(about.clone()).min_w_0().truncate()));
            row.on_click(cx.listener(move |this, _, window, cx| {
                this.pick(n, o, cx);
                this.focus_back(window, cx);
            }))
            .test_support()
        });
        div().pt_2().pl(px(20.0)).child(div().pb_1().child(question.text.clone())).children(options)
    }

    /// The place to write, with what counts for the next message, and above it what waits.
    pub(super) fn composer(&self, cx: &mut Context<Self>) -> Div {
        let new = self.place == Place::New;
        let to = if let Place::Agent(to) = &self.place { Some(to) } else { None };
        let talk = self.open_talk();
        let runs = talk.is_some_and(Talk::runs);
        let login = talk.map_or_else(|| Some(self.draft_login()), |t| providers::parse(&t.thread.login).ok());
        let options = talk.map_or(&self.chats.draft.options, |t| &t.thread.options);
        let nothing = Words::default();
        let words: &Words = match (talk, to) {
            (Some(talk), _) => &talk.thread.draft,
            (_, Some(to)) => self.chats.notes.get(to).unwrap_or(&nothing),
            _ => &self.chats.draft.words,
        };
        let empty = words.is_empty();
        let waiting = talk.into_iter().flat_map(|t| t.queue.iter().enumerate()).map(|(n, text)| {
            let sign = parts::lead(small_icon(IconName::Clock));
            let away =
                parts::icon_button(("unqueue", n), IconName::X, "Do not send it").on_click(cx.listener(move |this, _, _, cx| {
                    if let Place::Talk(id) = this.place.clone()
                        && let Some(talk) = this.chats.talk_mut(&id)
                        && n < talk.queue.len()
                    {
                        talk.queue.remove(n);
                    }
                    cx.notify();
                }));
            let words = div().flex_1().min_w_0().truncate().child(if text.text.is_empty() {
                "A picture".into()
            } else {
                text.text.replace('\n', " ")
            });
            let row = div().flex().items_center().gap_2().pl_4().pr_2().min_h(px(30.0));
            let row = row.child(sign).child(parts::muted("Sent when it is done").flex_none()).child(words).child(away);
            motion::come(row, ("waits", n), 0)
        });
        let waiting: Vec<_> = waiting.collect();

        let talks_here = to.is_some() || login.as_ref().is_some_and(converses);
        let mode = self.mode_menu(options.mode, login.as_ref(), cx);
        let model = to.is_none().then(|| self.model_button(cx));
        let ready = match new {
            true => self.chats.draft.folder.is_some() && !self.chats.draft.making && (!empty || !talks_here),
            false => !empty,
        };
        let round = |id: &'static str, icon: IconName, name: &'static str| {
            let of = self.chats.composer.as_ref().map_or("", |c| &c.of);
            let sign = morph::morph(format!("press-{of}"), icon, 16.0, theme::on_fill());
            let button = Button::new(id).primary().small().size(px(28.0)).p_0().rounded(px(999.0)).child(sign);
            button.accessibility_label(name).tooltip(name)
        };
        // While it works there is a way to stop it, and what is written then waits for its turn.
        let press = match runs && empty {
            true => {
                round("stop", IconName::Square, "Stop it").on_click(cx.listener(|this, _, window, cx| this.stop_talk(window, cx)))
            }
            false => {
                let name = if runs { "Send when it is done" } else { "Send" };
                let send = round("send-message", IconName::ArrowUp, name).disabled(!ready);
                send.on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
            }
        };
        // Its first icon stands below the first letter.
        let bar = div().flex().items_center().gap_1().pl(px(18.0 - parts::ICON_INSET)).pr_3().pb_3();
        let add = parts::icon_button("attach", IconName::Paperclip, "Add pictures or files")
            .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)));
        let context = self.mind_button(cx);
        let used = talk.and_then(|t| super::api::spent_line("used-up", &t.thread.used_up(), &t.thread.login));
        let speak = (super::dictate::THERE && talks_here).then(|| {
            parts::icon_button("dictate", IconName::Mic, "Dictate")
                .on_click(cx.listener(|this, _, window, cx| this.dictate(window, cx)))
        });
        let bar = bar.when(talks_here && to.is_none(), |bar| bar.child(add));
        let bar = bar.children(speak).when(talks_here && to.is_none(), |bar| bar.child(mode)).child(div().flex_1());
        let bar = bar.children(used).children(context).children(model).child(press);
        let area = self.chats.composer.as_ref().map(|c| {
            let this = cx.weak_entity();
            let area = Textarea::new(&c.area)
                .appearance(false)
                .aria_label("Message")
                .on_paste(move |item, window, cx| this.update(cx, |this, cx| this.paste(item, window, cx)).unwrap_or(false));
            div()
                .id("composer")
                .when(self.chats.suggest.is_some(), |field| field.key_context("KinwireSuggest"))
                .on_action(cx.listener(|this, _: &SuggestUp, _, cx| this.move_offer(-1, cx)))
                .on_action(cx.listener(|this, _: &SuggestDown, _, cx| this.move_offer(1, cx)))
                .on_action(cx.listener(|this, _: &SuggestTake, window, cx| this.take_offer(None, window, cx)))
                .on_action(cx.listener(|this, _: &SuggestAway, _, cx| {
                    this.chats.suggest = None;
                    cx.notify();
                }))
                .px_2()
                .pt_2()
                .child(area)
                .test_support()
        });
        let pictures = words.images.iter().enumerate().map(|(n, path)| {
            let away = parts::icon_button(("remove-picture", n), IconName::X, "Leave it out").on_click(cx.listener(
                move |this, _, window, cx| {
                    if let Some(words) = this.words().filter(|w| n < w.images.len()) {
                        words.images.remove(n);
                    }
                    this.focus_back(window, cx);
                    cx.notify();
                },
            ));
            let picture = img(path.clone()).size(px(56.0)).rounded(theme::corner(8.0)).object_fit(ObjectFit::Cover);
            motion::come(div().flex().items_start().child(picture).child(away), ("picture", n), 0)
        });
        let pictures: Vec<_> = pictures.collect();
        let field = div()
            .flex()
            .flex_col()
            .rounded(theme::corner(16.0))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::line())
            // Conversations take them on the whole page.
            .when(to.is_some(), |field| {
                field.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.attach(paths.paths().to_vec(), window, cx);
                }))
            })
            .when(!pictures.is_empty(), |field| field.child(div().flex().flex_wrap().gap_2().px_4().pt_3().children(pictures)))
            .when(talks_here, |field| field.children(area))
            .when(!talks_here, |field| {
                let name = login.as_ref().map_or("This agent", |l| l.provider.name);
                field.child(parts::muted(format!("{name} is opened in a terminal here.")).px_4().pt_4().pb_3())
            })
            .child(bar);
        div()
            .flex()
            .flex_col()
            .children(self.ask_card(cx))
            .children(self.desk_line(cx))
            .children(waiting)
            .child(div().relative().children(self.offers(new, cx)).child(field))
    }

    /// Commands and files that fit to what is being written.
    fn offers(&self, new: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggest = self.chats.suggest.as_ref()?;
        let rows = suggest.offers.iter().enumerate().map(|(n, offer)| {
            parts::row(("offer", n), n == suggest.at)
                .mx_0()
                .min_h(px(30.0))
                .child(parts::lead(small_icon(offer.icon)))
                .child(div().flex_none().child(offer.label.clone()))
                .child(parts::muted(offer.about.clone()).flex_1().min_w_0().truncate())
                .on_click(cx.listener(move |this, _, window, cx| this.take_offer(Some(n), window, cx)))
                .test_support()
        });
        let card = div().id("offered").flex().flex_col().p_1().mb_2().rounded(theme::corner(12.0)).bg(theme::floating());
        let card = card.max_h(px(if new { 176.0 } else { 264.0 })).overflow_y_scroll().track_scroll(&self.chats.offered);
        let card = card.shadow(theme::shadow()).children(rows);
        // Over what is above, so that the place to write stays where it is.
        let place = div().absolute().left_0().right_0().bottom(gpui_kit::relative(1.0)).occlude();
        Some(gpui_kit::deferred(place.child(motion::come(card, "offers", 0))).with_priority(1).into_any_element())
    }

    fn mode_menu(&self, now: Mode, login: Option<&Login>, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let modes = login.map_or_else(|| Mode::ALL.into(), |l| Mode::of(l.provider));
        let now = if modes.contains(&now) { now } else { modes[0] };
        // The one that never asks should not look like the others.
        let sign =
            parts::small_sign(signs::of_mode(now)).when(now == Mode::Full, |sign| sign.text_color(theme::sign(Tone::Waits)));
        parts::sign_button("mode", sign, now.name(), false)
            .when(now == Mode::Full, |button| button.text_color(theme::sign(Tone::Waits)))
            .tooltip(super::pages::sentence(now.about()))
            .dropdown_menu(move |menu, _, _| {
                modes.iter().copied().fold(menu, |menu, mode| {
                    let this = this.clone();
                    let label = format!("{}: {}", mode.name(), mode.about());
                    menu.item(PopupMenuItem::new(label).icon(signs::of_mode(mode)).checked(mode == now).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.choose_options(|o| o.mode = mode, cx));
                        },
                    ))
                })
            })
            .into_any_element()
    }

    /// The page for the next conversation: only the place to write, and below it where and with whom.
    pub(super) fn new_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.chats.draft;
        let place = draft.folder.as_deref();
        let private = place.is_some_and(|f| self.room_of(f).is_none());
        let branch = place.and_then(|f| self.chats.branches.get(f)).cloned();
        let where_to = div().flex().flex_wrap().items_center().gap_1();
        let where_to = where_to.child(self.project_menu(cx));
        let where_to = where_to.when_some(branch, |row, branch| row.child(self.checkout_menu(branch, cx)));
        let head = match place {
            Some(folder) => format!("What should happen in {}?", self.project_of(folder)),
            None => "Choose a project first".into(),
        };
        let note = match (self.chats.draft.making, private) {
            (true, _) => Some("Making its worktree…".to_string()),
            (_, true) => Some("This folder is not linked as a project, so only your own computers can reach the session.".into()),
            _ => self.lead_note(),
        };
        let logo = div().flex().justify_center().pb_5().child(Icon::default().path(super::LOGO).size(px(44.0)));
        let title = div()
            .text_size(theme::letters(22.0))
            .line_height(theme::letters(30.0))
            .font_medium()
            .text_center()
            .pb_6()
            .child(head);
        let middle = column(
            div()
                .child(motion::come(logo, "logo", 0))
                .child(motion::come(title, "asks", 1))
                .child(motion::come(self.composer(cx), "writes", 2))
                .child(motion::come(below(where_to, Some(self.team_actions(cx))), "where", 3))
                .children(self.team_row(cx).map(|who| motion::come(below(who, None).pt_1(), "who", 4)))
                .children(note.map(|n| parts::muted(n).pl_4().pt_3())),
        );
        let page = div().id("new-page").flex().flex_col().flex_1().min_h_0();
        let page = page
            .child(parts::header("New session", self.side_buttons(cx)))
            .child(div().flex().flex_col().flex_1().justify_center().pb(px(parts::HEADER * 2.0)).child(middle));
        self.takes_files(page, "Drop files to add them, or a folder to work in it", cx).test_support().into_any_element()
    }

    fn project_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let (this, rooms, now) = (cx.weak_entity(), self.rooms(), self.chats.draft.folder.clone());
        let label = now.as_deref().map_or("Choose a project".into(), |f| self.project_of(f));
        let about = now.as_deref().map_or("Where it works".into(), short);
        let button = parts::sign_button("project", parts::small_sign(IconName::Folder), label, true).tooltip(about);
        button
            .dropdown_menu(move |mut menu, _, _| {
                for (name, path) in &rooms {
                    let (this, path) = (this.clone(), path.clone());
                    let item = PopupMenuItem::new(format!("{name}  {}", short(&path)))
                        .icon(IconName::Folder)
                        .checked(now.as_ref() == Some(&path));
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.set_project(Some(path.clone()), cx));
                    }));
                }
                let this = this.clone();
                let menu = if rooms.is_empty() { menu } else { menu.separator() };
                let hub = this.clone();
                menu.item(PopupMenuItem::new("Another folder…").icon(IconName::FolderPlus).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_project(window, cx));
                }))
                .item(PopupMenuItem::new("From GitHub…").icon(IconName::FolderGit2).on_click(
                    move |_, window, cx| {
                        let _ = hub.update(cx, |this, cx| this.ask_to_clone(window, cx));
                    },
                ))
            })
            .into_any_element()
    }

    fn checkout_menu(&self, branch: String, cx: &mut Context<Self>) -> AnyElement {
        let (this, own) = (cx.weak_entity(), self.chats.draft.worktree);
        let label = if own { "New worktree".to_string() } else { branch.clone() };
        let button = parts::sign_button("checkout", parts::small_sign(IconName::GitBranch), label, true);
        button
            .tooltip(if own { "It works in a copy of its own" } else { "It works in the project itself" })
            .dropdown_menu(move |menu, _, _| {
                let itself = (false, IconName::Folder, format!("The project itself, on {branch}"));
                [itself, (true, IconName::GitBranch, format!("New worktree, from {branch}"))].into_iter().fold(
                    menu,
                    |menu, (to, icon, label)| {
                        let this = this.clone();
                        menu.item(PopupMenuItem::new(label).icon(icon).checked(to == own).on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.chats.draft.worktree = to;
                                cx.notify();
                            });
                        }))
                    },
                )
            })
            .into_any_element()
    }
}

/// A row below the place where one writes. Its first sign stands below the first letter, and its last words end where the button
/// that sends does.
fn below(row: Div, does: Option<Div>) -> Div {
    let row = div().flex_1().min_w_0().child(row);
    let all = div().flex().items_start().gap_2().pt_2();
    all.pl(px(19.0 - parts::INSET)).pr(px(13.0 - parts::INSET)).child(row).children(does)
}

/// Everything in the middle column.
pub(super) fn column(inside: Div) -> Div {
    let inside = inside.w_full().max_w(theme::column());
    div().w_full().flex().justify_center().px(px(parts::EDGE)).child(inside)
}

pub(super) fn talk_menu(
    menu: PopupMenu,
    id: &str,
    (settled, favourite): (bool, bool),
    has_session: bool,
    remote: Option<String>,
    this: &WeakEntity<Shell>,
) -> PopupMenu {
    type Does = fn(&mut Shell, &str, &mut Window, &mut Context<Shell>);
    let item = |label: &'static str, icon: IconName, does: Does| {
        let (this, id) = (this.clone(), id.to_string());
        PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| does(this, &id, window, cx));
        })
    };
    let (settle, sign) = if settled { ("Bring back", IconName::Inbox) } else { ("Settle", IconName::Archive) };
    let (star, star_sign) = match favourite {
        true => ("Remove from favourites", IconName::StarOff),
        false => ("Add to favourites", IconName::Star),
    };
    let terminal = item("Go on in a terminal", IconName::SquareTerminal, Shell::talk_in_terminal).disabled(!has_session);
    let menu = menu.item(item("Open beside", IconName::Columns2, Shell::open_beside)).separator();
    let menu = match remote {
        Some(link) => menu
            .item(PopupMenuItem::new("Open in the Claude app").icon(IconName::Radio).on_click(move |_, _, cx| cx.open_url(&link)))
            .item(item("Stop Remote Control", IconName::X, |this, id, _, cx| this.follow_talk(id, false, cx))),
        None => menu.item(item("Remote Control", IconName::Radio, |this, id, _, cx| this.follow_talk(id, true, cx))),
    };
    menu.separator()
        .item(item("Commit…", IconName::GitCommitHorizontal, |this, id, window, cx| {
            this.go_to_talk(id, window, cx);
            this.ask_to_commit(window, cx);
        }))
        .separator()
        .item(item("Rename…", IconName::Pencil, Shell::ask_name))
        .item(item(star, star_sign, |this, id, _, cx| this.favour_talk(id, cx)))
        .item(item(settle, sign, |this, id, _, cx| this.settle_talk(id, cx)))
        .item(terminal)
        .separator()
        .item(item("Delete…", IconName::Trash, Shell::ask_to_delete))
}

/// What an agent says, with its code as code.
pub(super) fn markdown(id: impl Into<gpui_kit::ElementId>, text: &str) -> TextView {
    answer(id, text, None)
}

/// The same with a button for each command that the person can run, where there is a terminal for it.
fn answer(id: impl Into<gpui_kit::ElementId>, text: &str, runs: Option<WeakEntity<Shell>>) -> TextView {
    // Nothing knows this one, and it reads like its parent.
    let text = text.replace("```luau", "```lua");
    let view = TextView::markdown(id, text).selectable(true).on_link_click(|address, _, _, cx| parts::open_page(address, cx));
    // The buttons have a place of their own above the code, as they would hide the end of a long first line.
    let view = view.style(TextViewStyle::default().code_block(gpui_kit::StyleRefinement::default().pt(px(38.0))));
    view.code_block_actions(move |block, _, _| {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let code = block.code();
        let mut key = DefaultHasher::new();
        code.hash(&mut key);
        let name = block.lang().filter(|l| !l.is_empty()).map(|l| parts::muted(l).text_size(theme::letters(11.0)));
        let key = key.finish();
        let command = super::run::command_in(&block.lang().unwrap_or_default(), &code);
        let run = runs.clone().zip(command).map(|(this, command)| {
            let button = parts::text_button(SharedString::from(format!("run-code-{key:x}")), "Run").icon(IconName::Play);
            button.tooltip("Runs it in the terminal of this session").on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.run_here(&command, window, cx));
            })
        });
        let copy = parts::copy_button(format!("copy-code-{key:x}"), code);
        div().flex().items_center().gap_1().pl_2().children(name).children(run).child(copy)
    })
}

/// A line of code with what it is made of.
fn read_line(n: usize, text: String, parts: Option<&code::Parts>) -> gpui_kit::base::SelectableText {
    let line = parts::text(("line", n), text);
    match parts {
        Some(parts) if !parts.is_empty() => line.highlights(code::styles(parts)),
        _ => line,
    }
}

fn listing(name: &str, text: &str) -> Div {
    let lines: Vec<String> = text.lines().take(MOST_OUTPUT).map(|l| l.replace('\t', "    ")).collect();
    let parts = code::read(name, &lines, false);
    div().children(lines.into_iter().enumerate().map(|(n, l)| div().min_h(px(18.0)).child(read_line(n, l, parts.get(n)))))
}

/// What a file would become: where it is, and then the lines that go and come.
fn proposed(text: &str) -> Div {
    div().children(text.lines().take(MOST_OUTPUT).enumerate().map(|(n, line)| {
        let ground = match line.chars().next() {
            Some('+') if n > 0 => Some(theme::behind_line(true)),
            Some('−') if n > 0 => Some(theme::behind_line(false)),
            _ => None,
        };
        let words = parts::text(("proposed", n), line.replace('\t', "    "));
        div().min_h(px(18.0)).px_1().ml(px(-4.0)).when_some(ground, |row, ground| row.bg(ground)).child(words)
    }))
}

/// The number a line of a file begins with, where an agent was given them along.
fn numbered(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start();
    let (number, text) = rest.split_once(['\t', '→'])?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some((number, text))
}

/// What a step gave back. A file that was read looks like one, and what is wrong in the rest stands out.
fn output(step: &Step) -> Div {
    let lines: Vec<&str> = step.output.lines().take(MOST_OUTPUT).collect();
    if step.verb == "Read" {
        let split: Vec<_> = lines.iter().map(|l| numbered(l).map_or((None, *l), |(n, text)| (Some(n), text))).collect();
        let texts: Vec<String> = split.iter().map(|(_, text)| text.replace('\t', "    ")).collect();
        let parts = code::read(&step.what, &texts, false);
        let some = split.iter().any(|(n, _)| n.is_some());
        let rows = split.into_iter().zip(texts).enumerate().map(|(n, ((number, _), text))| {
            let number = some.then(|| parts::muted(number.unwrap_or_default().to_string()).flex_none().w(px(40.0)));
            let words = div().flex_1().min_w_0().child(read_line(n, text, parts.get(n)));
            div().flex().items_start().min_h(px(18.0)).children(number).child(words)
        });
        return div().children(rows);
    }
    let some = lines.iter().any(|l| code::trouble(l).is_some());
    div().children(lines.into_iter().enumerate().map(|(n, line)| {
        let trouble = code::trouble(line);
        let sign = match trouble {
            Some(code::Trouble::Error) => parts::mark(Mark::Bad),
            Some(code::Trouble::Warning) => parts::mark(Mark::Waits),
            None => parts::mark(Mark::None),
        };
        let words = div().flex_1().min_w_0().child(parts::text(("line", n), line.replace('\t', "    ")));
        // Where something is wrong, the rest steps back.
        let words = match (some, trouble) {
            (true, None) => words.text_color(theme::muted()),
            (_, Some(code::Trouble::Error)) => words.font_weight(gpui_kit::FontWeight::BOLD).text_color(theme::sign(Tone::Bad)),
            (_, Some(_)) => words.font_weight(gpui_kit::FontWeight::BOLD).text_color(theme::sign(Tone::Waits)),
            _ => words,
        };
        div().flex().items_start().gap_2().min_h(px(18.0)).when(some, |row| row.child(sign.h(px(18.0)))).child(words)
    }))
}

/// The lines that came and went. What came stands on a ground, and what went steps back.
fn hunks(change: &Change) -> Div {
    let mut left = MOST_LINES;
    let blocks = change.hunks.iter().enumerate().map(|(n, hunk)| {
        let (mut old, mut new) = (hunk.old, hunk.new);
        let shown = left.min(hunk.lines.len());
        left -= shown;
        let texts: Vec<String> = hunk.lines.iter().take(shown).map(|l| l.replace('\t', "    ")).collect();
        let parts = code::read(&change.path, &texts, true);
        let lines = texts.into_iter().enumerate().map(|(at, line)| {
            let sign = line.chars().next().unwrap_or(' ');
            let number = if sign == '-' { old } else { new };
            old += u64::from(sign != '+');
            new += u64::from(sign != '-');
            let text = line.get(1..).unwrap_or_default().to_string();
            let words = div().flex_1().min_w_0().child(read_line(at, text, parts.get(at)));
            let row = div().flex().items_start().px_4().min_h(px(18.0));
            let row = row
                .child(parts::muted(number.to_string()).flex_none().w(px(36.0)))
                .child(div().flex_none().w(px(14.0)).child(if sign == '-' { "−".into() } else { sign.to_string() }).map(|s| {
                    match sign {
                        '+' => s.text_color(theme::sign(Tone::Good)),
                        '-' => s.text_color(theme::sign(Tone::Bad)),
                        _ => s,
                    }
                }))
                .child(words);
            match sign {
                '+' => row.bg(theme::behind_line(true)),
                '-' => row.text_color(theme::muted()).bg(theme::behind_line(false)),
                _ => row,
            }
        });
        let lines: Vec<Div> = lines.collect();
        div().id(("hunk", n)).when(n > 0, |d| d.pt_2()).children(lines)
    });
    let blocks: Vec<Stateful<Div>> = blocks.collect();
    let all: usize = change.hunks.iter().map(|h| h.lines.len()).sum();
    div()
        .font_family(theme::mono())
        .text_size(theme::letters(12.0))
        .line_height(theme::letters(18.0))
        .children(blocks)
        .when(all > MOST_LINES, |d| d.child(parts::muted(format!("{} more lines", all - MOST_LINES)).px_4()))
}

#[cfg(test)]
mod tests {
    use super::{lasted, numbered};

    #[test]
    fn the_numbers_of_a_file_are_told_from_its_text() {
        assert_eq!(numbered("    12→fn go()"), Some(("12", "fn go()")));
        assert_eq!(numbered("3\t\tx"), Some(("3", "\tx")));
        assert!(numbered("a\tb").is_none() && numbered("→ x").is_none() && numbered("12").is_none());
    }

    #[test]
    fn times_are_said_shortly() {
        assert_eq!([400, 8_000, 134_000, 3_900_000].map(lasted), ["1 s", "8 s", "2 min 14 s", "1 h 5 min"]);
    }
}
