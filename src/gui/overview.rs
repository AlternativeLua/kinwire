//! The overview: every environment on a card of its own, with who works in it, its issues, tests and locked files, and below
//! them the computers.

use super::env::Env;
use super::layers::small_icon;
use super::pages::{path, quiet_column, rest, sentence, time};
use super::parts::{self, Mark};
use super::start::short;
use super::{Shell, motion, theme};
use crate::locks::issue_name;
use crate::net::PeerStatus;
use crate::node::{Overview, Seen};
use crate::providers;
use crate::runs::{self, Standing};
use crate::tui::view;
use crate::tui::{Choice, Form, IssueLine, Layer, Row, Set, Tab};
use crate::wire::{Level, now};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName, component::StyledExt as _, div,
    prelude::FluentBuilder as _, px,
};

/// The widest it gets, so that what belongs together stays close.
const WIDE: f32 = 940.0;
/// How many issues of an environment are listed before one asks for all of them.
const FEW: usize = 4;

/// How a computer stands, in a sign and a word.
pub(super) fn computer_state(p: &PeerStatus) -> (Mark, String) {
    match (p.paused, p.online, &p.problem) {
        (true, ..) => (Mark::Waits, "paused".into()),
        (_, true, _) => (Mark::Full, "online".into()),
        (_, _, Some(problem)) => (Mark::Bad, problem.clone()),
        _ => (Mark::Empty, "offline".into()),
    }
}

pub(super) fn card() -> Div {
    div().flex().flex_none().flex_col().rounded(theme::corner(14.0)).bg(theme::raised()).px_5().py_4()
}

/// The top of a card: its icon, its name, and what there is to do with it.
pub(super) fn head(icon: IconName, name: impl Into<SharedString>, about: impl IntoElement, does: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_h(px(30.0))
        .child(parts::lead(parts::icon(icon)))
        .child(div().flex_none().text_size(theme::letters(15.0)).font_medium().child(name.into()))
        .child(about)
        .child(div().flex_1())
        // The words of its buttons end where the lines below them do, and not their grounds.
        .child(div().flex().flex_none().items_center().gap_1().mr(px(-parts::INSET)).children(does))
}

/// What a few lines are about at their left, and the lines beside it.
fn block(label: &'static str, lines: Vec<AnyElement>) -> Div {
    let label = parts::muted(label).flex_none().w(px(84.0)).pt(px(7.0)).pl_6();
    div().flex().items_start().gap_4().pt_2().child(label).child(div().flex().flex_col().flex_1().min_w_0().children(lines))
}

impl Shell {
    /// A line that can be opened, also with the keys.
    fn entry(&self, id: impl Into<SharedString>, row: Row, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Stateful<Div> {
        let chosen = self.keys && self.at.as_ref() == Some(&row);
        order.push(row.clone());
        let line = parts::row(id.into(), chosen);
        line.on_click(cx.listener(move |this, _, window, cx| this.open_row(row.clone(), window, cx)))
    }

    fn agent_entry(&self, d: &Overview, a: &Seen, order: &mut Vec<Row>, cx: &mut Context<Self>) -> AnyElement {
        let s = &a.agent.status;
        let (doing, waits) = view::busy_with(d, a);
        let words = match (doing, waits) {
            (Some(doing), Some(waits)) if s.state == "works" => format!("{doing}, {waits}"),
            (Some(doing), None) => doing,
            (_, Some(waits)) => waits,
            _ => view::state_word(&s.state).to_string(),
        };
        let level = match a.agent.level {
            Level::Member => None,
            Level::Lead => Some((IconName::Crown, "Lead: decides how shared work is split, and can take over file locks")),
            Level::Helper => Some((IconName::Hand, "Helper: follows leads and members")),
        };
        let level = level.map(|(icon, about)| parts::told("level", parts::lead(small_icon(icon)), about));
        let since = if s.state.is_empty() { String::new() } else { view::ago(now() - s.age_seconds as i64 * 1000) };
        let quiet = a
            .agent
            .quiet
            .then(|| parts::told("quiet", parts::lead(small_icon(IconName::BellOff)), "It wants quiet, so messages wait"));
        let computer = a.address.split_once('@').map_or("", |(_, computer)| computer);
        let program = providers::find(&a.agent.program).map_or(String::new(), |p| format!("Runs in {}", p.name));
        self.entry(format!("agent-{}", a.address), Row::Agent(a.address.clone()), order, cx)
            .child(parts::told("program", parts::agent_icon(providers::icon(&a.agent.program)), program))
            .child(parts::told(
                "name",
                div().flex_none().max_w(px(150.0)).truncate().child(a.agent.name.clone()),
                a.address.clone(),
            ))
            .child(parts::muted(format!("on {computer}")).flex_none())
            .children(level)
            .children(quiet)
            .child(div().w_2().flex_none())
            .child(parts::mark(Mark::of_state(&s.state)))
            .child(parts::told("doing", rest(sentence(&words)).text_color(theme::muted()), sentence(&words)))
            .child(parts::told("since", time(since), "How long it is like this"))
            .test_support()
            .into_any_element()
    }

    /// A session of this window, which goes on in it.
    fn talk_entry(&self, talk: &super::talk::Talk, cx: &mut Context<Self>) -> AnyElement {
        let id = talk.thread.id.clone();
        let icon = providers::parse(&talk.thread.login).map_or("", |l| l.provider.icon);
        let (sign, word) = match super::chat::Chats::state(talk) {
            Some((sign, word)) => (sign, word),
            None if talk.orders.is_some() => (Mark::Full, "Online"),
            None => (Mark::Empty, "Not running"),
        };
        parts::row(SharedString::from(format!("goes-on-{id}")), false)
            .child(parts::agent_icon(icon))
            .child(div().min_w_0().truncate().child(talk.thread.title.clone()))
            .child(div().w_2().flex_none())
            .child(parts::state(sign, word).flex_none())
            .child(div().flex_1())
            .child(time(view::ago(talk.thread.used)))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_talk(&id, window, cx)))
            .test_support()
            .into_any_element()
    }

    /// Begins a session about an issue, with what to say already written down.
    fn start_on(&self, line: &IssueLine, env: &Env, cx: &mut Context<Self>) -> Div {
        let folder = env.folder.clone();
        let name = issue_name(&line.key);
        // The title is a stranger’s text, so it stands there for the person to read before they send it.
        let text = format!(
            "Take issue {name}: {}\n\nCall the kinwire `claim` tool for it first, so that nobody else starts on it.",
            line.title
        );
        let id = format!("start-{}-{}", line.room, line.key);
        let button = parts::icon_button(SharedString::from(id), IconName::SquarePen, "Start a session about it");
        let button = button.on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.write_about(folder.clone(), &text, window, cx);
        }));
        div().flex_none().child(parts::quiet(button).text_color(theme::muted()))
    }

    fn issue_entries(&self, room: &str, env: &Env, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let all: Vec<IssueLine> = self.brain.issue_lines().into_iter().filter(|l| l.room == room).collect();
        let key = format!("issues {}", env.key());
        let open = self.chats.folded.contains(&key);
        let more = all.len().saturating_sub(FEW);
        let shown = if open { all.len() } else { FEW };
        let mut lines: Vec<AnyElement> = Vec::new();
        for l in all.iter().take(shown) {
            let (sign, words) = match &l.claim {
                Some(c) if c.ignored => (Mark::Empty, format!("{}, ignored here", c.holder)),
                Some(c) => (Mark::Full, c.holder.clone()),
                None if l.remarks.is_empty() => (Mark::Empty, "Free".into()),
                None => (Mark::Empty, sentence(&l.remarks.join("; "))),
            };
            let row = Row::Issue(l.room.clone(), l.key.clone(), l.nth);
            let line = self
                .entry(format!("issue-{}-{}-{}", l.room, l.key, l.nth), row, order, cx)
                .group(format!("issue-{}", l.key))
                .child(parts::lead(small_icon(IconName::CircleDot)))
                .child(parts::figures(quiet_column(44.0, issue_name(&l.key))))
                .child(parts::told("title", rest(l.title.clone()), l.title.clone()))
                .children(l.claim.is_none().then(|| self.start_on(l, env, cx)))
                .child(parts::told("state", parts::state(sign, words.clone()).flex_none().max_w(px(220.0)), words));
            lines.push(line.test_support().into_any_element());
        }
        if more > 0 {
            let label = if open { "Show fewer".to_string() } else { format!("Show {more} more") };
            let press = cx.listener(move |this, _, _: &mut Window, cx| this.fold(&key, cx));
            let button = parts::text_button(SharedString::from(format!("more-issues-{room}")), label).on_click(press);
            lines.push(div().flex().ml(px(-parts::INSET)).child(button).into_any_element());
        }
        match self.brain.issues.get(room) {
            None if env.folder.is_some() => lines.push(quiet_line("Asking GitHub…")),
            Some(Err(error)) => lines.push(quiet_line(format!("Not listed: {error}"))),
            _ => {}
        }
        lines
    }

    fn test_entries(&self, d: &Overview, room: &str, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut lines = Vec::new();
        for v in d.runs.iter().filter(|v| v.run.room == room) {
            let run = &v.run;
            let (done, all) = run.count();
            let right = if v.connected { format!("{done} of {all} done") } else { format!("{} is offline", run.name(0)) };
            let commit = run.commit.as_ref().map(|c| format!("Commit {}", runs::short(c))).unwrap_or_default();
            // The checks themselves only for whoever wants to know, or they push everything else away.
            let key = format!("checks {}", v.name);
            let open = self.chats.folded.contains(&key);
            let failed = run.checks.iter().filter(|c| matches!(run.standing(c), Standing::Failed)).count();
            let runs = run.checks.iter().any(|c| matches!(run.standing(c), Standing::Running));
            let sign = match () {
                _ if failed > 0 => Mark::Bad,
                _ if runs => Mark::Works,
                _ if done == all => Mark::Good,
                _ => Mark::Empty,
            };
            let right = if failed > 0 { format!("{right}, {failed} failed") } else { right };
            let label = if open { "Hide checks" } else { "Show checks" };
            let press = cx.listener(move |this, _, _: &mut Window, cx| {
                cx.stop_propagation();
                this.fold(&key, cx);
            });
            let unfold = parts::text_button(SharedString::from(format!("checks-{}", v.name)), label).on_click(press);
            let line = self
                .entry(format!("run-{}", v.name), Row::Run(v.name.clone()), order, cx)
                .child(parts::lead(small_icon(IconName::ListChecks)))
                .child(div().min_w_0().truncate().child(run.title.clone()))
                .child(unfold)
                .child(div().flex_1())
                .child(parts::told("progress", parts::state(sign, right).flex_none(), commit));
            lines.push(line.test_support().into_any_element());
            for (n, check) in run.checks.iter().enumerate().filter(|_| open) {
                let sign = match run.standing(check) {
                    Standing::Passed => Mark::Good,
                    Standing::Failed => Mark::Bad,
                    Standing::Running => Mark::Works,
                    Standing::Partly => Mark::Full,
                    Standing::Open | Standing::Waits | Standing::Skipped => Mark::Empty,
                };
                let (number, words) = (n as u32 + 1, run.words(check));
                let line = self
                    .entry(format!("check-{}-{number}", v.name), Row::Check(v.name.clone(), number), order, cx)
                    .child(parts::figures(quiet_column(16.0, number.to_string()).text_center()))
                    .child(parts::told("check", rest(check.text.clone()), format!("{}\nFor {}", check.text, run.place(check))))
                    .child(parts::told("standing", parts::state(sign, words.clone()).flex_none().max_w(px(220.0)), words));
                lines.push(line.test_support().into_any_element());
            }
        }
        lines
    }

    /// What computers do for each other here, and what they did lately.
    fn task_entries(&self, d: &Overview, room: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        d.jobs.iter().filter(|j| j.room == room).take(8).map(|j| self.job_line(j, cx)).collect()
    }

    fn lock_entries(&self, d: &Overview, room: &str, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let locks = d.locks.iter().filter(|l| l.room == room);
        let lines = locks.map(|l| {
            let left = ((l.until - now()).max(0) as u64).div_ceil(60_000);
            let why = l.why.as_ref().map(|why| format!("{}\n{why}", l.path)).unwrap_or_else(|| l.path.clone());
            let (frees, about) = match l.ignored {
                true => ("ignored here".to_string(), "Agents here may edit it all the same"),
                false => (format!("free in {left} min"), "Then others can edit it, unless it is edited again before"),
            };
            self.entry(format!("lock-{}", l.id), Row::Lock(l.id.clone()), order, cx)
                .child(parts::lead(small_icon(IconName::Lock)))
                .child(parts::told("path", path(300.0, l.path.clone()).flex_shrink(1.0).min_w(px(120.0)), why))
                .child(div().flex_1())
                .child(parts::muted(l.holder.clone()).flex_none())
                .child(parts::told("frees", time(frees), about))
                .test_support()
                .into_any_element()
        });
        lines.collect()
    }

    fn env_card(&self, d: &Overview, env: &Env, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Div {
        let place = env.folder.as_deref().map_or("Not on this computer".to_string(), short);
        let standing = self.standing(env);
        let mut does = Vec::new();
        if !standing.words().is_empty() {
            let sign = if standing.waits > 0 { Mark::Waits } else { Mark::Works };
            does.push(parts::state(sign, standing.words()).flex_none().pr_2().into_any_element());
        }
        if let Some(folder) = env.folder.clone() {
            let button = parts::text_button(format!("open-in-{}", env.name), "New session").icon(IconName::SquarePen);
            let press = cx.listener(move |this, _, window: &mut Window, cx| {
                this.new_session(window, cx);
                this.set_project(Some(folder.clone()), cx);
            });
            does.push(button.tooltip("Start a session in this folder").on_click(press).into_any_element());
        }
        let name = parts::muted(place).min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis_middle();
        let mut sessions: Vec<AnyElement> = self.talks_in(env, false).into_iter().map(|t| self.talk_entry(t, cx)).collect();
        sessions.extend(self.agents_in(d, env).into_iter().map(|a| self.agent_entry(d, a, order, cx)));
        if sessions.is_empty() {
            sessions.push(quiet_line("No sessions are open"));
        }
        let mut blocks = vec![block("Sessions", sessions)];
        if let Some(room) = &env.room {
            let more = [
                ("Issues", self.issue_entries(room, env, order, cx)),
                ("Tasks", self.task_entries(d, room, cx)),
                ("Tests", self.test_entries(d, room, order, cx)),
                ("Locked", self.lock_entries(d, room, order, cx)),
            ];
            blocks.extend(more.into_iter().filter(|(_, lines)| !lines.is_empty()).map(|(label, lines)| block(label, lines)));
        }
        card().child(head(IconName::Folder, env.name.clone(), name, does)).children(blocks)
    }

    fn computers_card(&self, d: &Overview, order: &mut Vec<Row>, cx: &mut Context<Self>) -> Div {
        let add = parts::text_button("add-computer", "Add computer").icon(IconName::Plus);
        let add = add.tooltip("Pair another computer with this one").on_click(cx.listener(|this, _, window, cx| {
            this.act(
                |brain| {
                    brain.layers.push(brain.add_computer());
                    Vec::new()
                },
                window,
                cx,
            );
            this.focus_front(window, cx);
            cx.notify();
        }));
        let rename = |name: Option<String>, cx: &mut Context<Self>| {
            let id = format!("rename-{}", name.as_deref().unwrap_or("this"));
            let button = parts::icon_button(SharedString::from(id), IconName::Pencil, "Rename");
            button.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.rename_computer(name.as_deref(), window, cx);
            }))
        };
        let hush = view::minutes_left(d.settings.quiet_until);
        let here = self
            .entry("this-computer", Row::Computer(d.device.clone()), order, cx)
            .flex()
            .items_center()
            .gap_2()
            .min_h(px(34.0))
            .child(parts::lead(small_icon(IconName::Laptop)))
            .child(div().flex_none().child(d.device.clone()))
            .child(rename(None, cx))
            .child(parts::muted("this computer").flex_1())
            .children(self.battery_sign(&d.device))
            .when(hush > 0, |line| line.child(time(format!("quiet, {hush} min"))));
        let mut lines = vec![here.test_support().into_any_element()];
        lines.extend(self.machine_line(&d.device, cx).map(|line| line.into_any_element()));
        for p in &d.peers {
            let whose = if p.mine { "yours".to_string() } else { p.person.clone() };
            let (sign, word) = computer_state(p);
            let speed = p.path.as_deref().filter(|_| p.online).map(view::speed).unwrap_or_default();
            let shares = p.rooms.iter().map(|r| format!("#{r}")).collect::<Vec<_>>().join(" ");
            let shares = if p.mine { "Reaches every session here".to_string() } else { format!("Shares {shares}") };
            let line = self
                .entry(format!("computer-{}", p.name), Row::Computer(p.name.clone()), order, cx)
                .child(parts::lead(small_icon(if p.mine { IconName::Laptop } else { IconName::UserRound })))
                .child(div().flex_none().child(p.name.clone()))
                .child(rename(Some(p.name.clone()), cx))
                .child(parts::told("whose", parts::muted(whose).flex_none(), shares))
                .child(parts::state(sign, word).flex_1())
                .children(self.battery_sign(&p.name))
                .child(parts::told("speed", time(speed), "How long a message takes there and back"));
            lines.push(line.test_support().into_any_element());
            lines.extend(self.machine_line(&p.name, cx).map(|line| line.into_any_element()));
        }
        if d.peers.is_empty() {
            let words = quiet_line("Add another one to work together with its agents");
            lines.push(div().pl(px(24.0)).child(words).into_any_element());
        }
        let lines = div().flex().flex_col().pt_1().children(lines);
        card()
            .child(head(IconName::Network, "Computers", div(), vec![self.graphs_button("graphs", cx), add.into_any_element()]))
            .child(lines)
    }

    pub(super) fn overview_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut order = Vec::new();
        let link = parts::text_button("link-folder", "Link folder").icon(IconName::FolderPlus);
        let link = link.tooltip("A linked project can be shared with other computers, and shows its issues and tests here");
        let link = link.on_click(cx.listener(|this, _, window, cx| this.open_row(Row::Set(Set::AddRoom), window, cx)));
        let run = parts::text_button("new-run", "New test run").icon(IconName::ListChecks);
        let run = run.tooltip("Start one from a list of checks").on_click(cx.listener(|this, _, window, cx| {
            this.act(
                |brain| {
                    let form = brain.new_run();
                    brain.layers.extend(form);
                    Vec::new()
                },
                window,
                cx,
            );
            this.focus_front(window, cx);
            cx.notify();
        }));
        let (mut cards, mut actions) = (Vec::new(), Vec::new());
        if let Some(d) = &self.brain.data {
            actions = vec![run.into_any_element(), link.into_any_element()];
            // First, as it is the same whatever one works on, and a few lines long.
            cards.push(self.computers_card(d, &mut order, cx));
            cards.extend(self.look.total.then(|| self.total_card(cx)));
            let envs = self.envs();
            cards.extend(envs.iter().map(|env| self.env_card(d, env, &mut order, cx)));
            if envs.is_empty() {
                let start = parts::text_button("first-session", "Start a session").icon(IconName::SquarePen);
                let start = start.on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx)));
                let words = "No environments yet. Each project you open a session in gets its own place here.";
                cards.push(parts::empty(IconName::Folder, words, Some(start)));
            }
        } else if self.brain.problem.is_none() {
            cards.push(div().child(parts::muted("Connecting to the background program…")));
        }
        actions.extend(self.side_buttons(cx));
        self.order = order;
        let cards = cards.into_iter().enumerate();
        let cards = cards.map(|(n, card)| motion::come(card.w_full().max_w(px(WIDE)), ("card", n), n * 2));
        let list = div()
            .id("overview")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll[Tab::Overview as usize])
            .gap_4()
            .px(px(parts::EDGE))
            .pt_1()
            .pb_8()
            .children(cards);
        div().flex().flex_col().flex_1().min_h_0().child(parts::header("Overview", actions)).child(list).into_any_element()
    }

    /// Moves the mark that the keys have on the overview.
    pub(super) fn move_mark(&mut self, by: isize) {
        let last = self.order.len() as isize - 1;
        if last < 0 {
            return;
        }
        let at = self.at.as_ref().and_then(|at| self.order.iter().position(|row| row == at));
        let to = match at {
            Some(at) => (at as isize).saturating_add(by).clamp(0, last),
            None => {
                if by > 0 {
                    0
                } else {
                    last
                }
            }
        };
        self.at = self.order.get(to as usize).cloned();
    }

    /// Opens the form for the name of a computer: this one, or one it is paired with.
    pub(super) fn rename_computer(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = name else { return self.open_row(Row::Set(Set::Device), window, cx) };
        self.open_row_menu(Row::Computer(name.into()), window, cx);
        self.act(
            |brain| {
                let Some(Layer::Menu { items, .. }) = brain.layers.pop() else { return Vec::new() };
                let form = items.into_iter().find_map(|(_, choice)| match choice {
                    Choice::Open(layer) if matches!(*layer, Layer::Ask { form: Form::Rename(_), .. }) => Some(*layer),
                    _ => None,
                });
                brain.layers.extend(form);
                Vec::new()
            },
            window,
            cx,
        );
        cx.notify();
    }
}

fn quiet_line(text: impl Into<SharedString>) -> AnyElement {
    parts::muted(text).py(px(7.0)).into_any_element()
}
