//! Everything that can be set for one environment, on a page of its own in the settings: who can reach it, which agent opens in
//! it, how files are locked, which computers work on it, and whether it may disturb.

use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Tipped as _};
use super::settings::{at_end, setting_line};
use super::start::short;
use super::{Front, Shell, pages};
use crate::ipc::Request;
use crate::net::PeerChange;
use crate::tui::{Act, Choice, Layer, room_menu};
use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        switch::Switch,
    },
    div, px,
};

/// What only this window keeps about a room.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Which computers work on new sessions in it.
    pub team: super::talk::Team,
    /// The person wants no notices about its sessions.
    pub hushed: bool,
}

/// What stands before the colon in the menus of the overview, and what it means here.
fn about(title: &str) -> (&'static str, IconName) {
    match title {
        "File locks" => ("Whether agents lock the files they edit for the others.", IconName::Lock),
        "Locks count" => ("For the whole project, or only on the same git branch.", IconName::GitBranch),
        "Locked after an edit" => ("How long a file stays locked after the last edit.", IconName::Timer),
        "Opens with" => ("The agent and account that new sessions here begin with.", IconName::Bot),
        "Account switch" => ("When a session may use another account because a limit is reached.", IconName::Repeat),
        _ => ("", IconName::Settings),
    }
}

impl Shell {
    /// Opens the settings at the page of this room.
    pub(super) fn open_room(&mut self, room: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.front, Some(Front::Settings(_))) {
            self.front = None;
            self.open_settings(window, cx);
        }
        if let Some(Front::Settings(sheet)) = &mut self.front {
            sheet.show_room(Some(room.into()));
        }
        self.focus_back(window, cx);
        cx.notify();
    }

    fn take_choice(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Do(act) => self.act(|_| vec![act], window, cx),
            Choice::Open(layer) => {
                self.act(
                    |brain| {
                        brain.layers.push(*layer);
                        Vec::new()
                    },
                    window,
                    cx,
                );
                self.focus_front(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn room_page(&self, room: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(d) = &self.brain.data else { return Vec::new() };
        let Some((_, folder)) = d.rooms.iter().find(|(name, _)| name == room) else {
            return vec![parts::muted("This folder is not linked any more").into_any_element()];
        };
        let back = parts::icon_button("rooms-back", IconName::ChevronLeft, "All projects");
        let back = back.on_click(cx.listener(|this, _, window, cx| {
            if let Some(Front::Settings(sheet)) = &mut this.front {
                sheet.show_room(None);
            }
            this.focus_back(window, cx);
            cx.notify();
        }));
        let title = div().text_size(super::theme::letters(15.0)).font_medium().child(room.to_string());
        let head = div().flex().items_center().gap_1().ml(px(-6.0)).min_h(px(34.0)).child(back).child(title);
        let mut out = vec![head.into_any_element()];
        let line = |id: String| parts::row(SharedString::from(id), false);

        let place = folder.clone();
        let show = parts::text_button("show-folder", if cfg!(target_os = "macos") { "Show in Finder" } else { "Show" });
        let show = show.on_click(move |_, _, cx| cx.reveal_path(&place));
        let row = setting_line(line("room-folder".into()), IconName::Folder, &short(folder), "", show);
        out.push(row.tipped(folder.display().to_string()).into_any_element());

        let hushed = self.chats.rooms.get(room).is_some_and(|k| k.hushed);
        let to = room.to_string();
        let switch = Switch::new("room-tells").small().checked(!hushed).accessibility_label("Notifications");
        let switch = switch.on_click(cx.listener(move |this, on: &bool, _: &mut Window, cx| {
            this.chats.rooms.entry(to.clone()).or_default().hushed = !*on;
            this.keep_rooms();
            cx.notify();
        }));
        let words = "Tells you when a session here needs you or is done.";
        out.push(setting_line(line("room-hush".into()), IconName::Bell, "Notifications", words, switch).into_any_element());

        // What the overview in the terminal has as menus are lists to choose from here.
        let Layer::Menu { items, .. } = room_menu(d, room) else { return out };
        for (n, (label, choice)) in items.into_iter().enumerate() {
            let Choice::Open(layer) = choice else { continue };
            let Layer::Menu { items, at, chosen, .. } = *layer else { continue };
            let (title, now) = label.split_once(": ").map_or((label.clone(), String::new()), |(a, b)| (a.into(), b.to_string()));
            let (about, icon) = about(&title);
            let this = cx.weak_entity();
            let button = Button::new(("room-set", n)).ghost().small().label(pages::sentence(&now)).dropdown_caret(true);
            let button = button.accessibility_label(title.clone()).dropdown_menu(move |menu, _, _| {
                items.iter().enumerate().fold(menu, |menu, (i, (label, choice))| {
                    let (this, choice) = (this.clone(), choice.clone());
                    let item = PopupMenuItem::new(label.clone()).checked(chosen.unwrap_or(at) == i);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.take_choice(choice.clone(), window, cx));
                    }))
                })
            });
            out.push(setting_line(line(format!("room-line-{n}")), icon, &title, about, at_end(button)).into_any_element());
        }

        out.push(parts::section("Who can reach it").into_any_element());
        for p in &d.peers {
            let (sign, word) = super::overview::computer_state(p);
            let icon = if p.mine { IconName::Laptop } else { IconName::UserRound };
            let name = if p.mine { p.name.clone() } else { format!("{}, {}", p.name, p.person) };
            let right = match p.mine {
                true => parts::muted("Yours, always").into_any_element(),
                false => {
                    let on = p.rooms.iter().any(|r| r == room);
                    let mut rooms: Vec<String> = p.rooms.iter().filter(|r| *r != room).cloned().collect();
                    if !on {
                        rooms.push(room.into());
                    }
                    let change = Request::ChangePeer { name: p.name.clone(), change: PeerChange::Rooms(rooms) };
                    let said = format!("{} {} #{room}", p.name, if on { "no longer reaches" } else { "can reach" });
                    let switch = Switch::new(SharedString::from(format!("reach-{}", p.name))).small().checked(on);
                    let press = cx.listener(move |this, _: &bool, window, cx| {
                        let act = Act::Call(change.clone(), said.clone());
                        this.act(|_| vec![act], window, cx);
                        cx.notify();
                    });
                    switch.accessibility_label(format!("{} can reach it", p.name)).on_click(press).into_any_element()
                }
            };
            let row = line(format!("room-peer-{}", p.name))
                .child(parts::lead(parts::icon(icon)))
                .child(div().flex_none().child(name))
                .child(parts::state(sign, word).flex_1())
                .child(right);
            out.push(row.into_any_element());
        }
        let invite = parts::text_button("room-invite", "Add computer").icon(IconName::Plus);
        let invite = invite.on_click(cx.listener(|this, _, window, cx| {
            let layer = this.brain.add_computer();
            this.take_choice(Choice::Open(Box::new(layer)), window, cx);
        }));
        out.push(div().flex().ml(px(-parts::INSET)).child(invite).into_any_element());

        out.push(parts::section("New sessions").into_any_element());
        if !d.helpers.is_empty() {
            let team = self.chats.rooms.get(room).map(|k| k.team.clone()).unwrap_or_default();
            let lead = if team.lead.is_empty() { d.device.clone() } else { team.lead };
            let (this, here, names) = (cx.weak_entity(), d.device.clone(), d.helpers.iter().map(|h| h.name.clone()));
            let (names, to): (Vec<String>, String) = (names.collect(), room.into());
            let button = Button::new("room-lead").ghost().small().label(lead.clone()).dropdown_caret(true);
            let button = button.dropdown_menu(move |menu, _, _| {
                std::iter::once(&here).chain(&names).fold(menu, |menu, name| {
                    let (this, room) = (this.clone(), to.clone());
                    let set = if *name == here { String::new() } else { name.clone() };
                    menu.item(PopupMenuItem::new(name.clone()).checked(*name == lead).on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.chats.rooms.entry(room.clone()).or_default().team.lead = set.clone();
                            this.keep_rooms();
                            this.take_team();
                            cx.notify();
                        });
                    }))
                })
            });
            let about = "The computer that leads. Each session can have another one, chosen below where you write.";
            out.push(
                setting_line(line("room-leads".into()), IconName::Crown, "Led by", about, at_end(button)).into_any_element(),
            );
            let on = team.idle;
            let (switch, to) =
                (Switch::new("room-idle").small().checked(on).accessibility_label("Idle computers join"), room.to_string());
            let switch = switch.on_click(cx.listener(move |this, on: &bool, _: &mut Window, cx| {
                this.chats.rooms.entry(to.clone()).or_default().team.idle = *on;
                this.keep_rooms();
                this.take_team();
                cx.notify();
            }));
            let about = "While a session works here, a computer of yours that becomes idle begins one as well and asks for work.";
            let row = setting_line(line("room-idles".into()), IconName::Moon, "Idle computers join by themselves", about, switch);
            out.push(row.into_any_element());
        }
        let (to, gone) = (format!("#{room}"), room.to_string());
        let write = parts::text_button("room-write", "Write to everyone in it").icon(IconName::PenLine);
        let write = write.on_click(cx.listener(move |this, _, window, cx| this.go_to_agent(&to, window, cx)));
        let unlink = parts::text_button("room-unlink", "Unlink this folder…").icon(IconName::Unlink);
        let unlink = unlink.on_click(cx.listener(move |this, _, window, cx| {
            let layer = Layer::Menu {
                title: format!("Unlink #{gone}?"),
                text: "Sessions in this folder then belong to no project, and other people can no longer reach them. The files stay."
                    .into(),
                items: vec![("Keep it".into(), Choice::Close), ("Unlink".into(), Choice::Do(Act::RemoveRoom(gone.clone())))],
                at: 0,
                chosen: None,
            };
            this.take_choice(Choice::Open(Box::new(layer)), window, cx);
        }));
        out.push(div().flex().justify_between().pt_4().ml(px(-6.0)).child(write).child(unlink).into_any_element());
        out
    }

    /// The computers that are usual for the room of the next session.
    pub(super) fn take_team(&mut self) {
        let room = self.chats.draft.folder.as_deref().and_then(|f| self.room_of(f));
        self.chats.draft.team = room.and_then(|r| self.chats.rooms.get(&r)).map(|k| k.team.clone()).unwrap_or_default();
    }

    /// What one can do with an environment, for a click with the other button.
    pub(super) fn env_menu(
        menu: super::menu::PopupMenu,
        env: &super::env::Env,
        settled: Vec<String>,
        this: &gpui_kit::WeakEntity<Self>,
    ) -> super::menu::PopupMenu {
        type Does = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;
        let item = |label: &'static str, icon: IconName, does: Does| {
            let this = this.clone();
            PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| does(this, window, cx));
            })
        };
        let mut menu = menu;
        if let Some(folder) = env.folder.clone() {
            let (new, earlier) = (folder.clone(), folder);
            menu = menu
                .item(item(
                    "New session",
                    IconName::SquarePen,
                    Box::new(move |this, window, cx| {
                        this.new_session(window, cx);
                        this.set_project(Some(new.clone()), cx);
                    }),
                ))
                .item(item(
                    "Earlier sessions…",
                    IconName::Clock,
                    Box::new(move |this, window, cx| this.earlier(earlier.clone(), window, cx)),
                ));
        }
        if !settled.is_empty() {
            let (name, ids) = (env.name.clone(), settled);
            let clear: Does = Box::new(move |this, window, cx| this.ask_to_clear(&name, ids.clone(), window, cx));
            menu = menu.item(item("Delete settled sessions…", IconName::Trash, clear));
        }
        match (&env.room, &env.folder) {
            (Some(room), Some(_)) => {
                let room = room.clone();
                let open: Does = Box::new(move |this, window, cx| this.open_room(&room, window, cx));
                menu.separator().item(item("Settings…", IconName::Settings, open))
            }
            (None, Some(_)) => {
                let link: Does = Box::new(|this, window, cx| {
                    this.open_row(crate::tui::Row::Set(crate::tui::Set::AddRoom), window, cx);
                });
                menu.separator().item(item("Link it as a project…", IconName::FolderPlus, link))
            }
            _ => menu,
        }
    }

    /// The rooms in the settings, each of which has a page of its own.
    pub(super) fn room_line(&self, room: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.brain.data.as_ref()?;
        let (_, folder) = d.rooms.iter().find(|(name, _)| name == room)?;
        let others = d.peers.iter().filter(|p| !p.mine && p.rooms.iter().any(|r| r == room)).count();
        let shared = match others {
            0 => "Only you".to_string(),
            1 => "Shared with 1 computer".into(),
            n => format!("Shared with {n} computers"),
        };
        let to = room.to_string();
        let words = div().flex().flex_col().flex_1().min_w_0().child(room.to_string());
        let words = words.child(
            parts::muted(short(folder))
                .text_size(super::theme::letters(12.0))
                .line_height(super::theme::letters(17.0))
                .truncate(),
        );
        let row = parts::row(SharedString::from(format!("room-{room}")), false)
            .py_2()
            .child(parts::lead(parts::icon(IconName::Folder)).self_start().h(px(20.0)))
            .child(words)
            .child(parts::muted(shared).flex_none())
            .child(small_icon(IconName::ChevronRight))
            .on_click(cx.listener(move |this, _, window, cx| this.open_room(&to, window, cx)));
        Some(row.test_support().into_any_element())
    }

    /// Switches for what the person is told of.
    pub(super) fn tell_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        type Part = fn(&mut super::notices::Tells) -> &mut bool;
        let all: [(&'static str, IconName, &'static str, &'static str, Part); 5] = [
            ("tell-needs", IconName::Hand, "A session needs you", "It asks for something, or has a question.", |t| &mut t.needs),
            ("tell-done", IconName::Check, "A session is done", "Also when it went wrong.", |t| &mut t.done),
            ("tell-letters", IconName::Mail, "Someone writes to you", "Another person, or an agent on any computer.", |t| {
                &mut t.letters
            }),
            (
                "tell-work",
                IconName::HandHelping,
                "Computers work for each other",
                "A task begins here, or one elsewhere is over.",
                |t| &mut t.work,
            ),
            (
                "tell-system",
                IconName::Monitor,
                "While you are in another program",
                "Through the notifications of the system. Otherwise they only wait behind the bell.",
                |t| &mut t.system,
            ),
        ];
        let lines = all.into_iter().map(|(id, icon, label, about, part)| {
            let mut tells = self.look.tells;
            let on = *part(&mut tells);
            let press = cx.listener(move |this, on: &bool, _: &mut Window, cx| {
                let mut look = this.look;
                *part(&mut look.tells) = *on;
                this.set_look(look, cx);
            });
            let switch = Switch::new(id).small().checked(on).accessibility_label(label).on_click(press);
            let row = parts::row(SharedString::from(format!("{id}-row")), false);
            (format!("{label} {about} notification"), setting_line(row, icon, label, about, switch).into_any_element())
        });
        lines.collect()
    }
}
