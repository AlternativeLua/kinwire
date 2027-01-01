//! The sidebar: finding and starting sessions, and every environment with the sessions and computers in it.

use super::chat::Chats;
use super::chat_view::talk_menu;
use super::env::Env;
use super::menu::{PopupMenuItem, with_menu};
use super::parts::{self, Mark, Tipped as _};
use super::start::short;
use super::talk::Talk;
use super::theme::Tone;
use super::{Front, Overview, Place, SIDE_EDGE, Shell, Usage, motion, theme};
use crate::net::PeerStatus;
use crate::node::Seen;
use crate::providers;
use crate::tui::{Row, Tab, view};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, assets::IconName, component::StyledExt as _, div,
    prelude::FluentBuilder as _, px,
};

/// Between two environments.
const APART: f32 = 10.0;

/// Whether something in the sidebar is what the person is in, or open beside it.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Here,
    Beside,
    No,
}

/// A line of an environment: what it is, its name, and how it stands.
fn line(id: impl Into<SharedString>, open: Open, sign: impl IntoElement, name: impl Into<SharedString>) -> Stateful<Div> {
    parts::row(id.into(), open == Open::Here)
        .mx_0()
        .min_h(theme::high(30.0))
        .when(open == Open::Beside, |row| row.bg(theme::hover()))
        .child(parts::lead(sign))
        .child(div().flex_1().min_w_0().truncate().child(name.into()))
}

/// Someone wrote, and the person has not read it.
fn unread() -> Div {
    let sign = super::layers::small_icon(IconName::Mail).size(px(12.0)).text_color(theme::sign(Tone::Works));
    div().flex().flex_none().items_center().justify_center().size(px(12.0)).child(sign)
}

fn far(text: impl Into<SharedString>) -> Div {
    parts::figures(parts::muted(text).flex_none().text_size(theme::letters(12.0)))
}

impl Shell {
    fn opened(&self, place: &Place) -> Open {
        match self.place == *place {
            true => Open::Here,
            false if self.shows(place) => Open::Beside,
            false => Open::No,
        }
    }

    fn talk_line(&self, talk: &Talk, cx: &mut Context<Self>) -> AnyElement {
        let t = &talk.thread;
        let id = t.id.clone();
        let login = providers::parse(&t.login).ok();
        let icon = login.as_ref().map_or("", |l| l.provider.icon);
        // Its program is there and waits for the next message.
        let online = talk.orders.is_some();
        let (right, word) = match Chats::state(talk) {
            Some((sign, word)) => (div().flex_none().child(parts::mark(sign)), word),
            None if online => (div().flex_none().child(parts::mark(Mark::Full)), "Online"),
            None => (far(view::ago(t.used)), "Not running until you write"),
        };
        let branch = self.chats.branches.get(t.place()).cloned().or_else(|| t.worktree.as_ref().map(|w| w.branch.clone()));
        let branch = branch.map(|b| format!("\nBranch {b}")).unwrap_or_default();
        let agent = login.map(|l| l.name()).unwrap_or_default();
        let whole = format!("{}\n{word}\n{}{branch}\n{agent}", t.title, short(&t.folder));
        let (to, about, this) = (id.clone(), id.clone(), cx.weak_entity());
        let (settled, has_session, remote) = (t.settled, t.session.is_some(), talk.remote.clone());
        let (news, favourite) = (t.news || !talk.asks.is_empty(), t.favourite);
        let whose = format!("talk-{id}");
        let group = SharedString::from(format!("line-{id}"));
        // While the mouse is there, the star stands in the place of how it is, so that the name has all the room.
        let star = div().absolute().right_0().top_0().bottom_0().flex().items_center();
        let star = star.invisible().group_hover(group.clone(), |b| b.visible()).child(self.star(&id, favourite, cx));
        let right = div().group_hover(group.clone(), |b| b.invisible()).child(right);
        let right = div().relative().flex().flex_none().justify_end().min_w(px(20.0)).child(right).child(star);
        let row = line(id.clone(), self.opened(&Place::Talk(id)), parts::agent_icon(icon), t.title.clone())
            .group(group)
            .when(news, |row| row.font_medium())
            .child(right)
            .tipped(whole)
            .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| match event.modifiers().secondary(cx) {
                true => this.open_beside(&to, window, cx),
                false => this.go_to_talk(&to, window, cx),
            }))
            .test_support();
        with_menu(whose, row, move |menu, _, _| talk_menu(menu, &about, (settled, favourite), has_session, remote.clone(), &this))
            .into_any_element()
    }

    fn terminal_line(&self, s: &super::Open, cx: &mut Context<Self>) -> AnyElement {
        let id = s.id;
        let (sign, word) = match (s.calls, &s.over) {
            (true, _) => (Mark::Waits, "Needs you"),
            (_, Some(_)) => (Mark::Empty, "Ended"),
            _ => (Mark::Full, "Online"),
        };
        let title = if s.title.is_empty() { "Terminal".into() } else { s.title.clone() };
        let about = format!("{title}\n{word}, in a terminal\n{}", short(&s.launch.folder));
        let icon = super::layers::small_icon(IconName::SquareTerminal);
        line(format!("terminal-{id}"), self.opened(&Place::Terminal(id)), icon, title)
            .child(parts::mark(sign))
            .tipped(about)
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_session(id, window, cx)))
            .test_support()
            .into_any_element()
    }

    fn agent_line(&self, a: &Seen, cx: &mut Context<Self>) -> AnyElement {
        let place = Place::Agent(a.address.clone());
        let (new, to) = (self.unread(&a.address) > 0, a.address.clone());
        let state = &a.agent.status.state;
        let word = if new { "Wrote to you" } else { view::state_word(state) };
        let doing = a.agent.status.doing.as_ref().map(|d| format!("\n{d}")).unwrap_or_default();
        let icon = parts::agent_icon(providers::icon(&a.agent.program));
        line(format!("side-{}", a.address), self.opened(&place), icon, a.agent.name.clone())
            .when(new, |row| row.font_medium())
            .child(if new { unread() } else { parts::mark(Mark::of_state(state)) })
            .tipped(format!("{}\n{word}{doing}", a.address))
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_agent(&to, window, cx)))
            .test_support()
            .into_any_element()
    }

    fn computer_line(&self, env: &Env, p: &PeerStatus, cx: &mut Context<Self>) -> AnyElement {
        let (sign, word) = super::overview::computer_state(p);
        let person = format!("human@{}", p.name);
        let new = self.unread(&person) > 0;
        let icon = super::layers::small_icon(if p.mine { IconName::Laptop } else { IconName::UserRound });
        let owner = if p.mine { "Your computer".into() } else { format!("The computer of {}", p.person) };
        let place = Place::Agent(person.clone());
        let (row, name, mine, this) = (Row::Computer(p.name.clone()), p.name.clone(), p.mine, cx.weak_entity());
        let label = if p.mine { p.name.clone() } else { format!("{}, {}", p.name, p.person) };
        let group = SharedString::from(format!("computer-{}-{}", env.key(), p.name));
        let rename = {
            let name = name.clone();
            parts::icon_button(format!("rename-{}-{name}", env.key()), IconName::Pencil, "Rename this computer").on_click(
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.rename_computer(Some(&name), window, cx);
                }),
            )
        };
        let whose = group.clone();
        let row = line(group.clone(), self.opened(&place), icon, label)
            .group(group.clone())
            .when(new, |row| row.font_medium())
            .child(div().flex_none().invisible().group_hover(group, |b| b.visible()).child(rename))
            .children(self.battery_sign(&p.name))
            .child(if new { unread() } else { parts::mark(sign) })
            .tipped(format!("{owner}\n{}{}", super::pages::sentence(&word), self.machine_words(&p.name)))
            // Somebody else’s has a person to write to, and one’s own has only what can be set.
            .on_click(cx.listener(move |this, _, window, cx| match mine {
                true => this.open_row(row.clone(), window, cx),
                false => this.go_to_agent(&person, window, cx),
            }))
            .test_support();
        with_menu(whose, row, move |menu, _, _| {
            let item = |label: &'static str, icon: IconName, renames: bool| {
                let (this, name) = (this.clone(), name.clone());
                PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| match renames {
                        true => this.rename_computer(Some(&name), window, cx),
                        false => this.open_row(Row::Computer(name.clone()), window, cx),
                    });
                })
            };
            menu.item(item("Rename…", IconName::Pencil, true)).item(item("Specs and use…", IconName::Cpu, false))
        })
        .into_any_element()
    }

    /// A task that no session stands for yet.
    fn job_side_line(&self, job: &crate::jobs::JobView, cx: &mut Context<Self>) -> AnyElement {
        let (id, title) = (job.id.clone(), super::talk::title_of(&job.text));
        let icon = super::layers::small_icon(IconName::HandHelping);
        let (sign, about) = match job.state.as_str() {
            "waits" => (Mark::Waits, if job.to.is_empty() { "Waits for an idle computer" } else { "Not begun there yet" }),
            _ => (Mark::Works, "Begins there"),
        };
        line(format!("side-job-{id}"), Open::No, icon, title.clone())
            .child(parts::mark(sign))
            .tipped(format!("{title}\n{about}"))
            .on_click(cx.listener(move |this, _, window, cx| this.open_job(&id, window, cx)))
            .test_support()
            .into_any_element()
    }

    /// An environment with everything in it, or only its name while it is folded.
    fn section(&self, env: &Env, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = env.key();
        let open = !self.chats.folded.contains(&key);
        let standing = self.standing(env);
        let group = SharedString::from(format!("env-{key}"));
        let new = env.folder.clone().map(|folder| {
            let about = "New session here";
            parts::icon_button(format!("new-in-{}", env.name), IconName::Plus, about).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.new_session(window, cx);
                    this.set_project(Some(folder.clone()), cx);
                },
            ))
        });
        let gear = env.room.clone().filter(|_| env.folder.is_some()).map(|room| {
            let button = parts::icon_button(format!("set-room-{room}"), IconName::Settings, "Settings of this environment");
            button.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_room(&room, window, cx);
            }))
        });
        // What goes on inside is only said where it cannot be seen.
        let sign = match (open, standing.waits, standing.works) {
            (true, ..) | (_, 0, 0) => None,
            (_, 0, _) => Some(Mark::Works),
            _ => Some(Mark::Waits),
        };
        let place = env.folder.as_deref().map_or("Not on this computer".to_string(), short);
        let about = [place, standing.words()].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n");
        let fold = key.clone();
        let head = parts::row(group.clone(), false)
            .group(group.clone())
            .mx_0()
            .min_h(theme::high(30.0))
            .child(parts::lead(parts::chevron("sign", open)))
            .child(div().flex_1().min_w_0().truncate().font_medium().child(env.name.clone()))
            .children(
                gear.into_iter()
                    .chain(new)
                    .map(|b| div().flex_none().invisible().group_hover(group.clone(), |b| b.visible()).child(b)),
            )
            .children(sign.map(parts::mark))
            .tipped(about)
            .on_click(cx.listener(move |this, _, _, cx| this.fold(&fold, cx)))
            .test_support();
        let (of, this) = (env.clone(), cx.weak_entity());
        let settled: Vec<&Talk> = self.talks_in(env, true).into_iter().filter(|t| !t.thread.favourite).collect();
        let ids: Vec<String> = settled.iter().map(|t| t.thread.id.clone()).collect();
        let head = with_menu(format!("head-{key}"), head, move |menu, _, _| Self::env_menu(menu, &of, ids.clone(), &this));
        // What is above it belongs to something else.
        let mut lines = vec![div().pt(px(APART)).child(head).into_any_element()];
        if !open {
            return lines;
        }
        let come = |id: String, n: usize, inner: bool, element: AnyElement| {
            let line = div().flex().flex_none().flex_col().pl(px(if inner { 24.0 } else { 8.0 })).child(element);
            motion::come(line, SharedString::from(format!("come-{key}-{id}")), n).into_any_element()
        };
        for s in self.terminals_in(env) {
            lines.push(come(s.id.to_string(), lines.len(), false, self.terminal_line(s, cx)));
        }
        // Favourites have a place of their own, above all of them.
        for talk in self.talks_in(env, false).into_iter().filter(|t| !t.thread.favourite) {
            lines.push(come(talk.thread.id.clone(), lines.len(), false, self.talk_line(talk, cx)));
        }
        if let Some(d) = &self.brain.data {
            let agents = self.agents_in(d, env);
            let at = |name: &str| format!("@{name}");
            for a in agents.iter().filter(|a| a.address.ends_with(&at(&d.device))) {
                lines.push(come(a.address.clone(), lines.len(), false, self.agent_line(a, cx)));
            }
            let jobs = env.room.as_ref().map(|room| self.open_jobs(room)).unwrap_or_default();
            for job in jobs.iter().filter(|j| j.to.is_empty()) {
                lines.push(come(job.id.clone(), lines.len(), false, self.job_side_line(job, cx)));
            }
            for p in self.computers_in(d, env) {
                lines.push(come(p.name.clone(), lines.len(), false, self.computer_line(env, p, cx)));
                for job in jobs.iter().filter(|j| j.to == p.name) {
                    lines.push(come(job.id.clone(), lines.len(), true, self.job_side_line(job, cx)));
                }
                for a in agents.iter().filter(|a| a.address.ends_with(&at(&p.name))) {
                    lines.push(come(a.address.clone(), lines.len(), true, self.agent_line(a, cx)));
                }
            }
        }
        if !settled.is_empty() {
            let (all, shown) = (format!("settled {key}"), self.chats.folded.contains(&format!("settled {key}")));
            let head = line(format!("settled-{}", env.name), Open::No, parts::chevron("sign", shown), "Settled")
                .text_color(theme::muted())
                .child(far(settled.len().to_string()))
                .tipped("What you put aside. A new message brings it back")
                .on_click(cx.listener(move |this, _, _, cx| this.fold(&all, cx)))
                .test_support();
            lines.push(come("settled".into(), lines.len(), false, head.into_any_element()));
            for talk in settled.into_iter().filter(|_| shown) {
                lines.push(come(format!("settled-{}", talk.thread.id), 0, true, self.talk_line(talk, cx)));
            }
        }
        if let Some(folder) = env.folder.clone().filter(|_| self.look.side_earlier) {
            let clock = super::layers::small_icon(IconName::Clock);
            let row = line(format!("earlier-{}", env.name), Open::No, clock, "Earlier sessions")
                .text_color(theme::muted())
                .tipped("Sessions of Claude Code that were begun in a terminal or elsewhere")
                .on_click(cx.listener(move |this, _, window, cx| this.earlier(folder.clone(), window, cx)))
                .test_support();
            lines.push(come("earlier".into(), lines.len(), false, row.into_any_element()));
        }
        if lines.len() == 1 {
            lines.push(come("nothing".into(), 0, false, parts::muted("No sessions yet").pl_8().py_1().into_any_element()));
        }
        lines
    }

    /// What the person wants within reach, from every environment.
    fn favourites(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut talks: Vec<&Talk> = self.chats.talks.iter().filter(|t| t.thread.favourite).collect();
        if talks.is_empty() {
            return Vec::new();
        }
        talks.sort_by_key(|t| (t.asks.is_empty(), std::cmp::Reverse(t.thread.used)));
        let open = !self.chats.folded.contains("favourites");
        let head = parts::row("favourites", false)
            .mx_0()
            .min_h(theme::high(30.0))
            .child(parts::lead(parts::chevron("sign", open)))
            .child(div().flex_1().min_w_0().truncate().font_medium().child("Favourites"))
            .on_click(cx.listener(|this, _, _, cx| this.fold("favourites", cx)))
            .test_support();
        let mut lines = vec![div().pt(px(APART)).child(head).into_any_element()];
        for talk in talks.into_iter().filter(|_| open) {
            let line = div().flex().flex_none().flex_col().pl(px(8.0)).child(self.talk_line(talk, cx));
            let id = SharedString::from(format!("come-favourite-{}", talk.thread.id));
            lines.push(motion::come(line, id, lines.len()).into_any_element());
        }
        lines
    }

    /// Folds an environment or unfolds it, and remembers that.
    pub(super) fn fold(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.chats.folded.remove(key) {
            self.chats.folded.insert(key.into());
        }
        self.keep_last();
        cx.notify();
    }

    pub(super) fn side(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let key = |mac: &'static str, other: &'static str| far(if cfg!(target_os = "macos") { mac } else { other });
        let find = parts::side_row(
            "search",
            parts::icon(IconName::Search),
            "Search",
            false,
            cx.listener(|this, _, window, cx| this.search(window, cx)),
        );
        let find = find.child(key("⌘K", "Ctrl K")).test_support();
        let new = parts::side_row(
            "new-session",
            parts::icon(IconName::SquarePen),
            "New session",
            self.place == Place::New,
            cx.listener(|this, _, window, cx| this.new_session(window, cx)),
        );
        let new = new.child(key("⌘N", "Ctrl N")).test_support();
        let plans = parts::side_row(
            "automations",
            parts::icon(IconName::CalendarClock),
            "Automations",
            self.place == Place::Plans,
            cx.listener(|this, _, window, cx| this.open_plans(window, cx)),
        );
        let plans = plans.children(self.plans_on().map(far)).test_support();
        let mut sections = self.favourites(cx);
        sections.extend(self.envs().iter().flat_map(|env| self.section(env, cx)));

        let on = |tab: Tab| self.place == Place::Page && self.brain.tab == tab;
        let sets = matches!(self.front, Some(Front::Settings(_)));
        let pages: [(&str, IconName, bool, Box<dyn gpui_kit::Action>); 3] = [
            ("Overview", IconName::LayoutDashboard, on(Tab::Overview), Box::new(Overview)),
            ("Usage", IconName::Gauge, on(Tab::Usage), Box::new(Usage)),
            ("Settings", IconName::Settings, sets, Box::new(super::Settings)),
        ];
        let at = pages.iter().position(|(.., on, _)| *on);
        let pages = pages.map(|(name, icon, _, does)| {
            let act = does.boxed_clone();
            div()
                .id(format!("page-{name}"))
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(32.0))
                .rounded(theme::corner(8.0))
                .hover(|sign| sign.bg(theme::hover()))
                .child(parts::icon(icon))
                .aria_label(name)
                .key_tipped(name, does)
                .on_click(cx.listener(move |_, _, window, cx| window.dispatch_action(act.boxed_clone(), cx)))
                .test_support()
        });
        // One ground for all of them, which goes to the one that is open.
        let wide = (parts::SIDEBAR - 2.0 * SIDE_EDGE) / 3.0;
        let ground = div().absolute().top(px(8.0)).h(px(32.0)).w(px(wide)).rounded(theme::corner(8.0)).bg(theme::selected());
        let to = at.unwrap_or_default() as f32;
        let ground = motion::follow(ground, "page-ground", to, None, move |g, at| g.left(px(SIDE_EDGE + at * wide)));
        let ground = div().absolute().inset_0().child(ground);
        let ground = motion::follow(ground, "on-page", if at.is_some() { 1.0 } else { 0.0 }, None, |g, t| g.opacity(t));

        // It has no ground and no edge of its own: the window is one surface, and space keeps things apart.
        let side = div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(parts::SIDEBAR))
            .h_full()
            .child(
                parts::drags_window(div())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .h(px(parts::HEADER))
                    .pr(px(SIDE_EDGE))
                    .when(parts::side_shown(), |top| top.child(div().occlude().child(self.bell(cx)))),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(SIDE_EDGE))
                    .child(find)
                    .child(new)
                    .children(self.look.side_plans.then_some(plans))
                    .children(self.callers(cx)),
            )
            .child(
                div()
                    .id("sessions")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(SIDE_EDGE))
                    .pb_3()
                    .when(sections.is_empty(), |list| list.child(parts::muted("No sessions yet").px_2().pt_2()))
                    .children(sections),
            )
            .child(div().relative().flex().flex_none().px(px(SIDE_EDGE)).py_2().child(ground).children(pages));
        // Slides out at the edge, and is not there at all once it is out.
        let shown = if parts::side_shown() { 1.0 } else { 0.0 };
        let clip = div().flex().flex_none().justify_end().h_full().overflow_hidden().child(side);
        motion::follow(clip, "side", shown, None, |clip, t| match t < 0.001 {
            true => clip.hidden(),
            false => clip.w(px(parts::SIDEBAR * t)).opacity(t.min(1.0)),
        })
    }

    /// Whoever wrote to the person and is in no environment, for example as that session is over by now.
    fn callers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        let known = |address: &str| {
            let of_person = address.strip_prefix("human@").is_some_and(|name| {
                let p = d.peers.iter().find(|p| p.name == name);
                p.is_some_and(|p| self.envs().iter().any(|e| self.computers_in(d, e).iter().any(|c| c.name == p.name)))
            });
            of_person || d.agents.iter().any(|a| a.address == address)
        };
        let mut from: Vec<String> = self.unread_from().into_iter().filter(|a| !known(a)).collect();
        from.sort();
        from.dedup();
        let row = |address: String| {
            let (name, place) = (view::name_of(d, &address), Place::Agent(address.clone()));
            line(format!("side-{address}"), self.opened(&place), super::layers::small_icon(IconName::Mail), name)
                .font_medium()
                .child(unread())
                .on_click(cx.listener(move |this, _, window, cx| this.go_to_agent(&address, window, cx)))
                .test_support()
                .into_any_element()
        };
        from.into_iter().map(row).collect()
    }
}
