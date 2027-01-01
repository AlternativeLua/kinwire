//! Writing with agents that this window has not opened itself, and with the people at other computers: a conversation like any
//! other, made of the messages that Kinwire carries.

use super::parts::{self, Mark};
use super::{Place, Shell, motion, theme};
use crate::node::{Letter, Overview, held_until};
use crate::tui::view;
use crate::tui::{Act, Event};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, assets::IconName, div, prelude::FluentBuilder as _, px,
};
use std::collections::{HashMap, HashSet};

/// The overview only has the beginning of long ones, cut at about this.
const CUT: usize = 280;

/// Messages in full, as far as someone looked at them.
#[derive(Default)]
pub struct Letters {
    whole: HashMap<i64, Letter>,
    asked: HashSet<i64>,
    /// On its way, with the number it was sent under. It comes back to where it was written if it cannot go.
    pub sending: Option<(u64, String, super::talk::Words)>,
}

/// Who is at the other end, for a message that the person wrote or got.
fn other(d: &Overview, l: &Letter) -> Option<String> {
    let wrote = l.from == format!("human@{}", d.device) || l.human.is_some() && !l.incoming;
    let end = if l.to_human { &l.from } else { &l.to };
    // Where an answer goes, which nothing has once that computer is no longer paired.
    (l.to_human || wrote).then(|| if l.answer_to.is_empty() { end.clone() } else { l.answer_to.clone() })
}

impl Shell {
    fn letters_with(&self, address: &str) -> Vec<&Letter> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        d.letters.iter().filter(|l| other(d, l).as_deref() == Some(address)).collect()
    }

    pub(super) fn unread_from(&self) -> Vec<String> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        // The background program says that they were read only with its next word.
        let new = |l: &&Letter| l.to_human && l.read_at == 0 && !self.letters.whole.contains_key(&l.seq);
        d.letters.iter().filter(new).filter_map(|l| other(d, l)).collect()
    }

    pub(super) fn unread(&self, address: &str) -> usize {
        self.unread_from().iter().filter(|from| *from == address).count()
    }

    pub(super) fn go_to_agent(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let place = Place::Agent(address.into());
        self.was_seen(&place);
        self.turn_to(&place);
        self.place = place;
        self.front = None;
        self.brain.layers.clear();
        self.write_here(window, cx);
        self.read_letters(window, cx);
        self.follow_live(window, cx);
        cx.notify();
    }

    /// Asks for what is new or cut short where the person looks, which also tells the sender that it was read.
    pub(super) fn read_letters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        self.on_each_side(|this| {
            let Place::Agent(address) = &this.place else { return };
            let new = |l: &&Letter| l.to_human && l.read_at == 0 || l.text.len() >= CUT;
            wanted.extend(this.letters_with(address).into_iter().filter(new).map(|l| l.seq));
        });
        for seq in wanted {
            if self.letters.asked.insert(seq) {
                self.perform(vec![Act::Read(seq)], window, cx);
            }
        }
    }

    /// Whether this was an answer to something from here, which nobody else has to hear of.
    pub(super) fn letter_came(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Event::Answer(number, inner) = event else { return false };
        if let Event::Letter(letter) = &**inner {
            self.letters.whole.insert(letter.seq, (**letter).clone());
            self.fetch();
            cx.notify();
            return true;
        }
        if self.letters.sending.as_ref().is_some_and(|(sent, ..)| sent == number)
            && let Some((_, to, words)) = self.letters.sending.take()
            && matches!(&**inner, Event::Done(Err(_)))
        {
            // It did not go, so it is where it was written again, before whatever was begun since.
            let begun = self.chats.notes.remove(&to).unwrap_or_default();
            self.chats.notes.insert(to, super::talk::Words::joined([words, begun]));
            self.on_each_side(|this| this.chats.composer = None);
            self.write_here(window, cx);
        }
        false
    }

    pub(super) fn send_letter(&mut self, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.chats.notes.get(to).cloned().unwrap_or_default();
        if words.text.trim().is_empty() || self.letters.sending.is_some() {
            return;
        }
        self.chats.notes.remove(to);
        // An answer to what they wrote last, if that is what stands there.
        let last = self.letters_with(to).last().filter(|l| l.to_human).map(|l| l.id.clone());
        let act = Act::Say { to: Some(to.into()), reply: last, text: words.text.trim().into(), urgent: false };
        let acts = self.brain.with(|_| vec![act.clone()]);
        self.letters.sending = Some((self.brain.ticket(&act), to.into(), words));
        self.perform(acts, window, cx);
    }

    fn letter(&self, l: &Letter) -> Div {
        let mine = !l.to_human;
        let l = self.letters.whole.get(&l.seq).filter(|whole| whole.text.len() >= l.text.len()).unwrap_or(l);
        let words = Some(parts::text(("letter-words", l.seq as usize), l.text.clone()));
        let time = match view::ago(l.sent_at).as_str() {
            "now" => "Just now".to_string(),
            time => format!("{time} ago"),
        };
        // That it is new, one sees by reading it.
        let state = view::letter_state(l).filter(|_| mine);
        let foot = div().flex().items_center().gap_2().pt_1().text_size(theme::letters(12.0));
        let foot = foot.child(parts::muted(time)).children(state.map(|(sign, words)| parts::state(sign.into(), words)));
        let note = Some(l.note.clone()).filter(|n| !n.is_empty() && held_until(l).is_none());
        let bubble = div().max_w(px(600.0)).children(words);
        let bubble = match mine {
            true => bubble.rounded(theme::corner(14.0)).bg(theme::raised()).px_4().py_3(),
            false => bubble,
        };
        let line = div().flex().flex_col().py_2().child(bubble).children(note.map(parts::muted)).child(foot);
        if mine { line.items_end() } else { line }
    }

    pub(super) fn agent_page(&mut self, address: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = &self.brain.data else { return div().into_any_element() };
        let agent = d.agents.iter().find(|a| a.address == address);
        let person = address.strip_prefix("human@").and_then(|name| d.peers.iter().find(|p| p.name == name));
        let name = view::name_of(d, address);
        let (sign, state) = match (agent, person) {
            (Some(a), _) => {
                let (doing, waits) = view::busy_with(d, a);
                let word = view::state_word(&a.agent.status.state).to_string();
                (Mark::of_state(&a.agent.status.state), waits.or(doing).unwrap_or(word))
            }
            (_, Some(p)) => super::overview::computer_state(p),
            _ if address.starts_with('#') => (Mark::None, "Everyone in this project gets it".into()),
            _ => (Mark::Empty, "Not open any more, so a message waits for it".into()),
        };
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .children(agent.map(|a| parts::agent_icon(crate::providers::icon(&a.agent.program))))
            .child(div().min_w_0().truncate().child(name.clone()))
            .child(parts::state(sign, super::pages::sentence(&state)).font_weight(gpui_kit::FontWeight::NORMAL));
        let mut actions = Vec::new();
        let live = self.shows_live(address);
        if self.brain.readable(address) {
            let side = |id: &'static str, label: &'static str, about: &'static str, letters: bool, cx: &mut Context<Self>| {
                let to = address.to_string();
                let button = parts::text_button(id, label).tooltip(about);
                let button = gpui_kit::component::Selectable::selected(button, live != letters);
                let press = cx.listener(move |this, _, window: &mut Window, cx| {
                    if let Some(live) = this.live.get_mut(&to) {
                        live.letters = letters;
                    }
                    this.follow_live(window, cx);
                    this.focus_back(window, cx);
                    cx.notify();
                });
                button.on_click(press).into_any_element()
            };
            actions.push(side("live", "Session", "What is said in it, as it happens", false, cx));
            actions.push(side("letters-side", "Messages", "What you wrote to each other through Kinwire", true, cx));
        }
        if agent.is_some() {
            let row = crate::tui::Row::Agent(address.to_string());
            let more = parts::icon_button("agent-more", IconName::Ellipsis, "More about it");
            let more = more.on_click(cx.listener(move |this, _, window, cx| this.open_row(row.clone(), window, cx)));
            actions.push(more.into_any_element());
        }
        actions.extend(self.side_buttons(cx));

        let letters = self.letters_with(address);
        let nothing = letters.is_empty() && self.letters.sending.is_none();
        let lines: Vec<_> = letters
            .iter()
            .enumerate()
            .map(|(n, l)| motion::come(self.letter(l), ("letter", l.seq as usize), (n + 4).saturating_sub(letters.len())))
            .collect();
        let sending = self.letters.sending.as_ref().filter(|(_, to, _)| to == address).map(|(_, _, words)| {
            let bubble =
                div().max_w(px(600.0)).rounded(theme::corner(14.0)).bg(theme::raised()).px_4().py_3().child(words.text.clone());
            let foot = parts::state(Mark::Works, "Sending").pt_1().text_size(theme::letters(12.0));
            motion::come(div().flex().flex_col().items_end().py_2().child(bubble).child(foot), "sending", 0)
        });
        let hint = match address.starts_with('#') {
            true => format!("Write to everyone in {address}"),
            false => format!("Write to {name}. It is delivered through Kinwire, wherever they are."),
        };
        let list = div()
            .id("letters")
            .flex()
            .flex_col_reverse()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_2()
            .child(super::chat_view::column(div().children(lines).children(sending)));
        let writing = self.composer(cx);
        // What was just written stays in sight until it stands in the session itself.
        let under = live.then(|| {
            let recent = |l: &&&Letter| crate::wire::now() - l.sent_at < 10 * 60_000 && (l.to_human || l.read_at == 0);
            let recent: Vec<Div> = letters.iter().filter(recent).map(|l| self.letter(l)).collect();
            let some = !recent.is_empty();
            let place = div().id("just-written").max_h(px(200.0)).overflow_y_scroll().children(recent);
            super::chat_view::column(div().child(place)).when(!some, |place| place.hidden())
        });
        div()
            .id("agent-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(parts::header(title, actions))
            .child(match nothing {
                _ if live => self.live_lines(address, cx),
                true => parts::empty(IconName::MessageCircle, hint, None).into_any_element(),
                false => list.into_any_element(),
            })
            .children(under)
            .child(super::chat_view::column(div().pb_4().child(writing)))
            .test_support()
            .into_any_element()
    }
}
