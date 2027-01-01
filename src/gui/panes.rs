//! Two places side by side. Everything else only knows the one the person is in. The other one waits here, and trades places
//! with it when the person goes there, and for a moment also to be drawn.

use super::chat::{Composer, Shown};
use super::suggest::Suggest;
use super::{Place, Shell, parts};
use gpui_kit::{Context, Window};

/// Less than this is too narrow to read or write in.
const LEAST: f32 = 360.0;

pub struct Beside {
    pub place: Place,
    composer: Option<Composer>,
    shown: Shown,
    suggest: Option<Suggest>,
    changes: bool,
    all_changes: bool,
    shows_pull: bool,
}

impl Beside {
    fn new(place: Place) -> Self {
        Self {
            place,
            composer: None,
            shown: Shown::default(),
            suggest: None,
            changes: false,
            all_changes: false,
            shows_pull: false,
        }
    }
}

impl Shell {
    pub(super) fn trade(&mut self) {
        let Some(other) = &mut self.beside else { return };
        std::mem::swap(&mut self.place, &mut other.place);
        std::mem::swap(&mut self.chats.composer, &mut other.composer);
        std::mem::swap(&mut self.chats.shown, &mut other.shown);
        std::mem::swap(&mut self.chats.suggest, &mut other.suggest);
        std::mem::swap(&mut self.chats.changes, &mut other.changes);
        std::mem::swap(&mut self.chats.all_changes, &mut other.all_changes);
        std::mem::swap(&mut self.chats.shows_pull, &mut other.shows_pull);
        self.left = !self.left;
    }

    /// Does something as if the person was on that side.
    pub(super) fn on_side<R>(&mut self, left: bool, what: impl FnOnce(&mut Self) -> R) -> R {
        let away = self.beside.is_some() && self.left != left;
        if away {
            self.trade();
        }
        let done = what(self);
        if away {
            self.trade();
        }
        done
    }

    /// The same on each side there is.
    pub(super) fn on_each_side(&mut self, mut what: impl FnMut(&mut Self)) {
        what(self);
        if self.beside.is_some() {
            self.on_side(!self.left, what);
        }
    }

    pub(super) fn go_to_side(&mut self, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.beside.is_some() && self.left != left {
            self.trade();
            self.focus_back(window, cx);
            cx.notify();
        }
    }

    /// Whether this is in sight, on either side.
    pub(super) fn shows(&self, place: &Place) -> bool {
        self.place == *place || self.beside.as_ref().is_some_and(|b| b.place == *place)
    }

    /// Goes to the other side if this is open there already, as nothing can be open twice.
    pub(super) fn turn_to(&mut self, place: &Place) {
        if self.place != *place && self.shows(place) {
            self.trade();
        }
    }

    /// Goes on beside what is open, on the other side of it.
    pub(super) fn go_beside(&mut self) {
        match self.beside {
            Some(_) => self.trade(),
            None => {
                // What is open trades places with an empty side, and so stays where it is.
                (self.beside, self.left) = (Some(Beside::new(Place::New)), true);
                self.trade();
            }
        }
    }

    pub(super) fn open_beside(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows(&Place::Talk(id.into())) {
            self.go_beside();
        }
        self.go_to_talk(id, window, cx);
    }

    /// Opens a second side, with the conversation used last that is not in sight, or closes the one the person is in.
    pub(super) fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.beside.is_some() {
            return self.close_side(window, cx);
        }
        let other = self.chats.talks.iter().filter(|t| !t.thread.settled && !self.shows(&Place::Talk(t.thread.id.clone())));
        let other = other.max_by_key(|t| t.thread.used).map(|t| t.thread.id.clone());
        match other {
            Some(id) => self.open_beside(&id, window, cx),
            None if self.place != Place::New => {
                self.go_beside();
                self.new_session(window, cx);
            }
            None => self.say(false, "There is no other session yet".into()),
        }
        cx.notify();
    }

    pub(super) fn close_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trade();
        self.beside = None;
        self.left = true;
        self.focus_back(window, cx);
        cx.notify();
    }

    /// After something is gone for good, nothing may show it any more. Returns whether the person was in it.
    pub(super) fn leave(&mut self, place: &Place, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.beside.as_ref().is_some_and(|b| b.place == *place) {
            (self.beside, self.left) = (None, true);
        }
        let there = self.place == *place;
        if there && self.beside.is_some() {
            self.close_side(window, cx);
            return false;
        }
        there
    }

    /// How wide one side is, and whether both fit.
    pub(super) fn wide(&self, window: &Window) -> (f32, bool) {
        let all = f32::from(window.viewport_size().width) - parts::side();
        match self.beside.is_some() && all / 2.0 >= LEAST {
            true => (all / 2.0, true),
            false => (all, false),
        }
    }
}
