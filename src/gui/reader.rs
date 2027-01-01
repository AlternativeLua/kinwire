//! A whole session, as it was said, back to its beginning and live.

use super::layers::small_icon;
use super::parts::{self, Mark};
use super::{Shell, theme};
use crate::wire::Piece;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, TestSupportExt as _,
    assets::IconName, div, list, prelude::FluentBuilder as _, px,
};
use ratatui::crossterm::event::KeyCode;

/// How many lines of a result are shown at first.
const BEGIN: usize = 4;

/// The beginning of a long text, and how many lines are left out.
fn begin(text: &str, whole: bool) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    // One more line is as good as saying that there is one more.
    if whole || lines.len() <= BEGIN + 1 {
        return (text.trim_end().into(), 0);
    }
    (lines[..BEGIN].join("\n"), lines.len() - BEGIN)
}

pub(super) fn piece(n: usize, p: &Piece, whole: bool) -> AnyElement {
    let text = p.text.replace('\t', "    ");
    let code = |text: String| {
        div().font_family(theme::mono()).text_size(theme::letters(12.5)).min_w_0().child(parts::text(("piece", n), text))
    };
    let line = div().w_full().max_w(px(parts::READING)).py_2();
    match p.who.as_str() {
        "you" => line
            .child(div().rounded(theme::corner(10.0)).bg(theme::raised()).px_4().py_3().child(parts::text(("piece", n), text)))
            .into_any_element(),
        "tool" => {
            let (text, more) = begin(&text, whole);
            line.flex()
                .items_start()
                .gap_2()
                .child(div().pt(px(4.0)).child(small_icon(IconName::Wrench).size(px(12.0))))
                .child(code(if more > 0 { format!("{text} …") } else { text }))
                .into_any_element()
        }
        who @ ("result" | "failed" | "other" | "summary") => {
            let (text, more) = begin(&text, whole);
            line.flex()
                .items_start()
                .gap_2()
                .pl(px(20.0))
                .pt_0()
                .text_color(theme::muted())
                .when(who == "failed", |line| line.child(div().pt(px(4.0)).child(parts::mark(Mark::Bad))))
                .child(code(text).when(more > 0, |code| code.child(div().child(format!("{more} more lines")))))
                .into_any_element()
        }
        _ => line.child(super::chat_view::markdown(("piece", n), &text)).into_any_element(),
    }
}

impl Shell {
    pub(super) fn reader_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(reader) = &self.brain.session else { return div().into_any_element() };
        let state = match (reader.problem.is_empty(), reader.loaded, reader.pieces.is_empty()) {
            (false, ..) => Some(reader.problem.clone()),
            (_, false, _) => Some("Opening…".into()),
            (_, _, true) => Some("Nothing has been said in this session yet".into()),
            _ => None,
        };
        let address = reader.address.clone();
        let whole = reader.whole;
        let to = address.clone();
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().ml(px(-6.0)).occlude().child(
                    parts::icon_button("reader-back", IconName::ChevronLeft, "Go back")
                        .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                ),
            )
            .child(div().min_w_0().truncate().child(address));
        let mut actions = vec![
            parts::text_button("reader-whole", if whole { "Shorten results" } else { "Results in full" })
                .icon(if whole { IconName::Minimize } else { IconName::Maximize })
                .tooltip(if whole {
                    "Show only how long results begin"
                } else {
                    "Show everything that commands and files gave back"
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.press(KeyCode::Char('e'), window, cx);
                    this.reading.remeasure();
                }))
                .into_any_element(),
            parts::text_button("reader-write", "Write to it")
                .icon(IconName::PenLine)
                .tooltip("Send this session a message")
                .on_click(cx.listener(move |this, _, window, cx| {
                    let to = to.clone();
                    this.act(
                        |brain| {
                            brain.write_to(&to, &to, None);
                            Vec::new()
                        },
                        window,
                        cx,
                    );
                    cx.notify();
                }))
                .into_any_element(),
        ];
        actions.extend(self.side_buttons(cx));
        let this = cx.weak_entity();
        let pieces = list(self.reading.clone(), move |n, _, cx| {
            let piece = this.read_with(cx, |this, _| {
                let reader = this.brain.session.as_ref()?;
                Some(piece(n, reader.pieces.get(n)?, reader.whole))
            });
            piece.ok().flatten().unwrap_or_else(|| div().into_any_element())
        });
        let page = div().id("reader").flex().flex_col().flex_1().min_h_0().child(parts::header(title, actions));
        let page = match state {
            Some(words) => page.child(parts::empty(IconName::BookOpen, words, None)),
            None => page.child(pieces.flex_1().min_h_0().px(px(parts::EDGE)).pb_4()),
        };
        page.test_support().into_any_element()
    }

    /// Opens a session to read from its beginning, as the preview does to look at that page.
    #[cfg(feature = "gui-preview")]
    pub(super) fn read(&mut self, address: &str, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        self.turn_to(&super::Place::Page);
        self.place = super::Place::Page;
        self.act(|brain| brain.view_session(address.into()), window, cx);
        self.focus_back(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::begin;

    #[test]
    fn long_results_show_how_they_begin() {
        assert_eq!(begin("a\nb\n", false), ("a\nb".into(), 0));
        assert_eq!(begin("1\n2\n3\n4\n5", false).1, 0);
        assert_eq!(begin("1\n2\n3\n4\n5\n6", false), ("1\n2\n3\n4".into(), 2));
        assert_eq!(begin("1\n2\n3\n4\n5\n6", true).1, 0);
    }
}
