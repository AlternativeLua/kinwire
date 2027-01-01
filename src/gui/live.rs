//! What is said in a session that another program runs, here or on another computer of the person. It is read along as it is
//! written down, and what the person writes to it goes there as a message.

use super::parts;
use super::{Place, Shell};
use crate::tui::{Act, Event};
use crate::wire::{Page, Piece};
use gpui_kit::{
    AnyElement, Context, IntoElement as _, ListAlignment, ListState, ParentElement as _, Styled as _, Window, assets::IconName,
    div, list, px,
};

pub struct Live {
    pub pieces: Vec<Piece>,
    start: u64,
    end: u64,
    loaded: bool,
    asked: bool,
    problem: String,
    list: ListState,
    /// The person wants to see the messages instead.
    pub letters: bool,
}

impl Live {
    fn new() -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(600.0));
        let (pieces, problem) = (Vec::new(), String::new());
        Self { pieces, start: 0, end: 0, loaded: false, asked: false, problem, list, letters: false }
    }

    fn add(&mut self, back: bool, page: Page) {
        let (before, new) = (self.pieces.len(), page.pieces.len());
        self.problem.clear();
        if !self.loaded || !back && page.start != self.end {
            // It is another conversation now, such as after /clear.
            (self.pieces, self.start, self.end, self.loaded) = (page.pieces, page.start, page.end, true);
            return self.list.reset(self.pieces.len());
        }
        match back {
            true => {
                self.start = page.start;
                self.pieces.splice(0..0, page.pieces);
                self.list.splice(0..0, new);
            }
            false => {
                self.end = page.end;
                self.pieces.extend(page.pieces);
                self.list.splice(before..before, new);
            }
        }
    }
}

impl Shell {
    /// Whether what is said there can be shown, and the person did not choose its messages.
    pub(super) fn shows_live(&self, address: &str) -> bool {
        self.brain.readable(address) && !self.live.get(address).is_some_and(|l| l.letters)
    }

    /// Asks for what is new where the person looks, or for more from before once they are at the top.
    pub(super) fn follow_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        self.on_each_side(|this| wanted.extend(if let Place::Agent(to) = &this.place { Some(to.clone()) } else { None }));
        for address in wanted.into_iter().filter(|a| self.shows_live(a)).collect::<Vec<_>>() {
            let live = self.live.entry(address.clone()).or_insert_with(Live::new);
            if std::mem::replace(&mut live.asked, true) {
                continue;
            }
            let back = !live.loaded || live.start > 0 && live.list.logical_scroll_top().item_ix < 4;
            let at = live.loaded.then_some(if back { live.start } else { live.end });
            self.perform(vec![Act::Session { address, at, back }], window, cx);
        }
    }

    /// Whether this was a part of such a session.
    pub(super) fn live_came(&mut self, event: &mut Event, cx: &mut Context<Self>) -> bool {
        let Event::Answer(_, inner) = event else { return false };
        let Event::Page { address, back, page } = &mut **inner else { return false };
        // The same session can also be open to be read from its beginning.
        if self.brain.session.as_ref().is_some_and(|r| r.address == *address) && self.is_reading() {
            return false;
        }
        let Some(live) = self.live.get_mut(address) else { return false };
        live.asked = false;
        match std::mem::replace(page, Ok(Page::default())) {
            Ok(page) => {
                let new = !live.loaded || !page.pieces.is_empty();
                live.add(*back, page);
                if new {
                    cx.notify();
                }
            }
            Err(problem) => live.problem = problem,
        }
        true
    }

    pub(super) fn live_lines(&self, address: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(live) = self.live.get(address).filter(|l| l.loaded || !l.problem.is_empty()) else {
            return parts::empty(IconName::BookOpen, "Opening…", None).into_any_element();
        };
        if !live.problem.is_empty() && live.pieces.is_empty() {
            return parts::empty(IconName::BookOpen, super::pages::sentence(&live.problem), None).into_any_element();
        }
        if live.pieces.is_empty() {
            return parts::empty(IconName::BookOpen, "Nothing has been said in this session yet", None).into_any_element();
        }
        let (this, address) = (cx.weak_entity(), address.to_string());
        let lines = list(live.list.clone(), move |n, _, cx| {
            let line =
                this.read_with(cx, |this, _| Some(super::reader::piece(n, this.live.get(&address)?.pieces.get(n)?, false)));
            let line = line.ok().flatten().unwrap_or_else(|| div().into_any_element());
            super::chat_view::column(div().child(line)).into_any_element()
        });
        lines.flex_1().min_h_0().w_full().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_in_parts_is_one_conversation() {
        let page = |start: u64, end: u64, words: &[&str]| Page {
            start,
            end,
            pieces: words.iter().map(|w| Piece { who: "claude".into(), text: w.to_string() }).collect(),
        };
        let mut live = Live::new();
        live.add(true, page(50, 90, &["c", "d"]));
        live.add(false, page(90, 99, &["e"]));
        live.add(true, page(0, 50, &["a", "b"]));
        live.add(false, page(99, 99, &[]));
        let words = |live: &Live| live.pieces.iter().map(|p| p.text.as_str()).collect::<String>();
        assert_eq!((words(&live).as_str(), live.start, live.end, live.list.item_count()), ("abcde", 0, 99, 5));
        // After /clear it begins anew.
        live.add(false, page(0, 10, &["x"]));
        assert_eq!((words(&live).as_str(), live.list.item_count()), ("x", 1));
    }
}
