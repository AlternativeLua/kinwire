//! What the person is told of while they look at something else: in the window, in its list behind the bell, and through the
//! system while they are in another program.

use super::parts::{self, Mark};
use super::theme::Tone;
use super::{Place, SIDE_EDGE, Shell, motion, theme};
use crate::tui::view;
use crate::wire::now;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, SystemNotification, TestSupportExt as _, Window, assets::IconName,
    component::StyledExt as _, deferred, div, prelude::FluentBuilder as _, px,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const MOST: usize = 60;
/// For how long a new one stands at the corner.
const SHOWN_MS: i64 = 6000;
/// How many of them at once.
const AT_ONCE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A session waits for an answer.
    Needs,
    /// A session is done, or went wrong.
    Done,
    /// Another person or agent wrote.
    Letter,
    /// What computers do for each other.
    Work,
}

/// What the person wants to be told of.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tells {
    pub needs: bool,
    pub done: bool,
    pub letters: bool,
    pub work: bool,
    /// Also through the system, while they are in another program.
    pub system: bool,
}

impl Default for Tells {
    fn default() -> Self {
        Self { needs: true, done: true, letters: true, work: true, system: true }
    }
}

impl Tells {
    fn has(self, kind: Kind) -> bool {
        match kind {
            Kind::Needs => self.needs,
            Kind::Done => self.done,
            Kind::Letter => self.letters,
            Kind::Work => self.work,
        }
    }
}

pub struct Notice {
    id: usize,
    kind: Kind,
    title: String,
    body: String,
    at: i64,
    place: Option<Place>,
    bad: bool,
    read: bool,
}

#[derive(Default)]
pub struct Notices {
    all: Vec<Notice>,
    next: usize,
    pub open: bool,
    /// What was known when it was looked at last: the newest message, and how each task stood.
    letters: Option<i64>,
    jobs: Option<HashMap<String, String>>,
    /// When that was first looked at, as what was over before is no news.
    since: i64,
}

impl Notices {
    fn unread(&self) -> usize {
        self.all.iter().filter(|n| !n.read).count()
    }

    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        let all: Vec<_> = self.all.iter().map(|n| format!("{}: {}", n.title, n.body)).collect();
        format!("{} new of {all:?}", self.unread())
    }
}

/// Only a program in a bundle has notices of its own. Without one, a small program of the system says it.
fn through_system(tag: String, title: &str, body: &str, cx: &mut App) {
    let bundled = std::env::current_exe().is_ok_and(|p| p.parent().is_some_and(|f| f.ends_with("Contents/MacOS")));
    if bundled {
        return cx.show_system_notification(SystemNotification {
            tag: tag.into(),
            title: title.to_string().into(),
            body: body.to_string().into(),
            actions: Vec::new(),
        });
    }
    let mut command = match cfg!(target_os = "macos") {
        true => {
            // The words are passed beside the script, so that nothing in them is taken for a part of it.
            let script = ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];
            let mut command = std::process::Command::new("/usr/bin/osascript");
            command.args(script.iter().flat_map(|line| ["-e", line]));
            command
        }
        false => {
            let mut command = std::process::Command::new("notify-send");
            command.args(["--app-name", "Kinwire", "--"]);
            command
        }
    };
    command.args([title, body]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    command.stderr(std::process::Stdio::null());
    cx.background_executor().spawn(async move { drop(command.status()) }).detach();
}

impl Shell {
    fn is_hushed(&self, place: Option<&Place>) -> bool {
        let folder = match place {
            Some(Place::Talk(id)) => self.chats.talk(id).map(|t| t.thread.folder.clone()),
            _ => None,
        };
        let room = folder.and_then(|f| self.room_of(&f));
        room.is_some_and(|room| self.chats.rooms.get(&room).is_some_and(|r| r.hushed))
    }

    pub(super) fn tell_person(&mut self, kind: Kind, title: &str, body: &str, place: Option<Place>, cx: &mut Context<Self>) {
        self.tell_person_of(kind, title, body, place, false, cx);
    }

    pub(super) fn tell_person_of(
        &mut self,
        kind: Kind,
        title: &str,
        body: &str,
        place: Option<Place>,
        bad: bool,
        cx: &mut Context<Self>,
    ) {
        let away = cx.active_window().is_none();
        let sees = !away && place.as_ref().is_some_and(|p| self.shows(p));
        if sees || !self.look.tells.has(kind) || self.is_hushed(place.as_ref()) {
            return;
        }
        let body = body.lines().next().unwrap_or_default().trim().to_string();
        if away && self.look.tells.system && self.link.is_some() {
            let tag = if let Some(Place::Talk(id)) = &place { id.clone() } else { String::new() };
            through_system(tag, title, &body, cx);
        }
        let notices = &mut self.notices;
        // One for each place, as only the last thing said about it still counts.
        notices.all.retain(|n| n.place.is_none() || n.place != place);
        notices.next += 1;
        let notice = Notice { id: notices.next, kind, title: title.into(), body, at: now(), place, bad, read: false };
        notices.all.insert(0, notice);
        notices.all.truncate(MOST);
        cx.notify();
    }

    /// Whatever is about this place is known by now.
    pub(super) fn was_seen(&mut self, place: &Place) {
        for notice in self.notices.all.iter_mut().filter(|n| n.place.as_ref() == Some(place)) {
            notice.read = true;
        }
    }

    /// Looks for messages that came, and for tasks that stand otherwise than before.
    pub(super) fn notice_news(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.brain.data else { return };
        let newest = d.letters.iter().filter(|l| l.to_human).map(|l| l.seq).max().unwrap_or(0);
        let known = self.notices.letters.replace(newest);
        let mut news = Vec::new();
        if let Some(known) = known {
            for l in d.letters.iter().filter(|l| l.to_human && l.seq > known && l.read_at == 0) {
                let from = if l.answer_to.is_empty() { &l.from } else { &l.answer_to };
                news.push((Kind::Letter, view::name_of(d, from), l.text.clone(), Some(Place::Agent(from.clone())), false));
            }
        }
        let jobs: HashMap<String, String> = d.jobs.iter().filter(|j| !j.here).map(|j| (j.id.clone(), j.state.clone())).collect();
        let since = self.notices.since;
        let Some(before) = self.notices.jobs.replace(jobs) else {
            self.notices.since = now();
            return;
        };
        {
            for job in
                d.jobs.iter().filter(|j| !j.here && j.is_over() && before.get(&j.id).map_or(j.at >= since, |s| *s != j.state))
            {
                let (word, bad) = match job.state.as_str() {
                    "done" => ("is done", false),
                    "failed" => ("did not manage it", true),
                    _ => ("does not take it", true),
                };
                let what = super::talk::title_of(&job.text);
                let body = if job.note.is_empty() { what } else { format!("{what}: {}", job.note) };
                let place = Some(job.agent.clone()).filter(|a| d.agents.iter().any(|s| s.address == *a)).map(Place::Agent);
                news.push((Kind::Work, format!("{} {word}", job.to), body, place, bad));
            }
        }
        for (kind, title, body, place, bad) in news {
            self.tell_person_of(kind, &title, &body, place, bad, cx);
        }
    }

    fn open_notice(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.notices.open = false;
        let Some(notice) = self.notices.all.iter_mut().find(|n| n.id == id) else { return };
        notice.read = true;
        match notice.place.clone() {
            Some(Place::Talk(id)) if self.chats.talk(&id).is_some() => self.go_to_talk(&id, window, cx),
            Some(Place::Agent(to)) => self.go_to_agent(&to, window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn notice_row(&self, n: &Notice, card: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = n.id;
        let sign = match n.kind {
            _ if n.bad => Mark::Bad,
            Kind::Needs => Mark::Waits,
            Kind::Done => Mark::Good,
            Kind::Letter => Mark::Full,
            Kind::Work => Mark::Works,
        };
        // Nothing turns here: it is about a moment that is over.
        let sign = match n.kind {
            Kind::Work if !n.bad => parts::lead(super::layers::small_icon(IconName::HandHelping)),
            _ => parts::lead(parts::mark(sign)),
        };
        let words = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(div().truncate().when(!n.read, |title| title.font_medium()).child(n.title.clone()))
            .child(parts::muted(n.body.clone()).text_size(theme::letters(12.0)).line_height(theme::letters(17.0)).truncate());
        let time = (!card).then(|| parts::muted(view::ago(n.at)).flex_none().text_size(theme::letters(12.0)));
        let name = if card { format!("new-notice-{id}") } else { format!("notice-{id}") };
        parts::row(SharedString::from(name), false)
            .aria_label(n.title.clone())
            .mx_0()
            .items_start()
            .py(px(6.0))
            .child(sign.h(px(20.0)))
            .child(words)
            .children(time)
            .on_click(cx.listener(move |this, _, window, cx| this.open_notice(id, window, cx)))
            .test_support()
            .into_any_element()
    }

    /// The bell at the top of the sidebar, and the list below it once it is open.
    pub(super) fn bell(&self, cx: &mut Context<Self>) -> AnyElement {
        let (unread, open) = (self.notices.unread(), self.notices.open);
        let icon = if open { IconName::X } else { IconName::Bell };
        let button = parts::morph_button("bell", icon, if open { "Close" } else { "Notifications" });
        let button = button.on_click(cx.listener(|this, _, _, cx| {
            this.notices.open = !this.notices.open;
            if !this.notices.open {
                this.notices.all.iter_mut().for_each(|n| n.read = true);
            }
            cx.notify();
        }));
        let dot = (unread > 0 && !open).then(|| {
            let dot = div().size(px(7.0)).rounded_full().bg(theme::sign(Tone::Works));
            div().absolute().top(px(3.0)).right(px(3.0)).child(motion::come(dot, "bell-dot", 0))
        });
        let list = open.then(|| {
            let rows: Vec<_> = self.notices.all.iter().map(|n| self.notice_row(n, false, cx)).collect();
            let some = !rows.is_empty();
            let clear = parts::text_button("clear-notices", "Clear").on_click(cx.listener(|this, _, _, cx| {
                this.notices.all.clear();
                this.notices.open = false;
                cx.notify();
            }));
            let head = div().flex().flex_none().items_center().justify_between().min_h(px(28.0)).pl_2().pb_1();
            let head = head.child(div().font_medium().child("Notifications")).when(some, |head| head.child(clear));
            let pane = div()
                .id("notices")
                .occlude()
                .w(px(340.0))
                .max_h(px(460.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .p_2()
                .rounded(theme::corner(12.0))
                .bg(theme::floating())
                .shadow(theme::shadow())
                .child(head)
                .when(!some, |pane| pane.child(parts::muted("Nothing new").px_2().pb_1()))
                .children(rows);
            let left = if parts::side_shown() { -(parts::SIDEBAR - 2.0 * SIDE_EDGE - 24.0) } else { 0.0 };
            let place = div().absolute().top(px(30.0)).left(px(left));
            deferred(place.child(motion::come(pane, "notices-come", 0))).with_priority(2)
        });
        div().relative().child(button).children(dot).children(list).into_any_element()
    }

    /// Those that came just now, at the corner, for a few seconds.
    pub(super) fn new_notices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let fresh = |n: &&Notice| !n.read && now() - n.at < SHOWN_MS;
        let cards: Vec<_> = self.notices.all.iter().filter(fresh).take(AT_ONCE).collect();
        if cards.is_empty() || self.notices.open {
            return None;
        }
        let cards = cards.into_iter().map(|n| {
            let card = div()
                .w(px(320.0))
                .p_1()
                .rounded(theme::corner(12.0))
                .bg(theme::floating())
                .shadow(theme::shadow())
                .child(self.notice_row(n, true, cx));
            motion::come(card, ("notice-comes", n.id), 0)
        });
        let cards: Vec<_> = cards.collect();
        let place = div().absolute().top(px(parts::HEADER)).right(px(16.0)).flex().flex_col().gap_1();
        Some(place.children(cards).into_any_element())
    }

    /// Whether something stands at the corner that has to go soon.
    pub(super) fn has_new_notices(&self) -> bool {
        self.notices.all.iter().any(|n| !n.read && now() - n.at < SHOWN_MS + 1000)
    }
}
