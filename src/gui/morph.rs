//! Icons that turn into each other: the lines of the one move to where those of the other are.

use super::{Icons, motion};
use gpui_kit::{
    AssetSource as _, Div, Hsla, IntoElement, ParentElement as _, PathBuilder, PathStyle, SharedString, StrokeOptions,
    Styled as _, assets::IconName, canvas, component::Icon, div, point, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use usvg::tiny_skia_path::{PathSegment, Point, Transform};

/// The icons are drawn on a ground of this size, with lines of this width.
const GROUND: f32 = 24.0;
const WIDTH: f32 = 2.0;
/// How many points a line has here, whatever it looked like.
const POINTS: usize = 40;

type Line = Vec<[f32; 2]>;
type Lines = Rc<Vec<Line>>;

/// What an icon was before, and how often it has changed.
#[derive(Clone)]
struct Was {
    now: SharedString,
    before: Option<SharedString>,
    times: usize,
}

thread_local! {
    static KNOWN: RefCell<HashMap<SharedString, Lines>> = RefCell::default();
    static WAS: RefCell<HashMap<SharedString, Was>> = RefCell::default();
}

fn far(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The same line as so many points, each as far from the next.
fn even(line: &[[f32; 2]]) -> Line {
    let all: f32 = line.windows(2).map(|w| far(w[0], w[1])).sum();
    if line.len() < 2 || all <= 0.0 {
        return vec![line.first().copied().unwrap_or([GROUND / 2.0; 2]); POINTS];
    }
    let (mut out, mut at, mut gone) = (Vec::with_capacity(POINTS), 0, 0.0);
    for n in 0..POINTS {
        let wanted = all * n as f32 / (POINTS - 1) as f32;
        while at + 2 < line.len() && gone + far(line[at], line[at + 1]) < wanted {
            gone += far(line[at], line[at + 1]);
            at += 1;
        }
        let (a, b) = (line[at], line[at + 1]);
        let part = ((wanted - gone) / far(a, b).max(f32::EPSILON)).clamp(0.0, 1.0);
        out.push([a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part]);
    }
    out
}

fn add(node: &usvg::Node, lines: &mut Vec<Line>) {
    match node {
        usvg::Node::Group(group) => group.children().iter().for_each(|n| add(n, lines)),
        usvg::Node::Path(path) => {
            let place: Transform = path.abs_transform();
            let mut line: Line = Vec::new();
            let mut done = |line: &mut Line| {
                if line.len() > 1 {
                    lines.push(even(line));
                }
                line.clear();
            };
            let mut last = Point::zero();
            for segment in path.data().segments() {
                let go = |line: &mut Line, mut to: Point| {
                    place.map_point(&mut to);
                    line.push([to.x, to.y]);
                };
                let bend = |line: &mut Line, at: &dyn Fn(f32, f32) -> Point| {
                    (1..=12).for_each(|n| go(line, at(n as f32 / 12.0, 1.0 - n as f32 / 12.0)));
                };
                match segment {
                    PathSegment::MoveTo(to) => {
                        done(&mut line);
                        bend(&mut line, &|_, _| to);
                        line.truncate(1);
                        last = to;
                    }
                    PathSegment::LineTo(to) => {
                        bend(&mut line, &|t, u| Point::from_xy(last.x * u + to.x * t, last.y * u + to.y * t));
                        last = to;
                    }
                    PathSegment::QuadTo(a, to) => {
                        let at = |p: f32, a: f32, q: f32, t: f32, u: f32| p * u * u + 2.0 * a * u * t + q * t * t;
                        bend(&mut line, &|t, u| Point::from_xy(at(last.x, a.x, to.x, t, u), at(last.y, a.y, to.y, t, u)));
                        last = to;
                    }
                    PathSegment::CubicTo(a, b, to) => {
                        let at = |p: f32, a: f32, b: f32, q: f32, t: f32, u: f32| {
                            p * u * u * u + 3.0 * a * u * u * t + 3.0 * b * u * t * t + q * t * t * t
                        };
                        let (x, y) = ((last.x, a.x, b.x, to.x), (last.y, a.y, b.y, to.y));
                        bend(&mut line, &|t, u| Point::from_xy(at(x.0, x.1, x.2, x.3, t, u), at(y.0, y.1, y.2, y.3, t, u)));
                        last = to;
                    }
                    PathSegment::Close => line.extend(line.first().copied()),
                }
            }
            done(&mut line);
        }
        _ => {}
    }
}

fn lines_of(path: &SharedString) -> Lines {
    if let Some(known) = KNOWN.with_borrow(|k| k.get(path).cloned()) {
        return known;
    }
    let mut lines = Vec::new();
    if let Ok(Some(data)) = Icons.load(path)
        && let Ok(tree) = usvg::Tree::from_data(&data, &usvg::Options::default())
    {
        tree.root().children().iter().for_each(|n| add(n, &mut lines));
    }
    let lines = Rc::new(lines);
    KNOWN.with_borrow_mut(|k| k.insert(path.clone(), lines.clone()));
    lines
}

/// The same line begun elsewhere or drawn the other way, whichever has the shortest way to the other one.
fn nearest(line: &Line, to: &Line) -> Line {
    let closed = far(line[0], line[POINTS - 1]) < 0.1;
    let way = |l: &Line| l.iter().zip(to).map(|(a, b)| far(*a, *b)).sum::<f32>();
    let steps = if closed { POINTS - 1 } else { 1 };
    let turned = (0..steps).flat_map(|by| {
        let mut one = line.clone();
        if closed {
            one.pop();
            one.rotate_left(by);
            one.push(one[0]);
        }
        let other = one.iter().rev().copied().collect();
        [one, other]
    });
    turned.min_by(|a: &Line, b: &Line| way(a).total_cmp(&way(b))).unwrap_or_else(|| line.clone())
}

/// How it looks on the way. Where one icon has more lines than the other, several of them come from or go to the same one.
fn between(from: &[Line], to: &[Line], t: f32) -> Vec<Line> {
    if from.is_empty() || to.is_empty() {
        return to.to_vec();
    }
    let pairs = (0..from.len().max(to.len())).map(|n| (&from[n % from.len()], &to[n % to.len()]));
    let mixed = pairs.map(|(a, b)| {
        let a = nearest(a, b);
        a.iter().zip(b).map(|(a, b)| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]).collect()
    });
    mixed.collect()
}

fn draw(lines: Vec<Line>, size: f32, color: Hsla) -> impl IntoElement {
    let paint = move |bounds: gpui_kit::Bounds<gpui_kit::Pixels>, _: (), window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
        let scale = size / GROUND;
        let round = StrokeOptions {
            line_width: WIDTH * scale,
            line_cap: gpui_kit::LineCap::Round,
            line_join: gpui_kit::LineJoin::Round,
            ..StrokeOptions::default()
        };
        for line in &lines {
            let mut path = PathBuilder::stroke(px(WIDTH * scale)).with_style(PathStyle::Stroke(round));
            for (n, [x, y]) in line.iter().enumerate() {
                let at = bounds.origin + point(px(x * scale), px(y * scale));
                if n == 0 { path.move_to(at) } else { path.line_to(at) }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    };
    canvas(|_, _, _| (), paint).size(px(size))
}

/// An icon that changes into the next one by itself. `name` stays the same for as long as it is the same place.
pub fn morph(name: impl Into<SharedString>, icon: IconName, size: f32, color: Hsla) -> impl IntoElement {
    let (name, path): (SharedString, SharedString) = (name.into(), icon.path());
    let was = WAS.with_borrow_mut(|all| {
        // One for each place there ever was would add up over a long day.
        if all.len() > 500 {
            all.clear();
        }
        let was = all.entry(name.clone()).or_insert_with(|| Was { now: path.clone(), before: None, times: 0 });
        if was.now != path {
            was.before = Some(std::mem::replace(&mut was.now, path));
            was.times += 1;
        }
        was.clone()
    });
    let whole = move |place: Div| place.child(Icon::new(icon).size(px(size)).text_color(color));
    let place = div().flex().flex_none().size(px(size));
    let from = was.before.as_ref().map(|_| 0.0);
    let id = SharedString::from(format!("morph-{name}-{}", was.times));
    motion::follow(place, id, 1.0, from, move |place, t| match was.before {
        Some(before) if t < 0.995 => place.child(draw(between(&lines_of(&before), &lines_of(&was.now), t), size, color)),
        _ => whole(place),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_becomes_the_other_one() {
        let lines = |icon: IconName| lines_of(&icon.path());
        let (send, stop, more) = (lines(IconName::ArrowUp), lines(IconName::Square), lines(IconName::Ellipsis));
        assert!(send.len() == 2 && stop.len() == 1 && more.len() == 3);
        for (a, b) in [(&send, &stop), (&stop, &send), (&more, &stop), (&send, &more)] {
            let (first, last) = (between(a, b, 0.0), between(a, b, 1.0));
            // Every line of both is there at its end, and nothing leaves the ground of the icon on the way.
            assert!(a.iter().all(|l| first.iter().any(|f| f.iter().all(|p| l.iter().any(|q| far(*p, *q) < 0.01)))));
            assert!(b.iter().all(|l| last.iter().any(|f| f.iter().zip(l).all(|(p, q)| far(*p, *q) < 0.01))));
            let half = between(a, b, 0.5);
            assert!(half.iter().flatten().flatten().all(|v| (0.0..=GROUND).contains(v)));
        }
    }

    #[test]
    fn points_are_as_far_apart_as_the_next() {
        let line = even(&[[0.0, 0.0], [10.0, 0.0], [10.0, 29.0]]);
        assert_eq!((line.len(), line[0], line[POINTS - 1]), (POINTS, [0.0, 0.0], [10.0, 29.0]));
        assert!(line.windows(2).all(|w| far(w[0], w[1]) < 1.01));
        assert_eq!(even(&[[3.0, 3.0]]), vec![[3.0, 3.0]; POINTS]);
    }
}
