//! What lies in front of the page: the dialogs of the overview, with real buttons and fields, and the few this window has itself.

use super::parts::{self, Mark};
use super::{Front, Shell, motion, signs, theme};
use crate::providers;
use crate::tui::view::{self, Setting};
use crate::tui::{Choice, Layer, Row};
use crate::wire::now;
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Icon, Sizable as _, StyledExt as _,
        checkbox::Checkbox,
        input::{Input, Textarea},
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use ratatui::crossterm::event::KeyCode;

fn words(text: impl Into<String>) -> Vec<Div> {
    // A line break is one, and an empty line is space.
    let text: String = text.into();
    text.split('\n').map(|line| if line.is_empty() { div().h(px(8.0)) } else { div().child(line.to_string()) }).collect()
}

/// `[x] #game` as a tick and its name.
fn ticked(label: &str) -> Option<(bool, &str)> {
    let (tick, name) = label.strip_prefix('[')?.split_once("] ")?;
    Some((tick == "x", name))
}

struct Card {
    title: String,
    body: Vec<AnyElement>,
    wide: f32,
}

impl Shell {
    pub(super) fn front_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = match &self.front {
            Some(Front::Close(id)) => {
                let id = *id;
                let end = parts::primary_button("end", "End it").icon(IconName::Square).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.front = None;
                        this.end_session(id, window, cx);
                    },
                ));
                self.sure("End this session?", "The agent stops what it is doing. What it changed so far stays.", end, cx)
            }
            Some(Front::Commit(c)) => Card { title: "Commit".into(), body: vec![self.commit_dialog(c, cx)], wide: 560.0 },
            Some(Front::Search(palette)) => Card { title: String::new(), body: vec![self.palette(palette, cx)], wide: 600.0 },
            Some(Front::Delete(id)) => {
                let id = id.clone();
                let tree = self.chats.talk(&id).is_some_and(|t| t.thread.worktree.is_some());
                let text = match tree {
                    true => "The conversation is gone then. Its branch stays, and its worktree as well if there is work in it.",
                    false => "The conversation is gone then. What it changed in the project stays.",
                };
                let yes = parts::primary_button("delete-it", "Delete it").icon(IconName::Trash).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.front = None;
                        this.delete_talk(&id, window, cx);
                    },
                ));
                self.sure("Delete this session?", text, yes, cx)
            }
            Some(Front::Name(id, line)) => {
                let id = id.clone();
                let done = parts::primary_button("name-it", "Rename")
                    .on_click(cx.listener(move |this, _, window, cx| this.name_talk(&id, window, cx)));
                let field = Input::new(line).id("name").aria_label("Name").into_any_element();
                let foot = div().flex().justify_end().pt_6().child(done).into_any_element();
                Card { title: "Rename".into(), body: vec![field, foot], wide: 420.0 }
            }
            Some(Front::Quit) => {
                let running = self.running();
                let title = match running {
                    1 => "End the running session?".to_string(),
                    n => format!("End {n} running sessions?"),
                };
                let quit = parts::primary_button("quit", "End and quit")
                    .on_click(cx.listener(|this, _, window, cx| this.quit(window, cx)));
                self.sure(&title, "Kinwire itself goes on in the background, with its messages and locks.", quit, cx)
            }
            None => {
                let layer = self.layer()?.clone();
                self.card(&layer, cx)
            }
        };
        let high = window.viewport_size().height;
        let close = parts::key_button("close-dialog", IconName::X, "Close", &super::Back)
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let mut card = card;
        let bare = if matches!(self.front, Some(Front::Search(_))) { std::mem::take(&mut card.body) } else { Vec::new() };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_4()
            .pl_6()
            .pr_4()
            .pt_4()
            .pb_2()
            .child(div().min_w_0().truncate().text_size(px(16.0)).font_medium().child(card.title))
            .child(close);
        let body =
            div().id("dialog-body").flex().flex_col().min_h_0().overflow_y_scroll().px_6().pb_6().pt_1().children(card.body);
        let panel = div()
            .id("dialog")
            .occlude()
            .flex()
            .flex_col()
            .w(px(card.wide))
            .max_h(high * 0.82)
            .rounded(px(14.0))
            .bg(theme::pane())
            .border_1()
            .border_color(theme::rim())
            .shadow(theme::shadow())
            .map(|panel| match matches!(self.front, Some(Front::Search(_))) {
                // Only its field and what it finds, up to the edges.
                true => panel.children(bare),
                false => panel.child(head).child(body),
            })
            .test_support();
        // Comes in once for each dialog, and what lies behind it stays dark from one to the next.
        let shown = SharedString::from(format!("dialog-{}", self.brain.layers.len()));
        let panel = motion::drop_in(div().child(panel), shown);
        let ground = div()
            .id("behind-dialog")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(high * 0.09)
            .bg(theme::behind())
            // Only what begins here: marking text can end beside the dialog.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.back(window, cx)))
            .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel));
        Some(motion::fade(ground, "dialog-comes").into_any_element())
    }

    fn sure(&self, title: &str, text: &str, yes: impl IntoElement, cx: &mut Context<Self>) -> Card {
        let no = parts::text_button("no", "Keep it").on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let foot = div().flex().justify_end().gap_2().pt_6().child(no).child(yes);
        let body = vec![parts::muted(text.to_string()).into_any_element(), foot.into_any_element()];
        Card { title: title.into(), body, wide: 420.0 }
    }

    /// Chooses the nth thing in the menu on top.
    fn choose(&mut self, n: usize, code: KeyCode, window: &mut Window, cx: &mut Context<Self>) {
        self.keys = false;
        if let Some(Layer::Menu { at, .. } | Layer::Agent { at, .. } | Layer::Rooms { at, .. }) = self.brain.layers.last_mut() {
            *at = n;
        }
        self.press(code, window, cx);
        self.focus_front(window, cx);
    }

    fn options(&self, items: &[(String, Choice)], at: usize, chosen: Option<usize>, cx: &mut Context<Self>) -> Div {
        let icons: Vec<_> = items.iter().map(|(_, choice)| signs::of_choice(choice).filter(|_| chosen.is_none())).collect();
        // Once one of them has an icon, all words begin where they do beside one.
        let some = icons.iter().any(Option::is_some);
        let rows = items.iter().zip(icons).enumerate().map(|(n, ((label, _), icon))| {
            let press = cx.listener(move |this, _, window: &mut Window, cx| this.choose(n, KeyCode::Enter, window, cx));
            let row = parts::row(("option", n), self.keys && n == at).on_click(press);
            let row = match ticked(label) {
                Some((on, name)) => row.child(parts::mark(if on { Mark::Good } else { Mark::None })).child(name.to_string()),
                None => row
                    .when(some, |row| row.child(parts::lead(div().children(icon.map(small_icon)))))
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .when(chosen == Some(n), |row| row.child(parts::mark(Mark::Good))),
            };
            row.test_support()
        });
        div().flex().flex_col().children(rows)
    }

    /// What went wrong with a form, or that it is on its way.
    fn outcome(&self, problem: &str) -> Option<AnyElement> {
        match (problem.is_empty(), self.brain.busy()) {
            (false, _) => {
                let line = div().flex().items_start().gap_2().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
                Some(line.child(div().flex_1().min_w_0().child(problem.to_string())).into_any_element())
            }
            (_, Some(busy)) => Some(parts::muted(format!("{busy}…")).into_any_element()),
            _ => None,
        }
    }

    fn card(&self, layer: &Layer, cx: &mut Context<Self>) -> Card {
        let done = |label: &'static str, cx: &mut Context<Self>| {
            let button = parts::primary_button("done", label).on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
            div().flex().justify_end().pt_6().child(button).into_any_element()
        };
        let send = |label: &'static str, cx: &mut Context<Self>| {
            parts::primary_button("send", label).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        };
        let quiet = |text: String| div().text_color(theme::muted()).children(words(text)).into_any_element();
        match layer {
            Layer::Session | Layer::Help => Card { title: String::new(), body: Vec::new(), wide: 480.0 },
            Layer::Note { title, text } => {
                Card { title: title.clone(), body: vec![quiet(text.clone()), done("Close", cx)], wide: 480.0 }
            }
            Layer::Paired { name, person } => {
                let whose = match person.is_empty() {
                    true => format!("{name} is now one of your computers."),
                    false => format!("{name} belongs to {person}."),
                };
                let next = "Open new sessions in the project on both computers. Then ask one of them “Who is on kinwire?”";
                let body = vec![div().pb_2().child(whose).into_any_element(), quiet(next.into()), done("Close", cx)];
                Card { title: "Paired".into(), body, wide: 480.0 }
            }
            Layer::Menu { title, text, items, at, chosen } => {
                // A question with two answers has two buttons. Everything else is a list.
                if let [(no, Choice::Close), (yes, _)] = &items[..] {
                    let no = parts::text_button("no", no.clone())
                        .on_click(cx.listener(|this, _, window, cx| this.choose(0, KeyCode::Enter, window, cx)));
                    let yes = parts::primary_button("yes", yes.clone())
                        .on_click(cx.listener(|this, _, window, cx| this.choose(1, KeyCode::Enter, window, cx)));
                    let foot = div().flex().justify_end().gap_2().pt_6().child(no).child(yes);
                    return Card { title: title.clone(), body: vec![quiet(text.clone()), foot.into_any_element()], wide: 480.0 };
                }
                let mut body = Vec::new();
                if !text.is_empty() {
                    body.push(div().pb_3().child(quiet(text.clone())).into_any_element());
                }
                body.push(self.options(items, *at, *chosen, cx).into_any_element());
                Card { title: title.clone(), body, wide: 480.0 }
            }
            Layer::Agent { address, items, at } => {
                let options = self.options(items, *at, None, cx).pt_4().into_any_element();
                Card { title: address.clone(), body: vec![self.about(address).into_any_element(), options], wide: 560.0 }
            }
            Layer::Rooms { items, at, peer } => {
                let text = match peer {
                    Some(_) => "Tick the rooms their agents can reach.",
                    None => "Which rooms may they reach? They see nothing else on this computer.",
                };
                let rows = items.iter().enumerate().map(|(n, (name, on))| {
                    let press = cx.listener(move |this, _, window: &mut Window, cx| {
                        this.choose(n, KeyCode::Char(' '), window, cx);
                    });
                    parts::row(("room", n), self.keys && n == *at)
                        .child(parts::mark(if *on { Mark::Good } else { Mark::Empty }))
                        .child(format!("#{name}"))
                        .on_click(press)
                        .test_support()
                });
                let last = items.len();
                let more = parts::text_button("other-folder", "Link another folder")
                    .icon(IconName::FolderPlus)
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(last, KeyCode::Enter, window, cx)));
                let some = peer.is_some() || items.iter().any(|(_, on)| *on);
                let go = parts::primary_button("done", "Continue");
                let go = match some {
                    true => go.on_click(cx.listener(|this, _, window, cx| this.choose(0, KeyCode::Enter, window, cx))),
                    false => gpui_kit::component::Disableable::disabled(go, true),
                };
                let foot = div().flex().justify_between().pt_6();
                let foot = foot.child(if peer.is_none() { more.into_any_element() } else { div().into_any_element() }).child(go);
                let title = peer.as_ref().map_or("Share rooms".into(), |p| format!("Rooms shared with {p}"));
                let list = div().flex().flex_col().pt_3().children(rows).into_any_element();
                Card { title, body: vec![quiet(text.into()), list, foot.into_any_element()], wide: 480.0 }
            }
            Layer::Code { .. } => self.code(layer, cx),
            Layer::Ask { title, hint, fields, problem, .. } => {
                let mut body = vec![quiet(hint.clone())];
                let lines = self.fields.iter().flat_map(|f| &f.lines);
                for (n, (field, line)) in fields.iter().zip(lines).enumerate() {
                    let input = Input::new(line).id(("field", n)).aria_label(field.label);
                    let input = match field.label {
                        "Folder" | "File" => {
                            let file = field.label == "File";
                            let choose = parts::text_button(("choose", n), "Choose…")
                                .icon(IconName::FolderOpen)
                                .on_click(cx.listener(move |this, _, window, cx| this.choose_path(n, file, window, cx)));
                            input.suffix(choose)
                        }
                        _ => input,
                    };
                    let label = parts::muted(field.label).text_size(px(12.0));
                    body.push(div().flex().flex_col().gap_1().pt_4().child(label).child(input).into_any_element());
                }
                body.extend(self.outcome(problem).map(|o| div().pt_3().child(o).into_any_element()));
                body.push(div().flex().justify_end().pt_6().child(send("Continue", cx)).into_any_element());
                Card { title: title.to_string(), body, wide: 480.0 }
            }
            Layer::Write { shown, urgent, problem, .. } => {
                let mut body = Vec::new();
                let area = self.fields.as_ref().and_then(|f| f.text.as_ref());
                body.extend(area.map(|a| Textarea::new(a).aria_label("Message").into_any_element()));
                body.extend(self.outcome(problem).map(|o| div().pt_3().child(o).into_any_element()));
                let tick = Checkbox::new("urgent").small().checked(*urgent).label("Urgent, gets through quiet mode");
                let tick = tick.on_click(cx.listener(|this, on: &bool, _, cx| {
                    if let Some(Layer::Write { urgent, sent: None, .. }) = this.brain.layers.last_mut() {
                        *urgent = *on;
                    }
                    cx.notify();
                }));
                let foot =
                    div().flex().items_center().justify_between().pt_4().child(tick).child(send("Send", cx).icon(IconName::Send));
                body.push(foot.into_any_element());
                Card { title: format!("To {shown}"), body, wide: 560.0 }
            }
            Layer::Reading { letter: l, .. } => {
                let time = match view::ago(l.sent_at).as_str() {
                    "now" => "Just now".to_string(),
                    time => format!("{time} ago"),
                };
                let place = l.room.as_ref().map(|r| format!(", in #{r}")).unwrap_or_default();
                let person = l.person.as_ref().filter(|_| l.human.is_none()).map(|p| format!(", from {p}")).unwrap_or_default();
                let sign = view::letter_state(l).map(|(sign, words)| parts::state(sign.into(), words));
                let head = parts::muted(format!("{time}{place}{person}"));
                let head = div().flex().items_center().gap_3().pb_3().child(head).children(sign);
                let mut body = vec![head.into_any_element()];
                if !l.note.is_empty() && crate::node::held_until(l).is_none() {
                    body.push(div().pb_3().child(quiet(l.note.clone())).into_any_element());
                }
                body.push(div().flex().flex_col().children(words(l.text.replace('\t', "    "))).into_any_element());
                let delete = parts::text_button("delete", "Delete…")
                    .icon(IconName::Trash)
                    .on_click(cx.listener(|this, _, window, cx| this.press(KeyCode::Char('d'), window, cx)));
                let reply = parts::primary_button("reply", "Reply")
                    .icon(IconName::PenLine)
                    .on_click(cx.listener(|this, _, window, cx| this.press(KeyCode::Char('r'), window, cx)));
                body.push(div().flex().justify_end().gap_2().pt_6().child(delete).child(reply).into_any_element());
                let title = self.brain.data.as_ref().map_or_else(|| l.from.clone(), |d| view::who(d, l));
                Card { title, body, wide: 640.0 }
            }
        }
    }

    fn code(&self, layer: &Layer, cx: &mut Context<Self>) -> Card {
        let Layer::Code { code, long, mine, rooms, expires, copied, .. } = layer else {
            return Card { title: String::new(), body: Vec::new(), wide: 480.0 };
        };
        let short = code.short.as_ref().filter(|_| !long);
        let how = match short {
            Some(_) => "On the other computer, open Kinwire, add a computer, choose “I was sent a code” and type:",
            None => "This long code is for computers that cannot use a short one. Paste it in Kinwire on the other computer.",
        };
        let shown = match short {
            Some(short) => div().font_family(theme::MONO).text_size(px(22.0)).line_height(px(32.0)).child(short.clone()),
            None => div().font_family(theme::MONO).text_size(px(12.0)).text_color(theme::muted()).child(code.long.clone()),
        };
        let who = match mine {
            true => "That computer will then reach every session here, so give the code to nobody else.".to_string(),
            false => format!("Give it to the other person privately. It lets their agents into #{}.", rooms.join(" and #")),
        };
        let left = ((expires - now()).max(0) as u64).div_ceil(60_000);
        let (sign, state) = match *expires > now() {
            false => (Mark::Bad, "This code has expired. Close it and make a new one".to_string()),
            true => (Mark::Waits, format!("Works once, for {left} more min. Waiting for the other computer…")),
        };
        let other = code.short.is_some().then(|| {
            parts::text_button("long-code", if *long { "Short code" } else { "Long code" })
                .tooltip(if *long { "To type by hand" } else { "For computers that cannot use a short one" })
                .on_click(cx.listener(|this, _, window, cx| this.press(KeyCode::Char('l'), window, cx)))
        });
        let copy = parts::primary_button("copy-code", if *copied { "Copied" } else { "Copy" })
            .icon(if *copied { IconName::Check } else { IconName::Copy })
            .on_click(cx.listener(|this, _, window, cx| this.press(KeyCode::Char('c'), window, cx)));
        let body = vec![
            parts::muted(how).into_any_element(),
            div().py_4().child(shown).into_any_element(),
            parts::muted(who).into_any_element(),
            div().pt_4().child(parts::state(sign, state)).into_any_element(),
            div().flex().justify_end().gap_2().pt_6().children(other).child(copy).into_any_element(),
        ];
        Card { title: "Pair a computer".into(), body, wide: 520.0 }
    }

    /// Everything there is to say about one agent, from the newest data.
    fn about(&self, address: &str) -> Div {
        let gone = || parts::muted("This session is not open any more.");
        let Some(d) = &self.brain.data else { return gone() };
        let Some(a) = d.agents.iter().find(|a| a.address == address) else { return gone() };
        let line = |label: &str, value: AnyElement| {
            let label = parts::muted(label.to_string()).flex_none().w(px(104.0));
            div().flex().items_start().gap_2().py(px(3.0)).child(label).child(div().flex_1().min_w_0().child(value))
        };
        let s = &a.agent.status;
        let since = match view::ago(now() - s.age_seconds as i64 * 1000).as_str() {
            "now" => "since just now".to_string(),
            time => format!("for {time}"),
        };
        let current = match s.state.is_empty() {
            true => "Its computer does not say".into_any_element(),
            false => div()
                .flex()
                .items_center()
                .gap_1()
                .child(parts::mark(Mark::of_state(&s.state)))
                .child(format!("{} {since}", view::state_word(&s.state)))
                .into_any_element(),
        };
        let facts = view::facts(&self.brain, d, a).into_iter().map(|(label, value)| line(label, value.into_any_element()));
        let steps: Vec<Div> = a
            .steps
            .iter()
            .rev()
            .skip(1)
            .take(6)
            .enumerate()
            .map(|(n, step)| {
                let row = div().flex().gap_4().text_color(theme::muted());
                let row = row.child(div().flex_1().min_w_0().truncate().child(view::step_words(step)));
                line(if n == 0 { "Before" } else { "" }, row.child(view::ago(step.at)).into_any_element())
            })
            .collect();
        let runs = providers::find(&a.agent.program).map(|p| {
            let name = div().flex().items_center().gap_2().child(parts::agent_icon(p.icon)).child(p.name);
            line("Runs in", name.into_any_element())
        });
        let say = (!a.address.ends_with(&format!("@{}", d.device))).then(|| {
            let level = a.agent.level.name();
            let text = format!("Its say here: {level}. That is set on its own computer, up to what you allow the computer.");
            parts::muted(text).pt_3()
        });
        let hush = a.agent.quiet.then(|| {
            parts::muted("It wants quiet for now, so messages wait. Urgent ones from people and leads get through.").pt_3()
        });
        div()
            .flex()
            .flex_col()
            .child(line("Now", current))
            .children(facts)
            .children(steps)
            .children(runs)
            .children(say)
            .children(hush)
    }

    /// A setting that is opened in a dialog, or changed in its row.
    pub(super) fn setting_of(&self, row: &Row) -> Option<Setting> {
        let (Some(d), Row::Set(set)) = (&self.brain.data, row) else { return None };
        view::setting(&self.brain, d, set, 200)
    }
}

/// An icon before a word in a button-like row.
pub(super) fn small_icon(name: IconName) -> Icon {
    Icon::new(name).size(px(14.0)).text_color(theme::muted())
}

#[cfg(test)]
mod tests {
    use super::ticked;

    #[test]
    fn ticks_are_read_from_their_labels() {
        assert_eq!(ticked("[x] #game"), Some((true, "#game")));
        assert_eq!(ticked("[ ] #game"), Some((false, "#game")));
        assert_eq!(ticked("All rooms"), None);
    }
}
