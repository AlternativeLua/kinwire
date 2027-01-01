//! Finding things: sessions by their name and by what was said in them, pages, projects, and what one can do.

use super::layers::small_icon;
use super::talk::past::{self, Past};
use super::talk::{Item, Talk, Thread};
use super::{Front, Place, Shell, parts, theme};
use crate::tui::Tab;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions,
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
    Plans,
    New(Option<PathBuf>),
    Agent(String),
    Changes,
    Drawer,
    /// One that was begun in another program, by its name there.
    Past(String),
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
    /// Only the earlier sessions of this project, by its folder.
    earlier: Option<PathBuf>,
    hits: Vec<Hit>,
    at: usize,
    scroll: ScrollHandle,
}

impl Palette {
    /// The project whose earlier sessions are listed, if it is those.
    pub fn earlier(&self) -> Option<PathBuf> {
        self.earlier.clone()
    }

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
        self.look_for(None, window, cx);
    }

    /// Lists what was begun in this project in a terminal or anywhere else, to go on with it here.
    pub(super) fn earlier(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.look_for(Some(folder), window, cx);
    }

    /// The same list again, without looking for more, as some of it is just going away.
    pub(super) fn earlier_again(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.list_of(Some(folder), window, cx);
    }

    fn look_for(&mut self, earlier: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let all = || self.rooms().into_iter().map(|(_, path)| path).collect();
        let folders = earlier.clone().map_or_else(all, |f| vec![f]);
        self.look_at_past(folders, cx);
        self.list_of(earlier, window, cx);
    }

    fn list_of(&mut self, earlier: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match &earlier {
            Some(folder) => format!("Search earlier sessions in {}", self.project_of(folder)),
            None => "Search sessions, projects and pages".into(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Change => {
                let _ = input;
                this.find_again(cx);
            }
            InputEvent::PressEnter { .. } => this.open_hit(None, window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        let hits = self.hits("", earlier.as_deref());
        self.front = Some(Front::Search(Palette { input, earlier, hits, at: 0, scroll: ScrollHandle::new() }));
        cx.notify();
    }

    fn find_again(&mut self, cx: &mut Context<Self>) {
        let Some(Front::Search(palette)) = &self.front else { return };
        let hits = self.hits(&palette.input.read(cx).value(), palette.earlier.as_deref());
        if let Some(Front::Search(palette)) = &mut self.front {
            (palette.hits, palette.at) = (hits, 0);
            palette.scroll.scroll_to_item(0);
        }
        cx.notify();
    }

    fn look_at_past(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        #[cfg(feature = "gui-preview")]
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        let found = cx.background_spawn(async move {
            let found = folders.into_iter().flat_map(|folder| past::find(&folder));
            let mut all: Vec<Past> = found.collect();
            all.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.session.cmp(&b.session)));
            all.dedup_by(|a, b| a.session == b.session);
            all
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            super::reach(&this, cx, |this, _, cx| {
                this.chats.past = Some(found);
                this.find_again(cx);
            })
            .await;
        })
        .detach();
    }

    /// Those that are not in this window already.
    fn past_hits(&self, words: &[String], folder: Option<&std::path::Path>) -> Vec<Hit> {
        let known = |p: &Past| self.chats.talks.iter().any(|t| t.thread.session.as_ref() == Some(&p.session));
        let past = self.chats.past.iter().flatten();
        past.filter(|p| {
            !known(p) && folder.is_none_or(|f| p.folder.starts_with(f) || f.canonicalize().is_ok_and(|f| p.folder.starts_with(f)))
        })
        .filter(|p| has_all(&format!("{} {}", p.title, self.project_of(&p.folder)), words))
        .map(|p| Hit {
            label: p.title.clone(),
            about: format!("{}, {}", self.project_of(&p.folder), crate::tui::view::ago(p.used)),
            icon: IconName::Clock,
            does: Does::Past(p.session.clone()),
        })
        .collect()
    }

    /// Goes on with a session that another program began. One that is still open there is only looked into, as two programs must
    /// not write down the same one.
    pub(super) fn go_on_with(&mut self, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.brain.data.iter().flat_map(|d| &d.agents).find(|a| a.session.as_deref() == Some(session));
        if let Some(address) = open.map(|a| a.address.clone()) {
            self.say(true, "It is still open in another program, so what you write goes there as a message".into());
            return self.go_to_agent(&address, window, cx);
        }
        let Some(one) = self.chats.past.iter().flatten().find(|p| p.session == session).cloned() else { return };
        let items = {
            let one = one.clone();
            cx.background_spawn(async move { past::read(&one) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let items = items.await;
            super::reach(&this, cx, |this, window, cx| {
                let items = match items {
                    Ok(items) => items,
                    Err(error) => {
                        this.say(false, format!("It cannot be read: {error}"));
                        return cx.notify();
                    }
                };
                let options = super::talk::Options { mode: super::talk::Mode::default(), ..this.chats.draft.options.clone() };
                let (id, session) = (crate::wire::new_id("t"), Some(one.session));
                let (title, folder, login, used) = (one.title, one.folder, one.login, one.used);
                let thread = Thread { id: id.clone(), title, folder, login, options, session, used, items, ..Thread::default() };
                this.chats.talks.push(Talk { thread, ..Talk::default() });
                this.save(&id);
                this.go_to_talk(&id, window, cx);
            })
            .await;
        })
        .detach();
    }

    fn hits(&self, wanted: &str, earlier: Option<&std::path::Path>) -> Vec<Hit> {
        let words: Vec<String> = wanted.to_lowercase().split_whitespace().map(String::from).collect();
        if earlier.is_some() {
            return self.past_hits(&words, earlier);
        }
        let hit = |label: &str, about: String, icon: IconName, does: Does| Hit { label: label.into(), about, icon, does };
        let mut talks: Vec<&Talk> = self.chats.talks.iter().collect();
        talks.sort_by_key(|t| (!t.thread.favourite, std::cmp::Reverse(t.thread.used)));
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
        does.push(hit("Automations", "Scheduled sessions".into(), IconName::CalendarClock, Does::Plans));
        for a in self.brain.data.iter().flat_map(|d| &d.agents) {
            let room = a.agent.room.as_ref().map(|r| format!(", in {r}")).unwrap_or_default();
            let about = format!("{}{room}", crate::tui::view::state_word(&a.agent.status.state));
            does.push(hit(&format!("Write to {}", a.address), about, IconName::MessageCircle, Does::Agent(a.address.clone())));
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
            out.extend(self.past_hits(&words, None).into_iter().take(12));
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
            Does::Plans => self.open_plans(window, cx),
            Does::New(folder) => {
                self.new_session(window, cx);
                if folder.is_some() {
                    self.set_project(folder, cx);
                }
            }
            Does::Agent(address) => self.go_to_agent(&address, window, cx),
            Does::Changes => self.toggle_changes(cx),
            Does::Drawer => self.toggle_drawer(window, cx),
            Does::Past(session) => self.go_on_with(&session, window, cx),
        }
        if matches!(self.place, Place::Talk(_) | Place::New) && self.chats.composer.is_some() {
            cx.notify();
        }
    }

    pub(super) fn palette(&self, palette: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = palette.hits.iter().enumerate().map(|(n, hit)| {
            let group = SharedString::from(format!("hit-{n}"));
            let forget = match &hit.does {
                Does::Past(session) => {
                    let one = session.clone();
                    let button = parts::icon_button(format!("forget-{session}"), IconName::Trash, "Delete it");
                    let button = button.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ask_to_forget(std::slice::from_ref(&one), window, cx);
                    }));
                    Some(div().flex_none().invisible().group_hover(group.clone(), |b| b.visible()).child(button))
                }
                _ => None,
            };
            parts::row(("hit", n), n == palette.at)
                .group(group)
                .mx_0()
                .child(parts::lead(small_icon(hit.icon)))
                .child(div().flex_none().max_w(px(300.0)).truncate().child(hit.label.clone()))
                .child(parts::muted(hit.about.clone()).flex_1().min_w_0().truncate())
                .children(forget)
                .on_click(cx.listener(move |this, _, window, cx| this.open_hit(Some(n), window, cx)))
                .test_support()
        });
        let rows: Vec<_> = rows.collect();
        let listed =
            palette.hits.iter().filter_map(|h| if let Does::Past(session) = &h.does { Some(session.clone()) } else { None });
        let listed: Vec<String> = listed.filter(|_| palette.earlier.is_some()).collect();
        let all = (listed.len() > 1).then(|| {
            let button = parts::text_button("forget-all", format!("Delete these {}…", listed.len())).icon(IconName::Trash);
            let button = button.on_click(cx.listener(move |this, _, window, cx| this.ask_to_forget(&listed, window, cx)));
            div().flex().flex_none().justify_end().px_3().py_2().border_t_1().border_color(theme::line()).child(button)
        });
        let nothing = match (&palette.earlier, &self.chats.past) {
            (Some(_), None) => "Looking…",
            (Some(_), _) => "No earlier session of Claude Code was found here",
            _ => "Nothing found",
        };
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
                    .when(rows.is_empty(), |list| list.child(parts::muted(nothing).px_2().py_2()))
                    .children(rows),
            )
            .children(all)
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
