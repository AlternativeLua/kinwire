//! What computers are made of, and how busy they are right now.

use super::graphs::{KEPT, Sample};
use super::parts;
use super::theme::{self, Tone};
use super::{Front, Place, Shell};
use crate::ipc::{self, Request};
use crate::machine::size;
use crate::tui::{Row, Tab};
use crate::wire::Machine;
use anyhow::Result;
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, assets::IconName, component::Icon, div,
    prelude::FluentBuilder as _, px,
};

use super::parts::Tipped as _;

/// How many looks back the small picture goes.
const PAST: usize = 40;
const HIGH: f32 = 16.0;

pub(super) fn tone(part: f32) -> Tone {
    match part {
        p if p >= 0.9 => Tone::Bad,
        p if p >= 0.7 => Tone::Waits,
        _ => Tone::Good,
    }
}

/// How much of something is used: its name, a bar, and the number.
fn meter(id: SharedString, name: &'static str, part: f32, value: String, about: String) -> AnyElement {
    let part = part.clamp(0.0, 1.0);
    let bar = div().flex_none().w(px(56.0)).h(px(4.0)).rounded_full().bg(theme::line());
    let bar = bar.child(div().h_full().rounded_full().w(px(56.0 * part.max(0.02))).bg(theme::sign(tone(part))));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .child(parts::muted(name).text_size(theme::letters(12.0)))
        .child(bar)
        .child(parts::figures(parts::muted(value).text_size(theme::letters(12.0))))
        .tipped(about)
        .test_support()
        .into_any_element()
}

fn part(used: u64, all: u64) -> f32 {
    if all == 0 { 0.0 } else { used as f32 / all as f32 }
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
        let looks = self.shows(&Place::Page) && self.brain.tab == Tab::Overview || matches!(self.front, Some(Front::Computer(_)));
        let every = match looks {
            true => 4,
            // A graph has something to show when one comes back to it.
            false if self.look.graphs => 30,
            false => 120,
        };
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
        self.measured_at(crate::wire::now(), found, cx);
    }

    pub(super) fn measured_at(&mut self, at: i64, found: Vec<(String, Machine)>, cx: &mut Context<Self>) {
        for (name, m) in &found {
            let past = self.busy.entry(name.clone()).or_default();
            let card = m.cards.iter().map(|c| c.busy).fold(0.0, f32::max);
            past.push_back(Sample { at, parts: [m.busy / 100.0, part(m.memory_used, m.memory), card / 100.0] });
            while past.front().is_some_and(|first| at - first.at > KEPT && past.len() > PAST) {
                past.pop_front();
            }
        }
        self.machines = found;
        cx.notify();
    }

    fn machine(&self, name: &str) -> Option<&Machine> {
        self.machines.iter().find(|(n, _)| n == name).map(|(_, m)| m)
    }

    /// How full the battery of a laptop is, and whether it is on charge.
    pub(super) fn battery_sign(&self, name: &str) -> Option<AnyElement> {
        let b = self.machine(name)?.battery?;
        let (icon, low) = match (b.plugged, b.percent) {
            (true, _) if b.charging => (IconName::BatteryCharging, None),
            (true, _) => (IconName::BatteryPlus, None),
            (_, 0..=10) => (IconName::BatteryWarning, Some(Tone::Bad)),
            (_, 11..=25) => (IconName::BatteryLow, Some(Tone::Waits)),
            (_, 26..=70) => (IconName::BatteryMedium, None),
            _ => (IconName::BatteryFull, None),
        };
        let color = low.map_or(theme::muted(), theme::sign);
        let sign = Icon::new(icon).size(px(16.0)).text_color(color);
        let words = parts::figures(parts::muted(format!("{}%", b.percent)).text_size(theme::letters(12.0)));
        let line = div().flex().flex_none().items_center().gap_1().child(sign).child(words);
        Some(parts::told(SharedString::from(format!("battery-{name}")), line, b.words()).test_support().into_any_element())
    }

    /// How busy one part of it was lately, as small bars.
    fn past_bars(&self, name: &str, which: usize, high: f32) -> Option<Div> {
        let past = self.busy.get(name).filter(|p| p.len() > 1)?;
        let bars = past.iter().skip(past.len().saturating_sub(PAST)).map(|look| {
            let part = look.parts[which].clamp(0.0, 1.0);
            div().flex_none().w(px(2.0)).h(px((part * high).max(1.0))).rounded(px(1.0)).bg(theme::sign(tone(part)))
        });
        Some(div().flex().flex_none().items_end().gap(px(1.0)).h(px(high)).children(bars))
    }

    /// Why there is nothing to see of a computer.
    fn not_measured(&self, name: &str) -> Option<String> {
        let d = self.brain.data.as_ref()?;
        if self.machine(name).is_some() {
            return None;
        }
        let peer = d.peers.iter().find(|p| p.name == name);
        let helper = d.helpers.iter().find(|h| h.name == name);
        Some(match (peer, helper) {
            (Some(p), _) if !p.mine => format!("Only {} sees what it is made of and how busy it is", p.person),
            (Some(p), _) if p.paused => "It is paused".into(),
            (Some(p), _) if !p.online => match helper.map(|h| h.specs.as_str()).filter(|s| !s.is_empty()) {
                Some(specs) => format!("{specs}. It is not connected, so its use is not known"),
                None => "It is not connected".into(),
            },
            // One that says nothing about taking work is from before that.
            (Some(_), Some(h)) if h.helps.is_empty() => {
                "It runs an older Kinwire, which cannot tell its specs and use. Update Kinwire on it to see them here".into()
            }
            _ => "Measuring…".into(),
        })
    }

    /// The line below a computer: what it is, and how much of it is used.
    pub(super) fn machine_line(&self, name: &str, cx: &mut Context<Self>) -> Option<Div> {
        let place = div().flex().flex_col().gap_1().pl(px(24.0)).pb_2();
        let Some(m) = self.machine(name) else {
            return self.not_measured(name).map(|why| place.child(parts::muted(why).text_size(theme::letters(12.0))));
        };
        let id = |what: &str| SharedString::from(format!("{what}-{name}"));
        let disk = m.disk.saturating_sub(m.disk_free);
        let cards = m.cards.iter().enumerate().map(|(n, c)| {
            let about = match c.memory {
                0 => c.name.clone(),
                all => format!("{}\n{} of {} of its memory used", c.name, size(c.memory_used, true), size(all, true)),
            };
            meter(id(&format!("card-{n}")), "Graphics", c.busy / 100.0, format!("{:.0}%", c.busy), about)
        });
        let disk = meter(
            id("disk"),
            "Disk",
            part(disk, m.disk),
            format!("{} free", size(m.disk_free, false)),
            format!("{} of {} used", size(disk, false), size(m.disk, false)),
        );
        let specs = [m.specs(), m.system.clone(), format!("on for {}", lasted(m.up_seconds))];
        let specs = specs.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        let place = place.child(parts::muted(specs).text_size(theme::letters(12.0)));
        if self.look.graphs {
            let graphs = self.graphs("card", name, m, cx);
            return Some(place.child(graphs.py_1()).child(div().flex().child(disk)));
        }
        let meters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_1()
            .child(meter(
                id("busy"),
                "Processor",
                m.busy / 100.0,
                format!("{:.0}%", m.busy),
                format!("{}\n{} cores", m.chip, m.cores),
            ))
            .children(cards)
            .child(meter(
                id("memory"),
                "Memory",
                part(m.memory_used, m.memory),
                format!("{} of {}", size(m.memory_used, true), size(m.memory, true)),
                "What programs use of it right now".into(),
            ))
            .child(disk)
            .children(self.past_bars(name, 0, HIGH));
        Some(place.child(meters))
    }

    /// Everything about one computer, for its dialog: what it is, how much is used and was lately, and what runs on it.
    pub(super) fn machine_dialog(&self, name: &str, cx: &mut Context<Self>) -> Div {
        let Some(d) = &self.brain.data else { return div() };
        let here = d.device == name;
        let fact = |label: &'static str, value: String| {
            let label = parts::muted(label).flex_none().w(px(104.0));
            div().flex().items_start().gap_2().py(px(3.0)).child(label).child(div().flex_1().min_w_0().child(value))
        };
        let used = |label: &'static str, part: f32, value: String, which: Option<usize>| {
            let bar = div().flex_1().h(px(6.0)).rounded_full().bg(theme::line()).overflow_hidden();
            let filled = div().h_full().rounded_full().w(gpui_kit::relative(part.clamp(0.01, 1.0))).bg(theme::sign(tone(part)));
            let past = which.filter(|_| !self.look.graphs).and_then(|w| self.past_bars(name, w, 20.0));
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_h(px(30.0))
                .child(parts::muted(label).flex_none().w(px(100.0)))
                .child(bar.child(filled))
                .child(parts::figures(div().flex_none().w(px(132.0)).child(value)))
                .when(!self.look.graphs, |line| {
                    line.child(div().flex().flex_none().justify_end().w(px(PAST as f32 * 3.0)).children(past))
                })
        };
        let peer = d.peers.iter().find(|p| p.name == name);
        let state = peer.map(|p| {
            let (sign, word) = super::overview::computer_state(p);
            let speed = p.path.as_deref().filter(|_| p.online).map(crate::tui::view::speed).unwrap_or_default();
            let speed = (!speed.is_empty()).then(|| parts::muted(format!("{speed} away")));
            div().flex().items_center().gap_2().pb_2().child(parts::state(sign, super::pages::sentence(&word))).children(speed)
        });
        let mut body = div().flex().flex_col().children(state);
        let contact = match here {
            true => d.settings.contact.clone(),
            false => d.helpers.iter().find(|h| h.name == name).map(|h| h.contact.clone()).unwrap_or_default(),
        };
        if here || peer.is_some_and(|p| p.mine) {
            body = body.child(self.contact_line(name, &contact, cx));
        }
        match self.machine(name) {
            None => {
                body = body.children(self.not_measured(name).map(|why| div().py_2().child(why)));
            }
            Some(m) => {
                body = body.child(fact("Processor", format!("{}, {} cores", m.chip, m.cores)));
                body = body.children(m.cards.iter().map(|c| {
                    let memory = if c.memory > 0 { format!(", {}", size(c.memory, true)) } else { String::new() };
                    fact("Graphics", format!("{}{memory}", c.name))
                }));
                let disk = m.disk.saturating_sub(m.disk_free);
                body = body
                    .child(fact("Memory", size(m.memory, true)))
                    .child(fact("Disk", size(m.disk, false)))
                    .child(fact("System", m.system.clone()))
                    .child(fact("On for", lasted(m.up_seconds)))
                    .children(m.battery.map(|b| fact("Battery", format!("{}%. {}", b.percent, b.words()))))
                    .child(
                        parts::section("In use").items_center().justify_between().child(self.graphs_button("dialog-graphs", cx)),
                    )
                    .children(self.look.graphs.then(|| self.graphs("dialog", name, m, cx).pt_1().pb_3()))
                    .child(used("Processor", m.busy / 100.0, format!("{:.0}%", m.busy), Some(0)));
                for c in &m.cards {
                    body = body.child(used("Graphics", c.busy / 100.0, format!("{:.0}%", c.busy), Some(2)));
                    if c.memory > 0 {
                        let value = format!("{} of {}", size(c.memory_used, true), size(c.memory, true));
                        body = body.child(used("Its memory", part(c.memory_used, c.memory), value, None));
                    }
                }
                let memory = format!("{} of {}", size(m.memory_used, true), size(m.memory, true));
                body = body.child(used("Memory", part(m.memory_used, m.memory), memory, Some(1))).child(used(
                    "Disk",
                    part(disk, m.disk),
                    format!("{} free", size(m.disk_free, false)),
                    None,
                ));
            }
        }
        let end = format!("@{name}");
        let agents: Vec<_> = d
            .agents
            .iter()
            .filter(|a| a.address.ends_with(&end))
            .map(|a| {
                let to = a.address.clone();
                let room = a.agent.room.clone().map(|r| format!("in {r}")).unwrap_or_default();
                let state = &a.agent.status.state;
                parts::row(SharedString::from(format!("on-it-{}", a.address)), false)
                    .min_h(px(30.0))
                    .child(parts::agent_icon(crate::providers::icon(&a.agent.program)))
                    .child(div().flex_none().child(a.agent.name.clone()))
                    .child(parts::muted(room).flex_1().min_w_0().truncate())
                    .child(parts::state(parts::Mark::of_state(state), crate::tui::view::state_word(state)).flex_none())
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to_agent(&to, window, cx)))
                    .test_support()
            })
            .collect();
        if !agents.is_empty() {
            body = body.child(parts::section("Sessions")).children(agents);
        }
        let more = (!here).then(|| {
            let to = name.to_string();
            parts::text_button("computer-more", "Rename, pause or unpair…").on_click(cx.listener(move |this, _, window, cx| {
                this.front = None;
                this.open_row_menu(Row::Computer(to.clone()), window, cx);
            }))
        });
        body.child(div().flex().pt_4().ml(px(-6.0)).children(more))
    }

    /// Shows one computer with its specs and its use.
    pub(super) fn open_computer(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.front = Some(Front::Computer(name.into()));
        // Not only with the next look in a while.
        self.beat = 0;
        self.measure(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The same in a few words, for a tooltip.
    pub(super) fn machine_words(&self, name: &str) -> String {
        let words = self.machine(name).map(|m| {
            let free = m.memory.saturating_sub(m.memory_used);
            let cards = m.cards.iter().map(|c| format!("graphics {:.0}%, ", c.busy)).collect::<String>();
            let battery = m.battery.map(|b| format!("\nBattery {}%. {}", b.percent, b.words())).unwrap_or_default();
            format!("{}\nProcessor {:.0}%, {cards}{} of memory free{battery}", m.specs(), m.busy, size(free, true))
        });
        words.or_else(|| self.not_measured(name)).map(|w| format!("\n{w}")).unwrap_or_default()
    }
}
