//! What moves, and how. Something that comes is fast at first and then settles, and something that goes from one place to
//! another never swings past it. GPUI leaves all of this out for people who want less motion.

use gpui_kit::{
    Animation, AnimationExt as _, Div, Easing, ElementId, Hsla, IntoElement, ParentElement as _, SpringAnimation, SpringConfig,
    Styled, TimedTransformation, Transformation, div, px, svg,
};
use std::time::{Duration, Instant};

/// How long something takes to come.
const COMES: f32 = 200.0;
/// How much later each line of a list begins, and how many of them do so before the rest comes with the last one.
const LATER: f32 = 30.0;
const MOST: usize = 9;
/// From how far below it comes.
const BELOW: f32 = 8.0;
/// There after a third of a second, without swinging.
const SPRING: SpringConfig = SpringConfig::new(900.0, 60.0, 1.0);

fn settles(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(4)
}

/// How far the nth of several is, when `t` of the time for it has passed.
fn after(nth: usize, t: f32) -> f32 {
    let wait = nth.min(MOST) as f32 * LATER;
    settles(((t * (wait + COMES) - wait) / COMES).clamp(0.0, 1.0))
}

/// Comes from a little below, once for as long as it is drawn. The nth of several comes after those before it.
pub fn come<E: Styled + IntoElement + 'static>(element: E, id: impl Into<ElementId>, nth: usize) -> impl IntoElement {
    let time = Duration::from_millis((nth.min(MOST) as f32 * LATER + COMES) as u64);
    let come = Animation::new(time).with_easing(move |t| after(nth, t));
    element.relative().with_animation(id, come, |element, t| element.opacity(t).top(px((1.0 - t) * BELOW)))
}

/// The same from above, for what lies in front.
pub fn drop_in<E: Styled + IntoElement + 'static>(element: E, id: impl Into<ElementId>) -> impl IntoElement {
    let come = Animation::new(Duration::from_millis(220)).with_easing(settles);
    element.relative().with_animation(id, come, |element, t| element.top(px((t - 1.0) * 12.0)))
}

pub fn fade<E: Styled + IntoElement + 'static>(element: E, id: impl Into<ElementId>) -> impl IntoElement {
    let come = Animation::new(Duration::from_millis(160)).with_easing(settles);
    element.with_animation(id, come, |element, t| element.opacity(t))
}

/// Follows a number wherever it goes, from where it is right now.
pub fn follow<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    to: f32,
    from: Option<f32>,
    draw: impl FnOnce(E, f32) -> E + 'static,
) -> impl IntoElement {
    let spring = SpringAnimation::new(SPRING).to(to);
    element.with_spring(id, from.into_iter().fold(spring, SpringAnimation::from), draw)
}

/// For the lines of a long list, which are drawn anew when one scrolls: only what is new comes, and the rest is there.
pub fn come_if<E: Styled + IntoElement + 'static>(element: E, id: impl Into<ElementId>, new: bool) -> impl IntoElement {
    let from = new.then_some(0.0);
    follow(element.relative(), id, 1.0, from, |element, t| element.opacity(t.min(1.0)).top(px((1.0 - t) * BELOW)))
}

/// Whether something is so new that it still has to come.
pub fn is_new(since: Instant) -> bool {
    since.elapsed() < Duration::from_millis(400)
}

pub const BEAD: &str = "icons/kinwire-bead.svg";
pub const CORE: &str = "icons/kinwire-core.svg";

/// Something goes on: two arcs go around a core that breathes. The window moves it without drawing anything else again.
pub fn works(size: f32, color: Hsla) -> Div {
    let turn = TimedTransformation::rotation(Duration::from_millis(1500), Transformation::default());
    let turn = turn.with_easing(Easing::EaseInOut).with_max_fps(40.0);
    let small = Transformation::scale(gpui_kit::size(0.55, 0.55)).with_alpha(0.35);
    let breathe = TimedTransformation::new(Duration::from_millis(1500)).from(small).to(Transformation::default());
    let breathe = breathe.alternate().with_easing(Easing::EaseInOut).with_max_fps(40.0);
    let layer = |path: &'static str, moves| {
        svg().path(path).absolute().inset_0().size(px(size)).text_color(color).with_timed_transformation(moves)
    };
    div().relative().flex_none().size(px(size)).child(layer(CORE, breathe)).child(layer(BEAD, turn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_comes_a_little_later_and_all_arrive() {
        let at = |nth: usize, ms: f32| after(nth, ms / (nth.min(MOST) as f32 * LATER + COMES));
        assert_eq!((at(0, 0.0), at(0, 200.0)), (0.0, 1.0));
        assert!(at(0, 60.0) > at(1, 60.0) && at(1, 60.0) > at(2, 60.0));
        assert_eq!(at(2, 60.0), 0.0);
        // However long the list is, it is there after half a second.
        assert_eq!((at(500, 470.0), at(500, 270.0)), (1.0, 0.0));
    }
}
