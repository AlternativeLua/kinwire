//! Finding things: sessions by their name and by what was said in them, pages, projects, and what one can do.

use super::layers::small_icon;
use super::talk::{Item, Talk};
use super::{Front, Place, Shell, parts, theme};
use crate::tui::Tab;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions,
    assets::IconName,
    component::input::{Input, InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::PathBuf;

actions!(kinwire, [Search, SearchUp, SearchDown]);

const CONTEXT: &str = "KinwireSearch";
const MOST: usize = 30;

pub fn bind_keys(cx: &mut gpui_kit::App) {
    let inside = Some("KinwireSearch > Input");
    cx.bind_keys([KeyBinding::new("up", SearchUp, inside), KeyBinding::new("down", SearchDown, inside)]);
}

#[derive(Debug, Clone, PartialEq)]
enum Does {
    Talk(String),
    Terminal(u64),
    Page(Tab),
    New(Option<PathBuf>),
    Agent(String),
    Changes,
    Drawer,
}

#[derive(Debug, Clone, PartialEq)]
struct Hit {
    label: String,
    about: String,
    icon: IconName,
    does: Does,
}

pub struct Palette {
    input: Entity<InputState>,
    hits: Vec<Hit>,
    at: usize,
    scroll: ScrollHandle,
}

impl Palette {
    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        format!("search: {:?} at {}", self.hits.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), self.at)
    }
}

/// Whether every word is somewhere in there.
fn has_all(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w.as_str()))
}

/// What was said around the first of these words, in one line.
fn around(talk: &Talk, words: &[String]) -> Option<String> {
    let texts = talk.thread.items.iter().rev().filter_map(|i| match i {
        Item::You { text, .. } | Item::Said { text } => Some(text),
        _ => None,
    });
    let text = texts.into_iter().find(|t| has_all(t, words))?;
    let line = text.lines().find(|l| has_all(l, &words[..1])).unwrap_or_default().trim();
    let at = line.to_lowercase().find(&words[0])?;
    let before = line.char_indices().rev().map(|(n, _)| n).find(|n| *n + 30 <= at).unwrap_or(0);
    let cut: String = line[before..].chars().take(90).collect();
    Some(if before > 0 { format!("…{cut}") } else { cut })
}

impl Shell {
    pub(super) fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions, projects and pages"));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Change => {
                let hits = this.hits(&input.read(cx).value());
                if let Some(Front::Search(palette)) = &mut this.front {
                    (palette.hits, palette.at) = (hits, 0);
                    palette.scroll.scroll_to_item(0);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.open_hit(None, window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        let hits = self.hits("");
        self.front = Some(Front::Search(Palette { input, hits, at: 0, scroll: ScrollHandle::new() }));
        cx.notify();
    }

    fn hits(&self, wanted: &str) -> Vec<Hit> {
        let words: Vec<String> = wanted.to_lowercase().split_whitespace().map(String::from).collect();
        let hit = |label: &str, about: String, icon: IconName, does: Does| Hit { label: label.into(), about, icon, does };
        let mut talks: Vec<&Talk> = self.chats.talks.iter().collect();
        talks.sort_by_key(|t| std::cmp::Reverse(t.thread.used));
        let about = |t: &Talk| {
            let branch = t.thread.worktree.as_ref().map(|w| format!(", {}", w.branch)).unwrap_or_default();
            format!("{}{branch}", self.project_of(&t.thread.folder))
        };
        let named = talks.iter().filter(|t| has_all(&format!("{} {}", t.thread.title, about(t)), &words));
        let few = if words.is_empty() { 6 } else { MOST };
        let mut out: Vec<Hit> = named
            .take(few)
            .map(|t| hit(&t.thread.title, about(t), IconName::MessageCircle, Does::Talk(t.thread.id.clone())))
            .collect();
        for s in self.sessions.iter().filter(|s| has_all(&format!("{} {}", s.title, s.name), &words)) {
            let label = if s.title.is_empty() { &s.name } else { &s.title };
            out.push(hit(label, "Terminal".into(), IconName::SquareTerminal, Does::Terminal(s.id)));
        }
        let mut does = vec![hit("New session", String::new(), IconName::SquarePen, Does::New(None))];
        if self.open_talk().is_some() {
            does.push(hit("Show or hide changes", String::new(), IconName::FileDiff, Does::Changes));
            does.push(hit("Open or close the terminal", String::new(), IconName::SquareTerminal, Does::Drawer));
        }
        let rooms = self.rooms().into_iter();
        does.extend(rooms.map(|(name, path)| {
            hit(&format!("New session in {name}"), super::start::short(&path), IconName::Folder, Does::New(Some(path)))
        }));
        does.extend(super::PAGES.map(|(tab, icon)| hit(tab.name(), String::new(), icon, Does::Page(tab))));
        for a in self.brain.data.iter().flat_map(|d| &d.agents) {
            let room = a.agent.room.as_ref().map(|r| format!(", in {r}")).unwrap_or_default();
            let about = format!("{}{room}", crate::tui::view::state_word(&a.agent.status.state));
            does.push(hit(&format!("Write to {}", a.address), about, IconName::PenLine, Does::Agent(a.address.clone())));
        }
        out.extend(does.into_iter().filter(|h| has_all(&format!("{} {}", h.label, h.about), &words)));
        // What was only said comes last, as a name is what one mostly looks for.
        if !words.is_empty() {
            let known: Vec<Does> = out.iter().map(|h| h.does.clone()).collect();
            let said = talks.iter().filter(|t| !known.contains(&Does::Talk(t.thread.id.clone())));
            let said = said.filter_map(|t| Some((t, around(t, &words)?)));
            let said =
                said.map(|(t, words)| hit(&t.thread.title, words, IconName::MessageCircle, Does::Talk(t.thread.id.clone())));
            out.extend(said);
        }
        out.truncate(MOST);
        out
    }

    fn move_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(Front::Search(palette)) = &mut self.front
            && !palette.hits.is_empty()
        {
            palette.at = (palette.at as isize + by).rem_euclid(palette.hits.len() as isize) as usize;
            palette.scroll.scroll_to_item(palette.at);
            cx.notify();
        }
    }

    fn open_hit(&mut self, which: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Search(palette)) = &self.front else { return };
        let Some(hit) = palette.hits.get(which.unwrap_or(palette.at)).cloned() else { return };
        self.front = None;
        match hit.does {
            Does::Talk(id) => self.go_to_talk(&id, window, cx),
            Does::Terminal(id) => self.go_to_session(id, window, cx),
            Does::Page(tab) => self.go(tab, window, cx),
            Does::New(folder) => {
                self.new_session(window, cx);
                if folder.is_some() {
                    self.set_project(folder, cx);
                }
            }
            Does::Agent(address) => self.go_to_agent(&address, window, cx),
            Does::Changes => self.toggle_changes(cx),
            Does::Drawer => self.toggle_drawer(window, cx),
        }
        if matches!(self.place, Place::Talk(_) | Place::New) && self.chats.composer.is_some() {
            cx.notify();
        }
    }

    pub(super) fn palette(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = palette.hits.iter().enumerate().map(|(n, hit)| {
            parts::row(("hit", n), n == palette.at)
                .mx_0()
                .child(parts::lead(small_icon(hit.icon)))
                .child(div().flex_none().max_w(px(300.0)).truncate().child(hit.label.clone()))
                .child(parts::muted(hit.about.clone()).flex_1().min_w_0().truncate())
                .on_click(cx.listener(move |this, _, window, cx| this.open_hit(Some(n), window, cx)))
                .test_support()
        });
        let rows: Vec<_> = rows.collect();
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.move_hit(-1, cx)))
            .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.move_hit(1, cx)))
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme::line())
                    .child(small_icon(IconName::Search))
                    .child(Input::new(&palette.input).id("search-field").aria_label("Search").appearance(false)),
            )
            .child(
                div()
                    .id("hits")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .track_scroll(&palette.scroll)
                    .p_2()
                    .when(rows.is_empty(), |list| list.child(parts::muted("Nothing found").px_2().py_2()))
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_is_found_and_shown_around_the_word() {
        let mut talk = Talk::default();
        talk.thread.items.push(Item::Said {
            text: "First line.\nPlayers no longer jump around when the lag of somebody spikes, ÄÖ included.".into(),
        });
        let words = ["lag".to_string(), "players".to_string()];
        let found = around(&talk, &words).unwrap();
        assert!(found.starts_with('…') && found.contains("lag of somebody"), "{found}");
        assert!(around(&talk, &["nothing".to_string()]).is_none());
        assert!(has_all("Hide the Lag", &["lag".into(), "hide".into()]) && has_all("anything", &[]));
    }
}
