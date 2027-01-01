//! The usage page, and the few pieces that lists are made of.

use super::layers::small_icon;
use super::{Shell, motion, parts, theme};
use crate::node::Overview;
use crate::providers;
use crate::tui::view;
use crate::tui::{Row, Tab, limits_menu};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName, component::StyledExt as _, div,
    prelude::FluentBuilder as _, px,
};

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

/// The name of a group, with its icon before it. The rows below begin at the same places.
fn group(icon: IconName, name: impl Into<SharedString>) -> Div {
    let head = div().flex().flex_none().items_center().gap_2().min_h(px(34.0)).font_medium();
    head.child(parts::lead(parts::icon(icon))).child(name.into())
}

/// Text of a column that is this wide, and is cut off where it does not fit.
fn column(wide: f32, text: impl Into<SharedString>) -> Div {
    div().flex_none().w(px(wide)).truncate().child(text.into())
}

pub(super) fn quiet_column(wide: f32, text: impl Into<SharedString>) -> Div {
    column(wide, text).text_color(theme::muted())
}

pub(super) fn rest(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

/// Paths are cut in the middle, so that the name of the file and its ending stay.
pub(super) fn path(wide: f32, text: impl Into<SharedString>) -> Div {
    div().flex_none().w(px(wide)).overflow_hidden().whitespace_nowrap().text_ellipsis_middle().child(text.into())
}

pub(super) fn time(text: impl Into<SharedString>) -> Div {
    parts::figures(parts::muted(text).flex_none())
}

impl Shell {
    pub(super) fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.brain.tab == Tab::Overview {
            return self.overview_page(cx);
        }
        let tab = Tab::Usage;
        let wide = self.wide(window).0 >= 760.0;
        let lines = match &self.brain.data {
            None if self.brain.problem.is_none() => vec![note("Connecting to the background program…")],
            None => Vec::new(),
            Some(d) => self.usage(d, wide, cx),
        };
        let actions = self.side_buttons(cx);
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

    /// A row that opens something when it is clicked.
    fn row(&self, id: impl Into<SharedString>, row: &Row, cx: &mut Context<Self>) -> Stateful<Div> {
        let chosen = self.keys && self.brain.selected() == Some(row);
        let to = row.clone();
        parts::row(id.into(), chosen).on_click(cx.listener(move |this, _, window, cx| this.open_row(to.clone(), window, cx)))
    }

    fn line(row: Row, element: Stateful<Div>) -> Line {
        (Some(row), element.test_support().into_any_element())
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
        let spent = self.brain.spent();
        if spent.is_empty() {
            return vec![note("What your sessions use stands here once the first one has worked.")];
        }
        for (computer, plans, sessions) in spent {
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
                let windows = [
                    ("5 hours", IconName::Clock, &plan.five_hour),
                    ("7 days", IconName::CalendarDays, &plan.seven_day),
                    ("Opus", IconName::Sparkles, &plan.seven_day_opus),
                    ("Sonnet", IconName::Sparkles, &plan.seven_day_sonnet),
                    ("Fable", IconName::Sparkles, &plan.seven_day_fable),
                ];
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
            let head = div().flex().flex_none().items_center().gap_2().min_h(px(30.0)).mt_4().text_color(theme::muted());
            lines.push(plain(head.text_size(theme::letters(12.0)).child(rest("Session")).child("Tokens:").child(numbers(names))));
            for (address, s) in sessions {
                let icon = d.agents.iter().find(|a| a.address == address).map_or("", |a| providers::icon(&a.agent.program));
                let room = s.room.clone().unwrap_or_default();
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
}
