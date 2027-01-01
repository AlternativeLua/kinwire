//! How much an agent has in mind: a figure beside the model, and what it is made of once that is pressed.

use super::parts;
use super::{Shell, motion, theme};
use crate::providers::Login;
use crate::tui::view::short;
use gpui_kit::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _, Window,
    component::{Disableable as _, Selectable as _, button::Button},
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};

const WIDE: f32 = 300.0;

/// The sizes one can choose for what an agent has in mind. A model that takes less stays with what it takes.
pub(super) fn sizes(login: &Login) -> &'static [u64] {
    match login.provider.id {
        "claude" => &[200_000, 500_000, 1_000_000],
        "codex" => &[100_000, 200_000],
        _ => &[],
    }
}

pub(super) fn size_name(size: Option<u64>) -> String {
    match size {
        None => "Usual".into(),
        Some(size) if size % 1_000_000 == 0 => format!("{}M tokens", size / 1_000_000),
        Some(size) => format!("{}k tokens", size / 1000),
    }
}

/// A part in percent. What is there but rounds to nothing is not nothing.
fn part_of(used: u64, size: u64) -> String {
    match used * 100 / size.max(1) {
        0 if used > 0 => "under 1%".into(),
        part => format!("{}%", part.min(100)),
    }
}

impl Shell {
    pub(super) fn close_mind(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was = self.chats.mind.take().is_some();
        if was {
            self.focus_back(window, cx);
            cx.notify();
        }
        was
    }

    fn press_mind(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The press that closed it was on the button as well.
        if self.chats.picked.take().is_some_and(|pressed| pressed == event.position()) {
            return;
        }
        if !self.close_mind(window, cx) {
            (self.chats.suggest, self.chats.picker, self.chats.mind) = (None, None, Some(self.left));
            cx.notify();
        }
    }

    /// Has the agent replace what came before by a summary, which makes room.
    fn summarise(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_mind(window, cx);
        if let Some(id) = self.open_talk().filter(|t| !t.runs()).map(|t| t.thread.id.clone()) {
            self.deliver_first(&id, &"/compact".into(), false, cx);
        }
    }

    /// The figure, and what stands behind it above, once it is open.
    pub(super) fn mind_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let talk = self.open_talk()?;
        let (used, size) = talk.thread.context?;
        let open = self.chats.mind == Some(self.left);
        let words = parts::figures(parts::muted(part_of(used, size)));
        let button = parts::quiet(Button::new("context")).child(words).selected(open).tooltip("What the agent has in mind");
        let button = button.on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.press_mind(event, window, cx)));
        let pane = open.then(|| {
            let both = div()
                .id("mind")
                .occlude()
                .absolute()
                .right_0()
                .bottom(px(32.0))
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.close_mind(window, cx);
                    this.chats.picked = Some(event.position);
                }))
                .child(motion::come(div().children(self.mind_pane(used, size, cx)), "mind-comes", 0));
            deferred(both).with_priority(2)
        });
        Some(div().relative().flex_none().child(button).children(pane).into_any_element())
    }

    fn mind_pane(&self, used: u64, size: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let talk = self.open_talk()?;
        let (mind, window) = (&talk.thread.mind, talk.thread.options.window);
        let login = crate::providers::parse(&talk.thread.login).ok()?;
        let small = |words: String| parts::muted(words).text_size(theme::letters(12.0));
        let line = |id: SharedString, name: String, tokens: u64| {
            let share = parts::figures(small(part_of(tokens, size))).w(px(58.0)).flex().justify_end();
            let figure = parts::figures(div().child(short(tokens)));
            let words = div().flex_1().min_w_0().truncate().child(name);
            div()
                .id(id)
                .flex()
                .items_center()
                .text_size(theme::letters(13.0))
                .child(words)
                .child(figure)
                .child(share)
                .test_support()
        };
        let full = (used as f32 / size.max(1) as f32).clamp(0.01, 1.0);
        let bar = div().h(px(4.0)).w_full().rounded_full().bg(theme::line());
        let bar =
            bar.child(div().h_full().rounded_full().w(gpui_kit::relative(full)).bg(theme::sign(super::machines::tone(full))));
        let head = div().flex().items_center().justify_between().child("Context");
        let head = head.child(parts::figures(small(format!("{} of {} tokens", short(used), short(size)))));
        let mut parts_of = mind.parts.clone();
        parts_of.sort_by_key(|(_, tokens)| std::cmp::Reverse(*tokens));
        let parts_of: Vec<_> =
            parts_of.into_iter().enumerate().map(|(n, (name, tokens))| line(format!("mind-{n}").into(), name, tokens)).collect();
        let until = mind.until.map(|until| format!("At {} the agent summarises what came before.", short(until)));
        // What was chosen counts once the agent starts anew, which it does with the next message.
        let waits = (talk.orders.is_some() && talk.runs_with.window != window)
            .then(|| format!("{} from your next message on.", size_name(window)));
        let notes: Vec<_> = [until, waits].into_iter().flatten().map(small).collect();
        let now = login.provider.is_claude().then(|| {
            let button = parts::text_button("summarise", "Summarise now")
                .disabled(talk.runs())
                .tooltip("Makes room by replacing what came before with a summary");
            let button = button.on_click(cx.listener(|this, _, window, cx| this.summarise(window, cx)));
            div().flex().justify_end().child(button)
        });
        let pane = div()
            .id("mind-pane")
            .flex()
            .flex_col()
            .gap_3()
            .w(px(WIDE))
            .p_3()
            .rounded(theme::corner(12.0))
            .bg(theme::floating())
            .shadow(theme::shadow())
            .child(div().flex().flex_col().gap_2().child(head).child(bar))
            .when(!parts_of.is_empty(), |pane| pane.child(div().flex().flex_col().gap_1().children(parts_of)))
            .when(!notes.is_empty(), |pane| pane.child(div().flex().flex_col().gap_1().children(notes)))
            .children(now);
        Some(pane.test_support().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_parts_are_said_shortly() {
        assert_eq!([None, Some(200_000), Some(1_000_000)].map(size_name), ["Usual", "200k tokens", "1M tokens"]);
        assert_eq!(
            [(0, 200), (1, 200), (84, 200), (300, 200), (1, 0)].map(|(u, s)| part_of(u, s)),
            ["0%", "under 1%", "42%", "100%", "100%"]
        );
        let sizes = |name: &str| sizes(&crate::providers::parse(name).unwrap()).len();
        assert!(sizes("claude") > 0 && sizes("codex") > 0);
        // Nobody could make these keep to one.
        assert_eq!((sizes("grok"), sizes("ollama/qwen3")), (0, 0));
    }
}
