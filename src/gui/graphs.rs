//! How busy computers were lately, as graphs over time. They are only there once the person turns them on.

use super::machines::tone;
use super::parts;
use super::{Shell, theme};
use crate::machine::size;
use crate::wire::{Machine, now};
use gpui_kit::{
    AnyElement, Bounds, Context, DispatchPhase, Div, Entity, HitboxBehavior, Hsla, InteractiveElement as _, IntoElement as _,
    LineCap, LineJoin, MouseMoveEvent, ParentElement as _, PathBuilder, PathStyle, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, StrokeOptions, Styled as _, TestSupportExt as _, Window, assets::IconName, canvas,
    component::Selectable as _, div, fill, point, px, size as area,
};
use std::collections::VecDeque;

/// When someone looked at a computer, and how busy its processor, its memory and its graphics were then, up to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub parts: [f32; 3],
}

const MINUTE: i64 = 60_000;
/// How much is kept, and the most that a graph shows.
pub const KEPT: i64 = 10 * MINUTE;
/// With a longer break than this between two looks, nobody knows what was in between.
const BREAK: i64 = 150_000;
const HIGH: f32 = 48.0;

/// How far back a graph goes: no further than there is something to see.
fn span(first: i64, now: i64) -> i64 {
    [2, 5].map(|m| m * MINUTE).into_iter().find(|span| now - first <= *span).unwrap_or(KEPT)
}

/// The lines of one part, from left to right and from 0 at the bottom to 1, and a new one after each break.
fn lines(past: &VecDeque<Sample>, which: usize, from: i64, now: i64) -> Vec<Vec<(f32, f32)>> {
    let mut lines: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut last = None;
    for sample in past.iter().filter(|s| (from..=now).contains(&s.at)) {
        let x = (sample.at - from) as f32 / (now - from).max(1) as f32;
        let place = (x, sample.parts[which].clamp(0.0, 1.0));
        match lines.last_mut().filter(|_| last.is_some_and(|last| sample.at - last <= BREAK)) {
            Some(line) => line.push(place),
            None => lines.push(vec![place]),
        }
        last = Some(sample.at);
    }
    lines
}

/// The look that is nearest to a place in the graph.
fn nearest(past: &VecDeque<Sample>, x: f32, from: i64, now: i64) -> Option<i64> {
    let at = from + (x as f64 * (now - from) as f64) as i64;
    past.iter().map(|s| s.at).filter(|t| (from..=now).contains(t)).min_by_key(|t| (t - at).abs())
}

fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) / 1000 {
        0..5 => "now".into(),
        s @ 5..60 => format!("{s} s ago"),
        s => format!("{} min ago", s / 60),
    }
}

/// Draws a graph into its place.
fn paint(bounds: Bounds<Pixels>, lines: &[Vec<(f32, f32)>], marked: Option<(f32, f32)>, tone: Hsla, window: &mut Window) {
    let to = |(x, y): (f32, f32)| -> Point<Pixels> {
        point(bounds.left() + bounds.size.width * x, bounds.bottom() - bounds.size.height * y)
    };
    for part in [0.0, 0.5, 1.0] {
        window.paint_quad(fill(Bounds::new(to((0.0, part)), area(bounds.size.width, px(1.0))), theme::line()));
    }
    let round =
        StrokeOptions { line_width: 1.5, line_cap: LineCap::Round, line_join: LineJoin::Round, ..StrokeOptions::default() };
    for line in lines.iter().filter(|l| l.len() > 1) {
        let (first, last) = (line[0], line[line.len() - 1]);
        let mut ground = PathBuilder::fill();
        ground.move_to(to((first.0, 0.0)));
        line.iter().for_each(|p| ground.line_to(to(*p)));
        ground.line_to(to((last.0, 0.0)));
        ground.close();
        let mut stroke = PathBuilder::stroke(px(1.5)).with_style(PathStyle::Stroke(round));
        stroke.move_to(to(first));
        line[1..].iter().for_each(|p| stroke.line_to(to(*p)));
        for (path, color) in [(ground, theme::text().opacity(0.10)), (stroke, theme::text().opacity(0.75))] {
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
    if let Some((x, _)) = marked {
        window.paint_quad(fill(Bounds::new(to((x, 1.0)), area(px(1.0), bounds.size.height)), theme::muted()));
    }
    // The colour says how full it is at that moment, as in the bars.
    if let Some(at) = marked.or_else(|| lines.last().and_then(|l| l.last().copied())) {
        let dot = Bounds::centered_at(to(at), area(px(6.0), px(6.0)));
        window.paint_quad(fill(dot, tone).corner_radii(px(3.0)));
    }
}

impl Shell {
    /// Turns the graphs on and off, for the overview and the view of a computer.
    pub(super) fn graphs_button(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let on = self.look.graphs;
        let name = if on { "Hide the graphs" } else { "Show use over time as graphs" };
        let button = parts::icon_button(id, IconName::ChartLine, name).selected(on);
        let press = cx.listener(|this, _: &gpui_kit::ClickEvent, _, cx| {
            this.graph_at = None;
            this.set_look(theme::Look { graphs: !this.look.graphs, ..this.look }, cx);
        });
        button.on_click(press).into_any_element()
    }

    /// A graph for each part of a computer, side by side and all with the same scale.
    pub(super) fn graphs(&self, place: &'static str, name: &str, m: &Machine, cx: &mut Context<Self>) -> Div {
        let memory = format!("{} of {}", size(m.memory_used, true), size(m.memory, true));
        let mut all = vec![("Processor", 0, format!("{:.0}%", m.busy))];
        // With several cards it is the one that works hardest.
        let card = m.cards.iter().map(|c| c.busy).fold(0.0, f32::max);
        all.extend((!m.cards.is_empty()).then(|| ("Graphics", 2, format!("{card:.0}%"))));
        all.push(("Memory", 1, memory));
        let all = all.into_iter().map(|(label, which, value)| self.graph(place, name, label, which, value, cx));
        div().flex().gap_4().children(all)
    }

    fn graph(
        &self,
        place: &'static str,
        name: &str,
        label: &'static str,
        which: usize,
        value: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = now();
        let none = VecDeque::new();
        let past = self.busy.get(name).unwrap_or(&none);
        let long = past.iter().find(|s| now - s.at <= KEPT).map_or(2 * MINUTE, |first| span(first.at, now));
        let from = now - long;
        let lines = lines(past, which, from, now);
        // What is pointed at counts for all parts of that computer, to see what happened together.
        let pointed = self.graph_at.as_ref().filter(|(_, of, _)| of == name);
        let pointed = pointed.and_then(|(.., at)| past.iter().find(|s| s.at == *at && s.at >= from));
        let marked = pointed.map(|s| ((s.at - from) as f32 / long as f32, s.parts[which].clamp(0.0, 1.0)));
        let said = pointed.map_or(value, |s| format!("{:.0}%, {}", s.parts[which] * 100.0, ago(s.at, now)));
        let latest = lines.last().and_then(|l| l.last()).map_or(0.0, |p| p.1);
        let color = theme::sign(tone(marked.map_or(latest, |m| m.1)));
        let key: SharedString = format!("{place}-{name}-{which}").into();
        let (this, of, looks): (Entity<Self>, _, _) = (cx.entity(), name.to_string(), past.clone());
        let id = key.clone();
        let drawn = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                paint(bounds, &lines, marked, color, window);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let x = (event.position.x - bounds.left()) / bounds.size.width.max(px(1.0));
                    let at = hitbox.is_hovered(window).then(|| nearest(&looks, x, from, now)).flatten();
                    let before = this.read(cx).graph_at.as_ref();
                    let own = before.is_some_and(|(by, ..)| *by == key);
                    let next = at.map(|at| (key.clone(), of.clone(), at));
                    // Whoever did not mark it leaves it to the one that did.
                    if (next.is_some() || own) && before != next.as_ref() {
                        this.update(cx, |this, cx| {
                            this.graph_at = next;
                            cx.notify();
                        });
                    }
                });
            },
        );
        let small = |words: String| parts::muted(words).text_size(theme::letters(12.0));
        let head = div().flex().items_center().justify_between().gap_2().child(small(label.into()).flex_none());
        let head = head.child(parts::figures(div().min_w_0().truncate().text_size(theme::letters(12.0)).child(said.clone())));
        let time = |words: String| parts::muted(words).text_size(theme::letters(11.0));
        let feet = div().flex().justify_between().child(time(format!("{} min ago", long / MINUTE))).child(time("Now".into()));
        div()
            .id(SharedString::from(format!("graph-{id}")))
            .aria_label(SharedString::from(format!("{label}, {said}")))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(head)
            .child(drawn.w_full().h(px(HIGH)))
            .child(feet)
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(looks: &[(i64, f32)]) -> VecDeque<Sample> {
        looks.iter().map(|(at, busy)| Sample { at: *at, parts: [*busy, 0.5, 0.0] }).collect()
    }

    #[test]
    fn time_is_as_long_as_it_was_and_breaks_stay_empty() {
        let past = past(&[(0, 0.1), (100_000, 0.2), (400_000, 1.4), (500_000, 0.4)]);
        let found = lines(&past, 0, 0, 500_000);
        assert_eq!(found, [vec![(0.0, 0.1), (0.2, 0.2)], vec![(0.8, 1.0), (1.0, 0.4)]]);
        // What is older than the graph is not in it.
        assert_eq!(lines(&past, 0, 300_000, 500_000), [vec![(0.5, 1.0), (1.0, 0.4)]]);
        assert!(lines(&VecDeque::new(), 0, 0, 1).is_empty());
    }

    #[test]
    fn a_graph_goes_back_as_far_as_there_is_something() {
        assert_eq!([0, 2, 3, 5, 6, 60].map(|m| span(0, m * MINUTE) / MINUTE), [2, 2, 5, 5, 10, 10]);
    }

    #[test]
    fn what_is_pointed_at_is_the_nearest_look() {
        let past = past(&[(0, 0.1), (100, 0.2), (400, 0.3)]);
        assert_eq!([0.0, 0.2, 0.9].map(|x| nearest(&past, x, 0, 500)), [Some(0), Some(100), Some(400)]);
        assert_eq!(nearest(&past, 0.0, 450, 500), None);
        assert_eq!([0, 40_000, 190_000].map(|t| ago(0, t)), ["now", "40 s ago", "3 min ago"]);
    }
}
