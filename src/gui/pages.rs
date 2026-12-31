//! The pages in the sidebar. Each is a list of rows, one below the other, in the order of the overview in the terminal.

use super::layers::small_icon;
use super::parts::{self, Mark};
use super::start::short;
use super::{Shell, motion, signs, theme};
use crate::locks::issue_name;
use crate::node::{Overview, Seen};
use crate::providers;
use crate::runs::{self, Standing};
use crate::tui::view::{self, Setting};
use crate::tui::{IssueLine, Row, Set, Tab, limits_menu};
use crate::wire::{Level, now};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use ratatui::crossterm::event::KeyCode;

type Press = Box<dyn Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App)>;

/// A line of a page, and what is chosen with it.
type Line = (Option<Row>, AnyElement);

pub(super) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn gap() -> Line {
    (None, div().flex_none().h(px(28.0)).into_any_element())
}

fn plain(element: impl IntoElement) -> Line {
    (None, element.into_any_element())
}

fn note(text: impl Into<SharedString>) -> Line {
    plain(parts::muted(text).flex_none().py(px(7.0)))
}

/// A page with nothing on it yet: what belongs there, and how it gets there.
fn blank(icon: IconName, text: impl Into<SharedString>) -> Vec<Line> {
    vec![plain(parts::empty(icon, text, None).pt(px(140.0)))]
}

/// The name of a group, with its icon before it. The rows below begin at the same places.
fn group(icon: IconName, name: impl Into<SharedString>) -> Div {
    let head = div().flex().flex_none().items_center().gap_2().min_h(px(34.0)).font_medium();
    head.child(parts::lead(parts::icon(icon))).child(name.into())
}

/// Text of a column that is this wide, and is cut off where it does not fit.
fn column(wide: f32, text: impl Into<SharedString>) -> Div {
    div().flex_none().w(px(wide)).truncate().child(text.into())
}

fn quiet_column(wide: f32, text: impl Into<SharedString>) -> Div {
    column(wide, text).text_color(theme::muted())
}

fn rest(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

/// Paths are cut in the middle, so that the name of the file and its ending stay.
fn path(wide: f32, text: impl Into<SharedString>) -> Div {
    div().flex_none().w(px(wide)).overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(text.into())
}

fn time(text: impl Into<SharedString>) -> Div {
    parts::figures(parts::muted(text).flex_none())
}

impl Shell {
    pub(super) fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.brain.tab;
        let wide = f32::from(window.viewport_size().width) - parts::side() >= 760.0;
        let lines = match &self.brain.data {
            None if self.brain.problem.is_none() => vec![note("Connecting to the background program…")],
            None => Vec::new(),
            Some(d) => match tab {
                Tab::Overview => self.overview(d, wide, cx),
                Tab::Issues => self.issues(d, wide, cx),
                Tab::Tests => self.tests(d, wide, cx),
                Tab::Messages => self.messages(d, wide, cx),
                Tab::Usage => self.usage(d, wide, cx),
                Tab::Settings => self.settings(d, cx),
            },
        };
        let actions = self.actions(cx);
        let scroll = &self.scroll[tab as usize];
        if self.keys
            && let Some(at) = self.brain.selected().and_then(|row| lines.iter().position(|(r, _)| r.as_ref() == Some(row)))
        {
            scroll.scroll_to_item(at);
        }
        let list = div()
            .id(("page", tab as usize))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            // A row's ground goes over the edge of the text, and is not cut off there.
            .px(px(parts::EDGE))
            .pt_1()
            .pb_8()
            .children(
                lines
                    .into_iter()
                    .enumerate()
                    .map(|(n, (_, line))| motion::come(div().flex().flex_none().flex_col().child(line), ("line", n), n)),
            );
        let page = div().flex().flex_col().flex_1().min_h_0().child(parts::header(tab.name(), actions));
        page.child(list).into_any_element()
    }

    /// Does what this key does in the overview in the terminal.
    fn presses(code: KeyCode, cx: &mut Context<Self>) -> Press {
        Box::new(cx.listener(move |this, _, window, cx| {
            this.press(code, window, cx);
            this.focus_front(window, cx);
        }))
    }

    fn actions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if self.brain.data.is_none() {
            return out;
        }
        let tab = self.brain.tab;
        let all = self.brain.every_room().len();
        if tab != Tab::Settings && all > 1 {
            let only = self.brain.only();
            let label = match &only[..] {
                [] => "All rooms".to_string(),
                [room] => format!("#{room}"),
                some => format!("{} of {all} rooms", some.len()),
            };
            let button = parts::text_button("rooms", label).icon(IconName::ListFilter).tooltip("Choose which rooms are shown");
            out.push(button.on_click(Self::presses(KeyCode::Char('f'), cx)).into_any_element());
        }
        if matches!(tab, Tab::Overview | Tab::Messages) {
            let write = cx.listener(|this, _, window: &mut Window, cx| {
                this.act(
                    |brain| {
                        let menu = brain.write_menu();
                        brain.layers.extend(menu);
                        Vec::new()
                    },
                    window,
                    cx,
                );
                this.focus_front(window, cx);
                cx.notify();
            });
            out.push(
                parts::text_button("write", "Write")
                    .icon(IconName::PenLine)
                    .tooltip("Write to an agent, a room or a person")
                    .on_click(write)
                    .into_any_element(),
            );
        }
        match tab {
            Tab::Overview => {
                let button = parts::text_button("add-computer", "Add computer")
                    .icon(IconName::Plus)
                    .tooltip("Pair another computer with this one");
                out.push(button.on_click(Self::presses(KeyCode::Char('a'), cx)).into_any_element());
            }
            Tab::Tests => {
                let button =
                    parts::text_button("new-run", "New test run").icon(IconName::Plus).tooltip("Start one from a list of checks");
                out.push(button.on_click(Self::presses(KeyCode::Char('n'), cx)).into_any_element());
            }
            _ => {}
        }
        out
    }

    /// A row that opens something when it is clicked.
    fn row(&self, id: impl Into<SharedString>, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let chosen = self.keys && self.brain.selected() == Some(row);
        let to = row.clone();
        parts::row(id.into(), chosen).on_click(cx.listener(move |this, _, window, cx| this.open_row(to.clone(), window, cx)))
    }

    fn line(row: Row, element: Stateful<Div>) -> Line {
        (Some(row), element.test_support().into_any_element())
    }

    fn agent(&self, d: &Overview, a: &Seen, wide: bool, cx: &mut Context<Self>) -> Line {
        let s = &a.agent.status;
        let (doing, waits) = view::busy_with(d, a);
        let words = match (doing, waits) {
            (Some(doing), Some(waits)) if s.state == "works" => format!("{doing}, {waits}"),
            (Some(doing), None) => doing,
            (_, Some(waits)) => waits,
            _ => view::state_word(&s.state).to_string(),
        };
        let (level, may) = match a.agent.level {
            Level::Member => ("", ""),
            Level::Lead => ("lead", "Decides how shared work is split, and can take over file locks"),
            Level::Helper => ("helper", "Follows leads and members"),
        };
        let since = (!s.state.is_empty()).then(|| view::ago(now() - s.age_seconds as i64 * 1000));
        let since = match (a.agent.quiet, since) {
            (true, Some(since)) => format!("quiet, {since}"),
            (true, None) => "quiet".into(),
            (false, since) => since.unwrap_or_default(),
        };
        let room = a.agent.room.as_ref().map(|r| format!("#{r}")).unwrap_or_default();
        let folder = d.rooms.iter().find(|(name, _)| Some(name) == a.agent.room.as_ref()).map(|(_, path)| short(path));
        let quiet =
            if a.agent.quiet { "Its messages wait for now. How long it is like this" } else { "How long it is like this" };
        let program = providers::find(&a.agent.program).map_or("", |p| p.name);
        let row = Row::Agent(a.address.clone());
        let line = self
            .row(format!("agent-{}", a.address), &row, cx)
            .child(
                parts::agent_icon(providers::icon(&a.agent.program))
                    .id(format!("program-{}", a.address))
                    .when(!program.is_empty(), |icon| icon.tooltip(parts::tip(format!("Runs in {program}")))),
            )
            .child(parts::told("name", column(if wide { 160.0 } else { 130.0 }, a.agent.name.clone()), a.address.clone()))
            .when(wide, |line| {
                let room = parts::told("room", quiet_column(112.0, room), folder.unwrap_or_default());
                line.child(room).child(parts::told("level", quiet_column(56.0, level), may))
            })
            .child(parts::mark(Mark::of_state(&s.state)))
            .child(parts::told("doing", rest(sentence(&words)).text_color(theme::muted()), sentence(&words)))
            .child(parts::told("since", time(since), quiet));
        Self::line(row, line)
    }

    fn overview(&self, d: &Overview, wide: bool, cx: &mut Context<Self>) -> Vec<Line> {
        let mut lines = Vec::new();
        let agents = |lines: &mut Vec<Line>, at: &str, cx: &mut Context<Self>| {
            let end = format!("@{at}");
            let found = d.agents.iter().filter(|a| a.address.ends_with(&end));
            let before = lines.len();
            lines.extend(found.map(|a| self.agent(d, a, wide, cx)));
            lines.len() > before
        };
        let hush = view::minutes_left(d.settings.quiet_until);
        let here = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(34.0))
            .child(parts::lead(parts::icon(IconName::Laptop)))
            .child(div().font_medium().child(d.device.clone()))
            .child(parts::muted("this computer").flex_1())
            .when(hush > 0, |line| line.child(time(format!("quiet, {hush} min"))));
        lines.push(plain(here));
        if !agents(&mut lines, &d.device, cx) {
            let start = parts::text_button("first-session", "Start one")
                .icon(IconName::SquarePen)
                .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx)));
            let line = div().flex().flex_none().items_center().gap_2().min_h(px(34.0));
            lines.push(plain(line.child(parts::muted("No sessions are open")).child(start)));
        }
        for p in &d.peers {
            lines.push(gap());
            let whose = if p.mine { "yours".to_string() } else { p.person.clone() };
            let (sign, word) = match (p.paused, p.online, &p.problem) {
                (true, ..) => (Mark::Waits, "paused".to_string()),
                (_, true, _) => (Mark::Full, "online".into()),
                (_, _, Some(problem)) => (Mark::Bad, problem.clone()),
                _ => (Mark::Empty, "offline".into()),
            };
            let row = Row::Computer(p.name.clone());
            let speed = p.path.as_deref().filter(|_| p.online).map(view::speed).unwrap_or_default();
            let line = self
                .row(format!("computer-{}", p.name), &row, cx)
                .child(parts::lead(parts::icon(if p.mine { IconName::Laptop } else { IconName::UserRound })))
                .child(div().flex_none().font_medium().child(p.name.clone()))
                .child(parts::muted(whose).flex_none())
                .child(parts::state(sign, word).flex_1())
                .child(parts::told("speed", time(speed), "How long a message takes there and back"));
            lines.push(Self::line(row, line));
            agents(&mut lines, &p.name, cx);
        }
        if d.peers.is_empty() {
            lines.push(gap());
            lines.push(note("No other computers yet. Add one to work together with its agents."));
        }
        if d.locks.is_empty() {
            return lines;
        }
        lines.push(gap());
        lines.push(plain(group(IconName::Lock, "Locked files")));
        lines.extend(d.locks.iter().map(|l| {
            let left = ((l.until - now()).max(0) as u64).div_ceil(60_000);
            let row = Row::Lock(l.id.clone());
            let why = l.why.as_ref().map(|why| format!("{}\n{why}", l.path)).unwrap_or_else(|| l.path.clone());
            let frees = match l.ignored {
                true => "Agents here may edit it all the same",
                false => "Then others can edit it, unless it is edited again before",
            };
            let line = self
                .row(format!("lock-{}", l.id), &row, cx)
                .child(parts::lead(small_icon(IconName::FileText)))
                .child(parts::told("path", path(if wide { 340.0 } else { 240.0 }, l.path.clone()), why))
                .child(rest(l.holder.clone()).text_color(theme::muted()))
                .child(parts::told(
                    "frees",
                    time(if l.ignored { "ignored here".to_string() } else { format!("free in {left} min") }),
                    frees,
                ));
            Self::line(row, line)
        }));
        lines
    }

    /// Begins a session about an issue, with what to say already written down.
    fn start_on(&self, line: &IssueLine, cx: &mut Context<Self>) -> Div {
        let folder = self.rooms().into_iter().find(|(name, _)| *name == line.room).map(|(_, path)| path);
        let name = issue_name(&line.key);
        // The title is a stranger’s text, so it stands there for the person to read before they send it.
        let text = format!(
            "Take issue {name}: {}\n\nCall the kinwire `claim` tool for it first, so that nobody else starts on it.",
            line.title
        );
        let button = parts::text_button(format!("start-{}-{}", line.room, line.key), "Start a session");
        let button = button.icon(IconName::SquarePen).tooltip("Write its first message about this issue");
        let button = button.on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.write_about(folder.clone(), &text, window, cx);
        }));
        div().flex_none().invisible().group_hover(format!("issue-{}", line.key), |b| b.visible()).child(button)
    }

    fn issues(&self, d: &Overview, wide: bool, cx: &mut Context<Self>) -> Vec<Line> {
        if d.rooms.is_empty() {
            return blank(IconName::CircleDot, "Issues belong to a project. Link its folder first, under Settings.");
        }
        let rooms = self.brain.rooms_shown();
        if rooms.is_empty() {
            return blank(IconName::Folder, "This room has no folder here, so its issues are not known.");
        }
        let all = self.brain.issue_lines();
        let mut lines = Vec::new();
        for room in &rooms {
            if !lines.is_empty() {
                lines.push(gap());
            }
            lines.push(plain(group(IconName::Folder, format!("#{room}"))));
            let count = lines.len();
            lines.extend(all.iter().filter(|l| l.room == *room).map(|l| {
                let (sign, words) = match &l.claim {
                    Some(c) if c.ignored => (Mark::Empty, format!("{}, ignored here", c.holder)),
                    Some(c) => (Mark::Full, c.holder.clone()),
                    None if l.remarks.is_empty() => (Mark::Empty, "Free".into()),
                    None => (Mark::Empty, sentence(&l.remarks.join("; "))),
                };
                let row = Row::Issue(l.room.clone(), l.key.clone(), l.nth);
                let line = self
                    .row(format!("issue-{}-{}-{}", l.room, l.key, l.nth), &row, cx)
                    .group(format!("issue-{}", l.key))
                    .child(parts::lead(small_icon(IconName::CircleDot)))
                    .child(parts::figures(quiet_column(44.0, issue_name(&l.key))))
                    .child(parts::told("title", rest(l.title.clone()), l.title.clone()))
                    .children(l.claim.is_none().then(|| self.start_on(l, cx)))
                    .child(parts::told("state", parts::state(sign, words.clone()).w(px(if wide { 240.0 } else { 170.0 })), words))
                    .child(time(l.claim.as_ref().map(|c| view::ago(c.since)).unwrap_or_default()).w(px(52.0)).text_right());
                Self::line(row, line)
            }));
            match self.brain.issues.get(room) {
                None => lines.push(note("Asking GitHub…")),
                Some(Err(error)) => lines.push(note(format!("Not listed: {error}"))),
                Some(Ok(_)) if lines.len() == count => lines.push(note("No open issues")),
                _ => {}
            }
        }
        lines
    }

    fn tests(&self, d: &Overview, wide: bool, cx: &mut Context<Self>) -> Vec<Line> {
        if d.runs.is_empty() {
            return blank(
                IconName::ListChecks,
                "No test runs yet. Ask a session to plan one, or start one from a list of checks.",
            );
        }
        let mut lines = Vec::new();
        for v in &d.runs {
            if !lines.is_empty() {
                lines.push(gap());
            }
            let run = &v.run;
            let (done, all) = run.count();
            let right = if v.connected { format!("{done} of {all} done") } else { format!("{} is offline", run.name(0)) };
            let commit = run.commit.as_ref().map(|c| format!(", commit {}", runs::short(c))).unwrap_or_default();
            let row = Row::Run(v.name.clone());
            let line = self
                .row(format!("run-{}", v.name), &row, cx)
                .child(parts::lead(parts::icon(IconName::ListChecks)))
                .child(div().min_w_0().truncate().font_medium().child(run.title.clone()))
                .child(rest(format!("#{}{commit}", run.room)).text_color(theme::muted()))
                .child(time(right));
            lines.push(Self::line(row, line));
            for (n, check) in run.checks.iter().enumerate() {
                let sign = match run.standing(check) {
                    Standing::Passed => Mark::Good,
                    Standing::Failed => Mark::Bad,
                    Standing::Running => Mark::Works,
                    Standing::Partly => Mark::Full,
                    Standing::Open | Standing::Waits | Standing::Skipped => Mark::Empty,
                };
                let number = n as u32 + 1;
                let row = Row::Check(v.name.clone(), number);
                let line = self
                    .row(format!("check-{}-{number}", v.name), &row, cx)
                    .child(parts::figures(quiet_column(16.0, number.to_string()).text_center()))
                    .child(parts::told("check", rest(check.text.clone()), check.text.clone()))
                    .when(wide, |line| line.child(quiet_column(120.0, run.place(check))))
                    .child(parts::told(
                        "standing",
                        parts::state(sign, run.words(check)).w(px(if wide { 260.0 } else { 200.0 })),
                        sentence(&run.words(check)),
                    ));
                lines.push(Self::line(row, line));
            }
        }
        lines
    }

    fn messages(&self, d: &Overview, wide: bool, cx: &mut Context<Self>) -> Vec<Line> {
        if d.letters.is_empty() {
            return blank(IconName::MessageCircle, "No messages yet. Ask a session “Who is on kinwire?”");
        }
        let row_of = |l: &crate::node::Letter, cx: &mut Context<Self>| {
            let row = Row::Letter(l.seq);
            let new = l.to_human && l.read_at == 0;
            let sign = view::letter_state(l);
            let (way, about) = match (l.to_human, l.incoming) {
                (true, _) => (IconName::Mail, "For you"),
                (_, true) => (IconName::ArrowDownLeft, "Came in"),
                _ => (IconName::ArrowUpRight, "Went out"),
            };
            let line = self
                .row(format!("letter-{}", l.seq), &row, cx)
                .child(parts::told("way", parts::lead(small_icon(way)), about))
                .child(parts::told(
                    "who",
                    column(if wide { 230.0 } else { 180.0 }, view::who(d, l)).when(new, |who| who.font_medium()),
                    view::who(d, l),
                ))
                .children(sign.map(|(sign, words)| parts::state(sign.into(), words).flex_none()))
                .child(rest(l.text.replace('\n', " ")).when(!new, |text| text.text_color(theme::muted())))
                .child(time(view::ago(l.sent_at)));
            Self::line(row, line)
        };
        d.letters.iter().rev().map(|l| row_of(l, cx)).collect()
    }

    fn usage(&self, d: &Overview, wide: bool, cx: &mut Context<Self>) -> Vec<Line> {
        if self.brain.usage.is_none() {
            return vec![note("Counting…")];
        }
        let mut lines = Vec::new();
        // They end at the same place, so that they can be compared.
        let numbers = |list: [(String, &'static str); 4]| {
            let one = |(n, (text, about)): (usize, (String, &'static str))| {
                let part = div().flex_none().w(px(if n == 0 { 116.0 } else { 72.0 })).text_right().child(text);
                parts::told(("number", n), part, about)
            };
            parts::figures(div().flex().flex_none().children(list.into_iter().enumerate().map(one)))
        };
        const ABOUT: [&str; 4] = [
            "Tokens the agent has in mind now, and how much of its room that is",
            "Tokens it read for the first time",
            "Tokens it read again, which count much less",
            "Tokens it wrote",
        ];
        for (computer, plans, sessions) in self.brain.spent() {
            if !lines.is_empty() {
                lines.push(gap());
            }
            let here = computer == d.device;
            let head = group(IconName::Laptop, computer.to_string());
            lines.push(plain(
                head.when(here, |h| h.child(parts::muted("this computer").font_weight(gpui_kit::FontWeight::NORMAL))),
            ));
            for plan in plans {
                if !plan.login.is_empty() || plans.len() > 1 {
                    lines.push(note(providers::label(&plan.login)));
                }
                let windows =
                    [("5 hours", IconName::Clock, &plan.five_hour), ("7 days", IconName::CalendarDays, &plan.seven_day)];
                for (name, icon, window) in windows {
                    let Some(window) = window else { continue };
                    let (used, end) = view::limit_words(window, plan.seen_at);
                    let part = (used / 100.0).clamp(0.0, 1.0) as f32;
                    let bar = div().flex_none().w(px(180.0)).h(px(4.0)).rounded_full().bg(theme::line());
                    // Fills up when the page is opened, and goes on from there.
                    let full = div().h_full().rounded_full().bg(theme::text());
                    let id = SharedString::from(format!("used-{computer}-{}-{name}", plan.login));
                    let bar = bar.child(motion::follow(full, id, part, Some(0.0), |full, part| full.w(px(180.0 * part))));
                    let line = div().flex().flex_none().items_center().gap_2().min_h(px(30.0));
                    let line = line.child(parts::lead(small_icon(icon))).child(quiet_column(64.0, name)).child(bar);
                    let line = line.child(parts::figures(column(40.0, format!("{used:.0}%"))));
                    lines.push(plain(line.child(rest(end).text_color(theme::muted()))));
                }
            }
            if plans.is_empty() && here {
                let line = div().flex().flex_none().items_center().gap_2().min_h(px(34.0));
                lines.push(match self.brain.limits {
                    Ok(true) => note("The limits of the plan come with the next answer, if it is a Pro, Max or Ultra plan."),
                    _ => plain(line.child(parts::muted("How much of your plan is used is not shown")).child(
                        parts::text_button("show-limits", "Show it…").icon(IconName::Gauge).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.act(
                                    |brain| {
                                        brain.layers.push(limits_menu());
                                        Vec::new()
                                    },
                                    window,
                                    cx,
                                );
                                this.focus_front(window, cx);
                                cx.notify();
                            },
                        )),
                    )),
                });
            }
            if sessions.is_empty() {
                lines.push(note("No tokens used in open sessions"));
                continue;
            }
            let names = std::array::from_fn(|n| (["Context", "New", "Cached", "Written"][n].to_string(), ABOUT[n]));
            let head = div().flex().flex_none().items_center().gap_2().min_h(px(34.0)).pt_2().text_color(theme::muted());
            lines.push(plain(head.text_size(px(12.0)).child(rest("Session")).child(numbers(names))));
            for (address, s) in sessions {
                let icon = d.agents.iter().find(|a| a.address == address).map_or("", |a| providers::icon(&a.agent.program));
                let room = s.room.as_ref().map(|r| format!("#{r}")).unwrap_or_default();
                let row = Row::Agent(address.clone());
                let counts = [view::context_of(s), view::short(s.input), view::short(s.cached), view::short(s.output)];
                let counts = counts.map(|count| (count, ""));
                let line = self
                    .row(format!("spent-{address}"), &row, cx)
                    .child(parts::agent_icon(icon))
                    .child(rest(s.agent.clone()))
                    .when(wide, |line| line.child(quiet_column(120.0, room)))
                    .child(numbers(counts));
                lines.push(Self::line(row, line));
            }
        }
        lines
    }

    /// What a setting is, what it means, and at the right how it stands.
    fn setting_line(
        row: Stateful<Div>,
        icon: IconName,
        label: String,
        about: &'static str,
        value: impl IntoElement,
    ) -> Stateful<Div> {
        let words = div().flex().flex_col().flex_1().min_w_0().child(label);
        let words = words.when(!about.is_empty(), |w| w.child(parts::muted(about).text_size(px(12.0)).line_height(px(17.0))));
        // The icon stands beside the label, also where more lines are below that.
        let sign = parts::lead(parts::icon(icon)).h(px(20.0)).when(!about.is_empty(), |sign| sign.self_start());
        row.py_2().child(sign).child(words).child(div().flex_none().pl_4().child(value))
    }

    fn settings(&self, d: &Overview, cx: &mut Context<Self>) -> Vec<Line> {
        let mut lines = vec![plain(parts::heading("This window"))];
        let this = cx.weak_entity();
        let look = self.look;
        let light = Button::new("set-light").ghost().small().label(look.shade.name()).dropdown_caret(true).dropdown_menu(
            move |menu, _, _| {
                theme::Shade::ALL.into_iter().fold(menu, |menu, light| {
                    let this = this.clone();
                    let set = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                        let _ = this.update(cx, |this, cx| this.set_look(theme::Look { shade: light, ..this.look }, cx));
                    };
                    menu.item(PopupMenuItem::new(light.name()).checked(light == look.shade).on_click(set))
                })
            },
        );
        lines.push(plain(Self::setting_line(parts::row("look-light", false), IconName::SunMoon, "Look".into(), "", light)));
        let colored = Switch::new("set-colored").small().checked(look.colored).accessibility_label("Colours in sessions");
        let colored =
            colored.on_click(cx.listener(|this, on: &bool, _, cx| this.set_look(theme::Look { colored: *on, ..this.look }, cx)));
        let about = "Shows what agents draw in their own colours. Off, it is grey like everything else.";
        lines.push(plain(Self::setting_line(
            parts::row("look-colored", false),
            IconName::Palette,
            "Colours in sessions".into(),
            about,
            colored,
        )));

        if theme::HAS_GLASS {
            let glass = Switch::new("set-glass").small().checked(look.glass).accessibility_label("Glass");
            let glass =
                glass.on_click(cx.listener(|this, on: &bool, _, cx| this.set_look(theme::Look { glass: *on, ..this.look }, cx)));
            let about = "What is behind the window shows through, blurred. The Mac’s “Reduce transparency” turns it off too.";
            lines.push(plain(Self::setting_line(
                parts::row("look-glass", false),
                IconName::Sparkles,
                "Glass".into(),
                about,
                glass,
            )));
        }

        for row in self.brain.rows() {
            let Some(Setting { heading, label, value, .. }) = self.setting_of(&row) else { continue };
            let Row::Set(set) = row.clone() else { continue };
            if let Some(heading) = heading {
                lines.push(gap());
                lines.push(plain(parts::heading(heading)));
            }
            let (about, icon) = (view::about_setting(&set), signs::of_setting(&set));
            let chosen = self.keys && self.brain.selected() == Some(&row);
            let id = SharedString::from(format!("set-{set:?}"));
            let element = match &set {
                Set::Receipts | Set::Credit(_) => {
                    let on = match &set {
                        Set::Credit(computer) => d.credits.iter().any(|c| c.computer == *computer && c.allowed),
                        _ => d.settings.receipts,
                    };
                    let to = set.clone();
                    let switch = Switch::new(id.clone()).small().checked(on).accessibility_label(label.clone());
                    let switch =
                        switch.on_click(cx.listener(move |this, _: &bool, window, cx| this.change(to.clone(), 1, window, cx)));
                    Self::setting_line(parts::row(format!("{id}-row"), chosen), icon, label, about, switch)
                }
                _ if self.brain.values(&set).is_some() => {
                    let (names, now) = self.brain.values(&set).unwrap_or_default();
                    let (this, to) = (cx.weak_entity(), set.clone());
                    let button = Button::new(id.clone()).ghost().small().label(value).dropdown_caret(true);
                    let button = button.dropdown_menu(move |menu, _, _| {
                        names.iter().enumerate().fold(menu, |menu, (n, name)| {
                            let (this, to) = (this.clone(), to.clone());
                            menu.item(PopupMenuItem::new(name.clone()).checked(n == now).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.set_to(to.clone(), n, window, cx));
                            }))
                        })
                    });
                    Self::setting_line(parts::row(format!("{id}-row"), chosen), icon, label, about, button)
                }
                _ => {
                    let whole = value.clone();
                    let value = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .max_w(px(320.0))
                        .text_color(theme::muted())
                        .child(div().min_w_0().truncate().child(value))
                        .child(small_icon(IconName::ChevronRight));
                    let value = parts::told("value", value, whole);
                    Self::setting_line(self.row(id, &row, cx), icon, label, about, value)
                }
            };
            lines.push((Some(row), element.test_support().into_any_element()));
        }
        lines
    }
}
