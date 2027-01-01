//! What computers are made of, and how busy they are right now.

use super::parts;
use super::theme::{self, Tone};
use super::{Place, Shell};
use crate::ipc::{self, Request};
use crate::machine::size;
use crate::tui::Tab;
use crate::wire::Machine;
use anyhow::Result;
use gpui_kit::{
    Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::parts::Tipped as _;

/// How many looks back the small picture goes.
const PAST: usize = 40;
const HIGH: f32 = 16.0;

fn tone(part: f32) -> Tone {
    match part {
        p if p >= 0.9 => Tone::Bad,
        p if p >= 0.7 => Tone::Waits,
        _ => Tone::Good,
    }
}

/// How much of something is used: its name, a bar, and the number.
fn meter(id: SharedString, name: &'static str, part: f32, value: String, about: String) -> gpui_kit::Stateful<Div> {
    let part = part.clamp(0.0, 1.0);
    let bar = div().flex_none().w(px(56.0)).h(px(4.0)).rounded_full().bg(theme::line());
    let bar = bar.child(div().h_full().rounded_full().w(px(56.0 * part.max(0.02))).bg(theme::sign(tone(part))));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .child(parts::muted(name).text_size(px(12.0)))
        .child(bar)
        .child(parts::figures(parts::muted(value).text_size(px(12.0))))
        .tipped(about)
}

/// 3 days, or 5 h.
fn lasted(seconds: u64) -> String {
    match seconds / 3600 {
        0 => format!("{} min", seconds / 60),
        h @ 1..48 => format!("{h} h"),
        h => format!("{} days", h / 24),
    }
}

impl Shell {
    /// Asks often while the person looks at them, and else only now and then.
    pub(super) fn measure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let looks = self.shows(&Place::Page) && self.brain.tab == Tab::Overview;
        let every = if looks { 4 } else { 120 };
        if !self.beat.is_multiple_of(every) || self.measuring {
            return;
        }
        let Some(home) = self.link.as_ref().map(|l| l.home.clone()) else { return };
        self.measuring = true;
        let work = async move { ipc::call::<Vec<(String, Machine)>>(&home, &Request::Machines).await };
        let then = |this: &mut Self, found: Result<Vec<(String, Machine)>>, _: &mut Window, cx: &mut Context<Self>| {
            this.measuring = false;
            this.measured(found.unwrap_or_default(), cx);
        };
        self.ask(work, then, window, cx);
    }

    pub(super) fn measured(&mut self, found: Vec<(String, Machine)>, cx: &mut Context<Self>) {
        for (name, machine) in &found {
            let past = self.busy.entry(name.clone()).or_default();
            past.push_back(machine.busy);
            if past.len() > PAST {
                past.pop_front();
            }
        }
        self.machines = found;
        cx.notify();
    }

    /// The line below a computer: what it is, and how much of it is used.
    pub(super) fn machine_line(&self, name: &str) -> Option<Div> {
        let (_, m) = self.machines.iter().find(|(n, _)| n == name)?;
        let id = |what: &str| SharedString::from(format!("{what}-{name}"));
        let part = |used: u64, all: u64| if all == 0 { 0.0 } else { used as f32 / all as f32 };
        let past = self.busy.get(name);
        let bars = past.into_iter().flatten().map(|busy| {
            let high = (busy / 100.0 * HIGH).clamp(1.0, HIGH);
            div().flex_none().w(px(2.0)).h(px(high)).rounded(px(1.0)).bg(theme::sign(tone(busy / 100.0)))
        });
        let bars = div().flex().flex_none().items_end().gap(px(1.0)).h(px(HIGH)).children(bars);
        let disk = m.disk.saturating_sub(m.disk_free);
        let meters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .child(meter(
                id("busy"),
                "Processor",
                m.busy / 100.0,
                format!("{:.0}%", m.busy),
                format!("{}\n{} cores", m.chip, m.cores),
            ))
            .child(meter(
                id("memory"),
                "Memory",
                part(m.memory_used, m.memory),
                format!("{} of {}", size(m.memory_used, true), size(m.memory, true)),
                "What programs use of it right now".into(),
            ))
            .child(meter(
                id("disk"),
                "Disk",
                part(disk, m.disk),
                format!("{} free", size(m.disk_free, false)),
                format!("{} of {} used", size(disk, false), size(m.disk, false)),
            ))
            .when(past.is_some_and(|p| p.len() > 1), |row| row.child(bars));
        let specs = [m.specs(), m.system.clone(), format!("on for {}", lasted(m.up_seconds))];
        let specs = specs.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        let specs = parts::muted(specs).text_size(px(12.0)).truncate().into_any_element();
        Some(div().flex().flex_col().gap_1().pl(px(24.0)).pb_2().child(specs).child(meters))
    }

    /// The same in a few words, for a tooltip.
    pub(super) fn machine_words(&self, name: &str) -> String {
        let found = self.machines.iter().find(|(n, _)| n == name);
        let words = found.map(|(_, m)| {
            let free = m.memory.saturating_sub(m.memory_used);
            format!("\n{}\nProcessor {:.0}%, {} of memory free", m.specs(), m.busy, size(free, true))
        });
        words.unwrap_or_default()
    }
}
