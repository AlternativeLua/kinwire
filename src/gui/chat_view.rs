//! How conversations look: their cards in the sidebar, the conversation itself, the place to write, and what was changed.

use super::chat::{Chats, LOOKED, Row, looked_at};
use super::layers::small_icon;
use super::parts::{self, Mark};
use super::start::{converses, name_of, short};
use super::talk::{Change, Item, Mode, Question, Reply, State, Step, Talk, Wants, Words};
use super::{Place, Shell, motion, signs, theme};
use super::{SuggestAway, SuggestDown, SuggestTake, SuggestUp};
use crate::providers::{self, Login};
use crate::tui::view;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, ExternalPaths, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    base::Side,
    component::{
        Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        clipboard::Clipboard,
        input::Textarea,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        text::TextView,
    },
    div, img, list,
    prelude::FluentBuilder as _,
    px,
};
use std::path::Path;

/// The column of a conversation, which text and the place to write share.
const COLUMN: f32 = 760.0;
const PANEL: f32 = 420.0;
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
    let part = parts::figures(parts::muted(format!("+{more} −{less}")).flex_none());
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
        (_, verb) => verb,
    };
    now.into()
}

fn effort_name(effort: &str) -> String {
    match effort {
        "" => "Usual effort".into(),
        "xhigh" => "Extra high".into(),
        other => super::pages::sentence(other),
    }
}

impl Shell {
    pub(super) fn project_of(&self, folder: &Path) -> String {
        self.room_of(folder).unwrap_or_else(|| name_of(folder))
    }

    /// The cards of all conversations, and of the terminals that are open. The newest first, and what is settled below.
    pub(super) fn cards(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut talks: Vec<&Talk> = self.chats.talks.iter().collect();
        // Those that wait for the person come first.
        talks.sort_by_key(|t| (t.asks.is_empty(), std::cmp::Reverse(t.thread.used)));
        let (settled, open): (Vec<_>, Vec<_>) = talks.into_iter().partition(|t| t.thread.settled);
        // Each comes once, when there is a new one or when those below are unfolded.
        let come = |id: String, n: usize, card: AnyElement| {
            let line = div().flex().flex_none().flex_col().child(card);
            motion::come(line, SharedString::from(format!("come-{id}")), n).into_any_element()
        };
        let terminals = self.sessions.iter().enumerate();
        let mut out: Vec<_> = terminals.map(|(n, s)| come(s.id.to_string(), n, self.terminal_card(s, cx))).collect();
        out.extend(open.into_iter().enumerate().map(|(n, t)| come(t.thread.id.clone(), n, self.card_of(t, cx))));
        if !settled.is_empty() {
            let shown = self.chats.settled;
            let head = parts::side_row(
                "settled",
                parts::lead(parts::chevron("settled-sign", shown)),
                "Settled",
                false,
                cx.listener(|this, _, _, cx| {
                    this.chats.settled = !this.chats.settled;
                    cx.notify();
                }),
            );
            let head = head.tooltip(parts::tip("What you put aside. A new message brings it back"));
            out.push(head.mt_2().child(parts::muted(settled.len().to_string())).test_support().into_any_element());
            if shown {
                // Not the same as above, or one that was just settled would not come here.
                let name = |t: &Talk| format!("settled-{}", t.thread.id);
                out.extend(settled.into_iter().enumerate().map(|(n, t)| come(name(t), n, self.card_of(t, cx))));
            }
        }
        out
    }

    fn side_card(
        id: SharedString,
        chosen: bool,
        (kind, project): (IconName, String),
        right: AnyElement,
        title: String,
        branch: Option<String>,
        icon: &'static str,
    ) -> Stateful<Div> {
        let small = |div: Div| div.text_size(px(12.0)).line_height(px(16.0));
        let top = small(div()).flex().items_center().justify_between().gap_2();
        let from = div().flex().items_center().gap_1().min_w_0().text_color(theme::muted());
        let from = from.child(Icon::new(kind).size(px(12.0))).child(div().min_w_0().truncate().child(project));
        let top = top.child(from).child(right);
        let name = div().flex().items_center().gap_2().child(div().flex_1().min_w_0().truncate().child(title));
        let sign = parts::agent_icon(icon);
        // The sign of the agent ends the last line, whichever that is.
        let (name, below) = match branch {
            None => (name.child(sign), None),
            Some(branch) => {
                let below = small(div()).flex().items_center().gap_1().text_color(theme::muted());
                let below = below.child(Icon::new(IconName::GitBranch).size(px(12.0)));
                (name, Some(below.child(div().flex_1().min_w_0().truncate().child(branch)).child(sign)))
            }
        };
        div()
            .id(id)
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(3.0))
            .px_2()
            .py_2()
            .mb(px(2.0))
            .rounded(px(8.0))
            .map(|card| if chosen { card.bg(theme::selected()) } else { card.hover(|c| c.bg(theme::hover())) })
            .active(|card| card.bg(theme::selected()))
            .child(top)
            .child(name)
            .children(below)
    }

    fn terminal_card(&self, s: &super::Open, cx: &mut Context<Self>) -> AnyElement {
        let id = s.id;
        let right = match (s.calls, &s.over) {
            (true, _) => parts::state(Mark::Waits, "Needs you"),
            (_, Some(_)) => parts::state(Mark::Empty, "Ended"),
            _ => parts::muted("Terminal"),
        };
        let title = if s.title.is_empty() { "Terminal".into() } else { s.title.clone() };
        let project = (IconName::SquareTerminal, self.project_of(&s.launch.folder));
        let chosen = self.place == Place::Terminal(id);
        let about = format!("{title}\n{}", short(&s.launch.folder));
        Self::side_card(format!("terminal-{id}").into(), chosen, project, right.into_any_element(), title, None, s.icon)
            .tooltip(parts::tip(about))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_session(id, window, cx)))
            .test_support()
            .into_any_element()
    }

    fn card_of(&self, talk: &Talk, cx: &mut Context<Self>) -> AnyElement {
        let t = &talk.thread;
        let id = t.id.clone();
        let right = match Chats::state(talk) {
            Some((sign, word)) => parts::state(sign, word).flex_none(),
            None => parts::muted(view::ago(t.used)).flex_none(),
        };
        let icon = providers::parse(&t.login).map_or("", |l| l.provider.icon);
        let branch = self.chats.branches.get(t.place()).cloned().or_else(|| t.worktree.as_ref().map(|w| w.branch.clone()));
        let chosen = self.place == Place::Talk(id.clone());
        let project = (IconName::Folder, self.project_of(&t.folder));
        let agent = providers::parse(&t.login).map(|l| l.name()).unwrap_or_default();
        let on = branch.as_ref().map(|b| format!("\nBranch {b}")).unwrap_or_default();
        let whole = format!("{}\n{}{on}\n{agent}", t.title, short(&t.folder));
        let (to, this, about) = (id.clone(), cx.weak_entity(), id.clone());
        let settled = t.settled;
        let has_session = t.session.is_some();
        Self::side_card(id.into(), chosen, project, right.into_any_element(), t.title.clone(), branch, icon)
            .tooltip(parts::tip(whole))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_talk(&to, window, cx)))
            .test_support()
            .context_menu(move |menu, _, _| talk_menu(menu, &about, settled, has_session, &this))
            .into_any_element()
    }

    pub(super) fn talk_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(talk) = self.open_talk() else { return div().into_any_element() };
        let t = &talk.thread;
        let changes = talk.changes(0..t.items.len());
        let wide = f32::from(window.viewport_size().width) - parts::side() >= 860.0;
        let panel = self.chats.changes;
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(small_icon(IconName::Folder))
            .child(parts::told(
                "project-name",
                parts::muted(self.project_of(&t.folder)).flex_none().font_weight(gpui_kit::FontWeight::NORMAL),
                short(t.place()),
            ))
            .child(parts::muted("/").flex_none())
            .child(div().min_w_0().truncate().child(t.title.clone()));
        let (id, settled, has_session, this) = (t.id.clone(), t.settled, t.session.is_some(), cx.weak_entity());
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
        actions.extend([button.into_any_element(), terminal.into_any_element()]);
        let more = parts::icon_button("talk-more", IconName::Ellipsis, "More");
        actions.push(more.dropdown_menu(move |menu, _, _| talk_menu(menu, &id, settled, has_session, &this)).into_any_element());
        let lines = {
            let this = cx.weak_entity();
            list(self.chats.shown.list.clone(), move |n, _, cx| {
                let row = this.update(cx, |this, cx| this.row_view(n, cx));
                row.unwrap_or_else(|_| div().into_any_element())
            })
        };
        let writing = self.composer(cx);
        // Back to the newest, for whoever reads further up.
        let up = self.chats.shown.list.is_scrolled_to_end() == Some(false);
        let newest = up.then(|| {
            let down =
                parts::icon_button("newest", IconName::ArrowDown, "Go to the newest").on_click(cx.listener(|this, _, _, cx| {
                    this.chats.shown.list.scroll_to_end();
                    cx.notify();
                }));
            let round = div().rounded_full().bg(theme::floating()).border_1().border_color(theme::rim()).shadow(theme::shadow());
            let round = motion::come(round.child(down), "newest-comes", 0);
            div().absolute().bottom_2().left_0().right_0().flex().justify_center().child(round)
        });
        let shell = self.chats.shells.get(&t.id).filter(|_| drawer).map(|(view, _)| {
            let place = div().flex().flex_none().flex_col().h(px(DRAWER)).w_full();
            match theme::is_glass() {
                true => {
                    let well = div().flex_1().min_h_0().mx(px(parts::EDGE - 12.0)).mb_3().px(px(12.0)).py_2();
                    place.child(well.rounded(px(12.0)).bg(theme::well()).child(view.clone()))
                }
                false => {
                    let place = place.border_t_1().border_color(theme::line());
                    place.px(px(parts::EDGE)).pt_2().pb_1().child(view.clone())
                }
            }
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
                    .child(lines.flex_1().min_h_0().w_full().pt_2())
                    .children(newest),
            )
            .child(column(div().pb_4().child(writing)))
            .child(shell);
        let body = div().flex().flex_1().min_h_0().w_full();
        let body = match (panel, wide) {
            (true, false) => body.child(self.changes_panel(&changes, true, cx)),
            _ => {
                let inside = panel.then(|| self.changes_panel(&changes, false, cx));
                let place = div().flex().flex_none().h_full().overflow_hidden().children(inside);
                let open = if panel { 1.0 } else { 0.0 };
                body.child(talking).child(motion::follow(place, "changes-place", open, None, |place, t| place.w(px(PANEL * t))))
            }
        };
        let page = div().id("talk").flex().flex_col().flex_1().min_h_0();
        page.child(parts::header(title, actions)).child(body).test_support().into_any_element()
    }

    fn row_view(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(talk) = self.open_talk() else { return div().into_any_element() };
        let Some(row) = self.chats.shown.rows.get(n).cloned() else { return div().into_any_element() };
        let items = &talk.thread.items;
        let (name, new) = (row.name(), self.chats.shown.came.contains_key(&row.name()));
        let line = match row {
            Row::You(n) => {
                let Some(Item::You { text, images, .. }) = items.get(n) else { return div().into_any_element() };
                let words = text.split('\n').map(|l| div().min_h(px(20.0)).child(l.to_string()));
                let bubble = div().max_w(px(COLUMN * 0.8)).rounded(px(14.0)).bg(theme::raised()).px_4().py_3();
                let pictures = images.iter().map(|path| {
                    img(path.clone()).max_h(px(220.0)).max_w(px(320.0)).rounded(px(10.0)).object_fit(ObjectFit::Contain)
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
                div().py_2().child(TextView::markdown(id, text.clone()).selectable(true))
            }
            Row::Note(n) => {
                let Some(Item::Note { text, bad }) = items.get(n) else { return div().into_any_element() };
                let sign = bad.then(|| div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
                let words = div().flex_1().min_w_0().children(text.split('\n').map(|l| div().child(l.to_string())));
                let words = if *bad { words } else { words.text_color(theme::muted()) };
                div().flex().items_start().gap_2().py_2().children(sign).child(words)
            }
            Row::Step(n) => {
                let Some(Item::Step(step)) = items.get(n) else { return div().into_any_element() };
                self.step_view(n, step, cx)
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
                let (Some(Item::Said { text }), Some(Item::End { at, .. })) = (items.get(said), items.get(end)) else {
                    return div().into_any_element();
                };
                let text = text.clone();
                let copy = Clipboard::new(("copy-answer", said)).value(text);
                let when = (*at > 0).then(|| match view::ago(*at).as_str() {
                    "now" => "Just now".to_string(),
                    time => format!("{time} ago"),
                });
                let foot = div().flex().items_center().gap_2().ml(px(-6.0)).pb_2().child(copy);
                foot.children(when.map(|w| parts::muted(w).text_size(px(12.0))))
            }
            Row::Fold { end, open } => {
                let Some(Item::End { ms, .. }) = items.get(end) else { return div().into_any_element() };
                let press = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.unfold(end, cx);
                    this.focus_back(window, cx);
                });
                let row = parts::row(("fold", end), false).gap_1().text_color(theme::muted()).on_click(press);
                let row = row.tooltip(parts::tip(if open { "Show only the answer" } else { "Show what it did on the way" }));
                let row = row.child(parts::lead(small_icon(IconName::Clock)));
                div()
                    .py_1()
                    .child(row.child(format!("Worked for {}", lasted(*ms))).child(parts::chevron("sign", open)).test_support())
            }
            Row::Changes { from, to } => {
                let changes = talk.changes(from..to);
                self.changed_files(&changes, cx)
            }
            Row::Works => {
                let (sign, words) = match (talk.asks.is_empty(), talk.began) {
                    (false, _) => (Mark::Waits, "Waiting for you".to_string()),
                    (_, Some(began)) => (Mark::Works, format!("Working for {}", lasted(crate::wire::now() - began))),
                    _ => (Mark::Works, "Working".into()),
                };
                div().py_2().child(parts::figures(parts::state(sign, words)))
            }
        };
        motion::come_if(column(line), name, new).into_any_element()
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
        let row = parts::row(("step", n), false)
            .min_h(px(28.0))
            .text_color(theme::muted())
            .child(parts::told("sign", parts::lead(sign), about))
            .child(div().flex_none().child(verb(step)))
            .child(parts::told(
                "what",
                div().min_w_0().truncate().font_family(theme::MONO).text_size(px(12.5)).child(first),
                step.what.chars().take(600).collect::<String>(),
            ))
            .when(!step.changes.is_empty(), |row| row.child(count(sum(&step.changes))))
            .when(has_more, |row| {
                row.child(parts::chevron("chevron", open)).on_click(cx.listener(move |this, _, window, cx| {
                    this.unfold(n, cx);
                    this.focus_back(window, cx);
                }))
            });
        let more = (open && has_more).then(|| {
            let body = div().ml(px(24.0)).my_1().rounded(px(8.0)).bg(theme::raised()).py_2().overflow_hidden();
            match step.changes.is_empty() {
                false => body.children(step.changes.iter().map(hunks)),
                true => {
                    let all = step.output.lines().count();
                    let words = step.output.lines().take(MOST_OUTPUT).collect::<Vec<_>>().join("\n");
                    let words = if step.what.contains('\n') { format!("{}\n\n{words}", step.what) } else { words };
                    let body = body.px_3().font_family(theme::MONO).text_size(px(12.0)).line_height(px(18.0)).child(words);
                    body.when(all > MOST_OUTPUT, |b| b.child(parts::muted(format!("{} more lines", all - MOST_OUTPUT))))
                }
            }
        });
        let new = self.chats.shown.came.get(&("more", n)).is_some_and(|since| motion::is_new(*since));
        div().child(row.test_support()).children(more.map(|more| motion::come_if(more, ("more", n), new)))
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
            .child(parts::text_button("open-changes", "Show changes").icon(IconName::Eye).on_click(cx.listener(
                |this, _, _, cx| {
                    this.chats.all_changes = false;
                    if !this.chats.changes {
                        this.toggle_changes(cx);
                    }
                },
            )));
        let files = changes.iter().take(MOST).map(|c| {
            let name = div().flex_1().min_w_0().truncate().text_color(theme::muted()).child(c.path.clone());
            let sign = parts::lead(small_icon(IconName::FileText));
            div().flex().items_center().gap_2().min_h(px(26.0)).child(sign).child(name).child(count(c.count()))
        });
        let card = div().rounded(px(12.0)).bg(theme::raised()).px_4().py_3().child(head).children(files);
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
        let side = |id: &'static str, label: &'static str, about: &'static str, to: bool| {
            let button = parts::text_button(id, label).tooltip(about).when(all != to, |b| b.text_color(theme::muted()));
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.chats.all_changes = to;
                this.look_at_changes(cx);
                cx.notify();
            }))
        };
        let close = parts::key_button("close-changes", IconName::X, "Hide the changes", &super::Changes)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx)));
        let head = div().flex().flex_none().items_center().gap_1().pl_2().pr_3().pb_2();
        let head = head.child(side("own-changes", "This session", "What this session changed", false));
        let head = head.child(side("all-changes", "Not committed", "Everything not committed here, whoever changed it", true));
        let head = head.child(div().flex_1().flex().justify_end().child(count(sum(changes)))).child(close);
        let files = changes.iter().map(|c| {
            let name = div().flex().items_center().gap_2().px_4().pt_3().pb_1();
            let path = div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(c.path.clone());
            let path = parts::told(SharedString::from(c.path.clone()), path, c.path.clone());
            let name = name.child(parts::lead(small_icon(IconName::FileText)));
            let body = if c.hunks.is_empty() { parts::muted("Not a text").px_4() } else { hunks(c) };
            div().child(name.child(path.flex_1()).child(count(c.count()))).child(body)
        });
        let some = matches!(known, Some(Ok(list)) if !list.is_empty());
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
                    .children(files),
            )
            .when(some, |panel| panel.child(div().flex().flex_none().justify_end().px_4().py_3().child(commit)))
            .test_support()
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
        let foot = |hint: &'static str| {
            let hint = parts::muted(hint).flex_1().min_w_0().truncate().text_size(px(12.0));
            div().flex().items_center().gap_2().pt_3().child(hint)
        };
        let card = div().flex().flex_col().rounded(px(14.0)).bg(theme::raised()).px_4().py_3().mb_2().child(head);
        let card = match &ask.wants {
            Wants::Leave { always } => {
                let detail = (!ask.detail.is_empty()).then(|| {
                    let words = div().id("ask-detail").mt_2().max_h(px(160.0)).overflow_y_scroll();
                    let words = words.font_family(theme::MONO).text_size(px(12.5)).text_color(theme::muted());
                    words.children(ask.detail.lines().map(|l| div().child(l.to_string())))
                });
                let no = parts::text_button("decline", "Decline").icon(IconName::X).tooltip("It goes on without this");
                let no = no.on_click(press(Reply::No(String::new()), cx));
                let session = always.then(|| {
                    let button = parts::text_button("allow-session", "Allow for this session").icon(IconName::CheckCheck);
                    button.tooltip("It does not ask about this again here").on_click(press(Reply::Always, cx))
                });
                let yes = parts::primary_button("allow", "Allow once").icon(IconName::Check).tooltip("It asks the next time");
                let yes = yes.on_click(press(Reply::Yes, cx));
                card.children(detail).child(foot("Or write what it should do instead").child(no).children(session).child(yes))
            }
            Wants::Plan(plan) => {
                let words = div().id("plan").mt_2().max_h(px(320.0)).overflow_y_scroll();
                let words = words.child(TextView::markdown("plan-text", plan.clone()).selectable(true));
                let no = parts::text_button("decline", "Keep planning")
                    .icon(IconName::ListTodo)
                    .on_click(press(Reply::No(String::new()), cx));
                let yes = parts::primary_button("allow", "Go on").icon(IconName::Play).on_click(press(Reply::Yes, cx));
                card.child(words).child(foot("Or write what should be different").child(no).child(yes))
            }
            Wants::Answers(questions) => {
                let one = questions.len() == 1 && !questions[0].several;
                let card = card.children(questions.iter().enumerate().map(|(n, q)| self.question(n, q, cx)));
                let picks = &self.chats.shown.picks;
                let ready = picks.len() == questions.len() && picks.iter().all(|p| !p.is_empty());
                let answer = parts::primary_button("answer", "Answer").disabled(!ready);
                let answer = answer.on_click(cx.listener(|this, _, _, cx| this.answer_picked(cx)));
                let foot = foot(if one { "Or write your own answer" } else { "" });
                card.child(if one { foot } else { foot.child(answer) })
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
        div().pt_2().child(div().pb_1().child(question.text.clone())).children(options)
    }

    /// The place to write, with what counts for the next message, and above it what waits.
    fn composer(&self, cx: &mut Context<Self>) -> Div {
        let new = self.place == Place::New;
        let talk = self.open_talk();
        let runs = talk.is_some_and(Talk::runs);
        let login = talk.map_or_else(|| Some(self.draft_login()), |t| providers::parse(&t.thread.login).ok());
        let options = talk.map_or(&self.chats.draft.options, |t| &t.thread.options);
        let words: &Words = talk.map_or(&self.chats.draft.words, |t| &t.thread.draft);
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

        let talks_here = login.as_ref().is_some_and(converses);
        let mode = self.mode_menu(options.mode, login.as_ref(), cx);
        let model = login.as_ref().filter(|l| talks_here && !l.provider.is_local()).map(|l| self.model_menu(l, cx));
        let ready = match new {
            true => self.chats.draft.folder.is_some() && !self.chats.draft.making && (!empty || !talks_here),
            false => !empty,
        };
        let round = |id: &'static str, icon: IconName, name: &'static str| {
            Button::new(id).primary().small().rounded(px(999.0)).icon(icon).accessibility_label(name).tooltip(name)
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
        let bar = div().flex().items_center().gap_1().pl_2().pr_3().pb_3();
        let add = parts::icon_button("attach", IconName::Paperclip, "Add pictures or files")
            .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)));
        // Only once it is worth knowing.
        let context = talk.and_then(|t| t.thread.context).map(|(used, size)| (used * 100 / size, used, size));
        let context = context.filter(|(part, ..)| *part >= 5).map(|(part, used, size)| {
            let about = format!("{} of {} tokens in mind", view::short(used), view::short(size));
            parts::figures(parts::muted(format!("{part}%"))).id("context").px_1().tooltip(parts::tip(about))
        });
        let bar = bar.when(talks_here, |bar| bar.child(add).child(mode)).child(div().flex_1());
        // One takes the place of the other while the agent works.
        let press = motion::fade(div().child(press), if runs && empty { "stop-comes" } else { "send-comes" });
        let bar = bar.children(context).children(model).child(press);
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
            let picture = img(path.clone()).size(px(56.0)).rounded(px(8.0)).object_fit(ObjectFit::Cover);
            motion::come(div().flex().items_start().child(picture).child(away), ("picture", n), 0)
        });
        let pictures: Vec<_> = pictures.collect();
        let field = div()
            .flex()
            .flex_col()
            .rounded(px(16.0))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::line())
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.attach(paths.paths().to_vec(), window, cx)))
            .when(!pictures.is_empty(), |field| field.child(div().flex().flex_wrap().gap_2().px_4().pt_3().children(pictures)))
            .when(talks_here, |field| field.children(area))
            .when(!talks_here, |field| {
                let name = login.as_ref().map_or("This agent", |l| l.provider.name);
                field.child(parts::muted(format!("{name} is opened in a terminal here.")).px_4().pt_4().pb_3())
            })
            .child(bar);
        div().flex().flex_col().children(self.ask_card(cx)).children(waiting).children(self.offers(cx)).child(field)
    }

    /// Commands and files that fit to what is being written.
    fn offers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let suggest = self.chats.suggest.as_ref()?;
        let rows = suggest.offers.iter().enumerate().map(|(n, offer)| {
            parts::row(("offer", n), n == suggest.at)
                .mx_0()
                .min_h(px(30.0))
                .child(parts::lead(small_icon(if offer.label.starts_with('/') {
                    IconName::Terminal
                } else {
                    IconName::FileText
                })))
                .child(div().flex_none().child(offer.label.clone()))
                .child(parts::muted(offer.about.clone()).flex_1().min_w_0().truncate())
                .on_click(cx.listener(move |this, _, window, cx| this.take_offer(Some(n), window, cx)))
                .test_support()
        });
        let card = div().flex().flex_col().p_1().mb_2().rounded(px(12.0)).bg(theme::floating()).border_1();
        let card = card.border_color(theme::line()).shadow(theme::shadow()).children(rows);
        Some(motion::come(card, "offers", 0).into_any_element())
    }

    fn mode_menu(&self, now: Mode, login: Option<&Login>, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let claude = login.is_some_and(|l| !l.provider.hooked());
        parts::text_button("mode", now.name())
            .icon(signs::of_mode(now))
            .tooltip(super::pages::sentence(now.about()))
            .dropdown_menu(move |menu, _, _| {
                // The others can neither plan nor judge by themselves.
                let modes = Mode::ALL.into_iter().filter(|m| claude || !matches!(m, Mode::Auto | Mode::Plan));
                modes.fold(menu.check_side(Side::Right), |menu, mode| {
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

    fn model_menu(&self, login: &Login, cx: &mut Context<Self>) -> AnyElement {
        let options = self.open_talk().map_or(&self.chats.draft.options, |t| &t.thread.options).clone();
        let models = self.chats.models.get(&login.key()).cloned().unwrap_or_default();
        let model = models.iter().find(|m| m.id == options.model);
        let name = model.map_or_else(
            || if options.model.is_empty() { "Usual model".to_string() } else { options.model.clone() },
            |m| m.name.trim_end_matches(" (usual)").to_string(),
        );
        let efforts = model.map(|m| m.efforts.clone()).unwrap_or_default();
        let label = if options.effort.is_empty() { name } else { format!("{name}  {}", effort_name(&options.effort)) };
        let this = cx.weak_entity();
        parts::text_button("model", label)
            .icon(IconName::Cpu)
            .dropdown_caret(true)
            .tooltip("Model and effort")
            .dropdown_menu(move |mut menu, _, _| {
                if models.is_empty() {
                    menu = menu.item(PopupMenuItem::new("Asking which models there are…").disabled(true));
                }
                for model in &models {
                    let (this, id, efforts) = (this.clone(), model.id.clone(), model.efforts.clone());
                    let item = PopupMenuItem::new(model.name.clone()).checked(model.id == options.model);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let change = |o: &mut super::talk::Options| {
                            o.model = id.clone();
                            if !efforts.contains(&o.effort) {
                                o.effort.clear();
                            }
                        };
                        let _ = this.update(cx, |this, cx| this.choose_options(change, cx));
                    }));
                }
                if !efforts.is_empty() {
                    menu = menu.separator();
                }
                let all = std::iter::once(String::new()).chain(efforts.iter().cloned()).filter(|_| !efforts.is_empty());
                for effort in all {
                    let this = this.clone();
                    let item = PopupMenuItem::new(effort_name(&effort)).checked(effort == options.effort);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.choose_options(|o| o.effort = effort.clone(), cx));
                    }));
                }
                menu.scrollable(true).max_h(px(420.0))
            })
            .into_any_element()
    }

    /// The page for the next conversation: only the place to write, and below it where and with whom.
    pub(super) fn new_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let draft = &self.chats.draft;
        let place = draft.folder.as_deref();
        let private = place.is_some_and(|f| self.room_of(f).is_none());
        let branch = place.and_then(|f| self.chats.branches.get(f)).cloned();
        let where_to = div().flex().flex_wrap().items_center().gap_1().pt_2().pl_2();
        let where_to = where_to.child(self.project_menu(cx)).child(self.agent_menu(cx));
        let where_to = where_to.when_some(branch, |row, branch| row.child(self.checkout_menu(branch, cx)));
        let head = match place {
            Some(folder) => format!("What should happen in {}?", self.project_of(folder)),
            None => "Choose a project first".into(),
        };
        let note = match (self.chats.draft.making, private) {
            (true, _) => Some("Making its worktree…"),
            (_, true) => Some("This folder is in no room, so only your own computers can reach the session."),
            _ => None,
        };
        let title = div().text_size(px(22.0)).line_height(px(30.0)).font_medium().text_center().pb_6().child(head);
        let middle = column(
            div()
                .child(motion::come(title, "asks", 1))
                .child(motion::come(self.composer(cx), "writes", 2))
                .child(motion::come(where_to, "where", 3))
                .children(note.map(|n| parts::muted(n).pl_4().pt_3())),
        );
        div()
            .id("new-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(parts::header("New session", Vec::new()))
            .child(div().flex().flex_col().flex_1().justify_center().pb(px(parts::HEADER * 2.0)).child(middle))
            .test_support()
            .into_any_element()
    }

    fn project_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let (this, rooms, now) = (cx.weak_entity(), self.rooms(), self.chats.draft.folder.clone());
        let label = now.as_deref().map_or("Choose a project".into(), |f| self.project_of(f));
        let about = now.as_deref().map_or("Where it works".into(), short);
        let button = parts::text_button("project", label).icon(IconName::Folder).dropdown_caret(true).tooltip(about);
        button
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.check_side(Side::Right);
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
                menu.item(PopupMenuItem::new("Another folder…").icon(IconName::FolderPlus).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_project(window, cx));
                }))
            })
            .into_any_element()
    }

    fn agent_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let (own, with) = (self.login_of(self.chats.draft.folder.as_deref()), self.chats.draft.login.clone());
        let logins = self.chats.logins.clone();
        let label = with.as_ref().unwrap_or(&own).label();
        let button = parts::text_button("agent", label).dropdown_caret(true).tooltip("Which agent and account");
        button
            .dropdown_menu(move |menu, _, _| {
                let choose = |login: Option<Login>| {
                    let this = this.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| {
                            // Another agent has other models.
                            if this.draft_login().key() != login.as_ref().map(Login::key).unwrap_or_default() {
                                (this.chats.draft.options.model, this.chats.draft.options.effort) = Default::default();
                            }
                            this.chats.draft.login = login.clone();
                            this.ask_models(cx);
                            cx.notify();
                        });
                    }
                };
                let usual = PopupMenuItem::new(format!("{} (as the project says)", own.label()));
                let mut menu = menu.item(usual.checked(with.is_none()).on_click(choose(None))).separator();
                if logins.is_none() {
                    menu = menu.item(PopupMenuItem::new("Looking for agents…").disabled(true));
                }
                for login in logins.iter().flatten() {
                    let item = PopupMenuItem::new(login.label()).checked(with.as_ref() == Some(login));
                    menu = menu.item(item.on_click(choose(Some(login.clone()))));
                }
                menu.scrollable(true).max_h(px(360.0))
            })
            .into_any_element()
    }

    fn checkout_menu(&self, branch: String, cx: &mut Context<Self>) -> AnyElement {
        let (this, own) = (cx.weak_entity(), self.chats.draft.worktree);
        let label = if own { "New worktree".to_string() } else { branch.clone() };
        let button = parts::text_button("checkout", label).icon(IconName::GitBranch).dropdown_caret(true);
        button
            .tooltip(if own { "It works in a copy of its own" } else { "It works in the project itself" })
            .dropdown_menu(move |menu, _, _| {
                let itself = (false, IconName::Folder, format!("The project itself, on {branch}"));
                [itself, (true, IconName::GitBranch, format!("New worktree, from {branch}"))].into_iter().fold(
                    menu.check_side(Side::Right),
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

/// Everything in the middle column.
fn column(inside: Div) -> Div {
    let inside = inside.w_full().max_w(px(COLUMN));
    div().w_full().flex().justify_center().px(px(parts::EDGE)).child(inside)
}

fn talk_menu(menu: PopupMenu, id: &str, settled: bool, has_session: bool, this: &WeakEntity<Shell>) -> PopupMenu {
    type Does = fn(&mut Shell, &str, &mut Window, &mut Context<Shell>);
    let item = |label: &'static str, icon: IconName, does: Does| {
        let (this, id) = (this.clone(), id.to_string());
        PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| does(this, &id, window, cx));
        })
    };
    let (settle, sign) = if settled { ("Bring back", IconName::Inbox) } else { ("Settle", IconName::Archive) };
    let terminal = item("Go on in a terminal", IconName::SquareTerminal, Shell::talk_in_terminal).disabled(!has_session);
    menu.item(item("Commit…", IconName::GitCommitHorizontal, |this, id, window, cx| {
        this.go_to_talk(id, window, cx);
        this.ask_to_commit(window, cx);
    }))
    .separator()
    .item(item("Rename…", IconName::Pencil, Shell::ask_name))
    .item(item(settle, sign, |this, id, _, cx| this.settle_talk(id, cx)))
    .item(terminal)
    .separator()
    .item(item("Delete…", IconName::Trash, Shell::ask_to_delete))
}

/// The lines that came and went. What came stands on a ground, and what went steps back.
fn hunks(change: &Change) -> Div {
    let mut left = MOST_LINES;
    let parts = change.hunks.iter().enumerate().map(|(n, hunk)| {
        let (mut old, mut new) = (hunk.old, hunk.new);
        let shown = left.min(hunk.lines.len());
        left -= shown;
        let lines = hunk.lines.iter().take(shown).map(|line| {
            let sign = line.chars().next().unwrap_or(' ');
            let number = if sign == '-' { old } else { new };
            old += u64::from(sign != '+');
            new += u64::from(sign != '-');
            let words = div().flex_1().min_w_0().child(line.get(1..).unwrap_or_default().replace('\t', "    "));
            let row = div().flex().items_start().px_4().min_h(px(18.0));
            let row = row
                .child(parts::muted(number.to_string()).flex_none().w(px(36.0)))
                .child(div().flex_none().w(px(14.0)).child(if sign == '-' { "−".into() } else { sign.to_string() }))
                .child(words);
            match sign {
                '+' => row.bg(theme::selected()),
                '-' => row.text_color(theme::muted()).bg(theme::hover()),
                _ => row,
            }
        });
        let lines: Vec<Div> = lines.collect();
        div().when(n > 0, |d| d.pt_2()).children(lines)
    });
    let parts: Vec<Div> = parts.collect();
    let all: usize = change.hunks.iter().map(|h| h.lines.len()).sum();
    div()
        .font_family(theme::MONO)
        .text_size(px(12.0))
        .line_height(px(18.0))
        .children(parts)
        .when(all > MOST_LINES, |d| d.child(parts::muted(format!("{} more lines", all - MOST_LINES)).px_4()))
}

#[cfg(test)]
mod tests {
    use super::lasted;

    #[test]
    fn times_are_said_shortly() {
        assert_eq!([400, 8_000, 134_000, 3_900_000].map(lasted), ["1 s", "8 s", "2 min 14 s", "1 h 5 min"]);
    }
}
