//! The settings, in a window in front of everything: kinds of settings at the left, with a search above them.

use super::agents::Standing;
use super::layers::small_icon;
use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts;
use super::{Front, Shell, motion, signs, theme};
use crate::ipc::Request;
use crate::node::Overview;
use crate::providers::{self, Login};
use crate::switch;
use crate::tui::view::{self, Setting};
use crate::tui::{Act, Row, Set, Tab};
use crate::wire::now;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    div, point,
    prelude::FluentBuilder as _,
    px,
};

pub struct Sheet {
    pub search: Entity<InputState>,
    /// The kind that is open, by its name.
    kind: &'static str,
    /// The environment whose page is open.
    pub room: Option<String>,
    scroll: ScrollHandle,
}

/// A setting as it is drawn, and the words it is found by.
struct Line {
    words: String,
    element: AnyElement,
}

type Kind = (&'static str, IconName, Vec<Line>);

const WINDOW: &str = "Window";
const COMPUTERS: &str = "Computers";
const ENVIRONMENTS: &str = "Environments";
pub const AGENTS: &str = "Agents";
pub const ACCOUNTS: &str = "Accounts";
pub const PLUGINS: &str = "Plugins";
const NOTIFICATIONS: &str = "Notifications";

/// The kind a setting belongs to. The overview in the terminal has them all below each other.
fn kind_of(set: &Set) -> (&'static str, IconName) {
    match set {
        Set::Device | Set::Person | Set::Network => ("This computer", IconName::Laptop),
        Set::Remote | Set::Limits | Set::AccountSwitch | Set::AccountSpares | Set::AccountModels => (ACCOUNTS, IconName::Gauge),
        Set::Room(_) | Set::AddRoom => (ENVIRONMENTS, IconName::Folder),
        Set::Help | Set::HelpAfter => (COMPUTERS, IconName::Network),
        Set::Level | Set::Locks | Set::LockMinutes | Set::LockScope => (AGENTS, IconName::Bot),
        Set::Quiet | Set::Receipts | Set::KeepDays | Set::Forget => ("Messages", IconName::Mail),
        Set::Coauthor | Set::CoauthorHours | Set::Me | Set::Credit(_) => ("Co-authors", IconName::Users),
    }
}

/// What a setting is, what it means, and at the right how it stands.
pub(super) fn setting_line(
    row: Stateful<Div>,
    icon: IconName,
    label: &str,
    about: &'static str,
    value: impl IntoElement,
) -> Stateful<Div> {
    let words = div().flex().flex_col().flex_1().min_w_0().child(label.to_string());
    let words = words.when(!about.is_empty(), |w| w.child(parts::muted(about).text_size(px(12.0)).line_height(px(17.0))));
    // The icon stands beside the label, also where more lines are below that.
    let sign = parts::lead(parts::icon(icon)).h(px(20.0)).when(!about.is_empty(), |sign| sign.self_start());
    row.py_2().child(sign).child(words).child(div().flex_none().pl_4().child(value))
}

/// A menu at the right of a line, whose words and arrow end where everything else there does.
pub(super) fn at_end(button: impl IntoElement) -> gpui_kit::Div {
    div().mr(px(-parts::INSET)).child(button)
}

impl Sheet {
    /// Goes to the page of an environment, or back to all of them.
    pub fn show_room(&mut self, room: Option<String>) {
        (self.kind, self.room) = (ENVIRONMENTS, room);
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    #[cfg(feature = "gui-preview")]
    pub fn state(&self) -> String {
        format!("settings: {}{}", self.kind, self.room.as_ref().map(|r| format!(" #{r}")).unwrap_or_default())
    }
}

impl Shell {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.front, Some(Front::Settings(_))) {
            return self.back(window, cx);
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        cx.subscribe_in(&search, window, |this, _, event, _, cx| {
            if let (InputEvent::Change, Some(Front::Settings(sheet))) = (event, &this.front) {
                sheet.scroll.set_offset(point(px(0.0), px(0.0)));
                cx.notify();
            }
        })
        .detach();
        search.update(cx, |search, cx| search.focus(window, cx));
        self.look_at_agents(cx);
        self.look_for_logins(cx);
        self.look_at_github(cx);
        if self.brain.usage.is_none() {
            self.act(|_| vec![Act::Usage], window, cx);
        }
        self.brain.layers.clear();
        self.front = Some(Front::Settings(Sheet { search, kind: WINDOW, room: None, scroll: ScrollHandle::new() }));
        cx.notify();
    }

    /// Opens them at one of their kinds.
    pub(super) fn open_settings_at(&mut self, kind: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.front, Some(Front::Settings(_))) {
            self.front = None;
            self.open_settings(window, cx);
        }
        if let Some(Front::Settings(sheet)) = &mut self.front {
            (sheet.kind, sheet.room) = (kind, None);
        }
        cx.notify();
    }

    /// What only this window has.
    fn window_lines(&self, cx: &mut Context<Self>) -> Vec<Line> {
        let line = |id: &'static str, icon, label: &str, about: &'static str, value: AnyElement| Line {
            words: format!("{label} {about}"),
            element: setting_line(parts::row(id, false), icon, label, about, value).into_any_element(),
        };
        let (this, look) = (cx.weak_entity(), self.look);
        let shade = Button::new("set-light").ghost().small().label(look.shade.name()).dropdown_caret(true).dropdown_menu(
            move |menu, _, _| {
                theme::Shade::ALL.into_iter().fold(menu, |menu, shade| {
                    let this = this.clone();
                    let set = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                        let _ = this.update(cx, |this, cx| this.set_look(theme::Look { shade, ..this.look }, cx));
                    };
                    menu.item(PopupMenuItem::new(shade.name()).checked(shade == look.shade).on_click(set))
                })
            },
        );
        let switch =
            |id: &'static str, label: &'static str, on: bool, set: fn(&mut theme::Look, bool), cx: &mut Context<Self>| {
                let press = cx.listener(move |this, on: &bool, _: &mut Window, cx| {
                    let mut look = this.look;
                    set(&mut look, *on);
                    this.set_look(look, cx);
                });
                Switch::new(id).small().checked(on).accessibility_label(label).on_click(press).into_any_element()
            };
        let colored = switch("set-colored", "Colours in terminals", look.colored, |l, on| l.colored = on, cx);
        let color = switch("set-color", "Colours", look.color, |l, on| l.color = on, cx);
        let remote = switch("set-remote", "Remote Control in chats", look.remote, |l, on| l.remote = on, cx);
        let browser = switch("set-browser", "Browser for agents", look.browser, |l, on| l.browser = on, cx);
        let clear = super::browser::clear_button(cx);
        let browser = div().flex().items_center().gap_2().child(clear).child(browser).into_any_element();
        let details = switch("set-details", "Commands and thinking", look.details, |l, on| l.details = on, cx);
        let mut lines = vec![
            line("look-light", IconName::SunMoon, "Look", "", at_end(shade).into_any_element()),
            line(
                "look-details",
                IconName::Brain,
                "Commands and thinking",
                "The last commands and thoughts of a turn stay in sight once it is over. Without this, they are behind “Worked for”.",
                details,
            ),
            line(
                "look-remote",
                IconName::Radio,
                "Remote Control in chats",
                "Claude sessions of this window also show up in the Claude app and on claude.ai, where you can go on with them.",
                remote,
            ),
            line(
                "look-browser",
                IconName::Globe,
                "Browser for agents",
                "Agents can open and use pages in a browser beside their session. It is apart from your own, and needs Chrome, Chromium, \
                 Edge or Brave on this computer.",
                browser,
            ),
            line(
                "look-color",
                IconName::Palette,
                "Colours",
                "For code, errors, and the signs that say how something stands.",
                color,
            ),
            line(
                "look-colored",
                IconName::SquareTerminal,
                "Colours in terminals",
                "Shows what agents draw in a terminal in their own colours. Off, it is grey.",
                colored,
            ),
        ];
        if theme::HAS_GLASS {
            let glass = switch("set-glass", "Glass", look.glass, |l, on| l.glass = on, cx);
            let about = "What is behind the window shows through, blurred. The Mac’s “Reduce transparency” turns it off too.";
            lines.push(line("look-glass", IconName::Sparkles, "Glass", about, glass));
        }
        lines
    }

    /// The computers it is paired with, to rename them and everything else one can do with them.
    fn computer_lines(&self, d: &Overview, cx: &mut Context<Self>) -> Vec<Line> {
        let mut lines: Vec<Line> = Vec::new();
        for p in &d.peers {
            let (sign, word) = super::overview::computer_state(p);
            let whose = if p.mine { "Yours".to_string() } else { p.person.clone() };
            let (name, row) = (p.name.clone(), Row::Computer(p.name.clone()));
            let rename = parts::text_button(SharedString::from(format!("set-rename-{name}")), "Rename…").icon(IconName::Pencil);
            let to = name.clone();
            let rename = rename.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.rename_computer(Some(&to), window, cx);
            }));
            let line = parts::row(SharedString::from(format!("set-computer-{name}")), false)
                .child(parts::lead(parts::icon(if p.mine { IconName::Laptop } else { IconName::UserRound })))
                .child(div().flex_none().child(name.clone()))
                .child(parts::muted(whose.clone()).flex_none())
                .child(parts::state(sign, word).flex_1())
                .child(rename)
                .child(small_icon(IconName::ChevronRight))
                .on_click(cx.listener(move |this, _, window, cx| this.open_row_menu(row.clone(), window, cx)))
                .test_support();
            lines.push(Line { words: format!("{name} {whose} computer rename unpair pause"), element: line.into_any_element() });
        }
        let add = parts::text_button("set-add-computer", "Add computer").icon(IconName::Plus);
        let add = add.on_click(cx.listener(|this, _, window, cx| {
            this.act(
                |brain| {
                    brain.layers.push(brain.add_computer());
                    Vec::new()
                },
                window,
                cx,
            );
            this.focus_front(window, cx);
            cx.notify();
        }));
        let line = div().flex().pt_1().ml(px(-parts::INSET)).child(add);
        lines.push(Line { words: "add pair another computer code".into(), element: line.into_any_element() });
        lines
    }

    fn set_line(&self, d: &Overview, set: &Set, cx: &mut Context<Self>) -> Option<Line> {
        let row = Row::Set(set.clone());
        let Setting { label, value, .. } = view::setting(&self.brain, d, set, 200)?;
        let (about, icon) = (view::about_setting(set), signs::of_setting(set));
        let words = format!("{label} {about} {value}");
        let id = SharedString::from(format!("set-{set:?}"));
        let line = parts::row(SharedString::from(format!("{id}-row")), false);
        let element = match set {
            Set::Receipts | Set::Credit(_) => {
                let on = match set {
                    Set::Credit(computer) => d.credits.iter().any(|c| c.computer == *computer && c.allowed),
                    _ => d.settings.receipts,
                };
                let to = set.clone();
                let switch = Switch::new(id).small().checked(on).accessibility_label(label.clone());
                let press = cx.listener(move |this, _: &bool, window, cx| this.change(to.clone(), 1, window, cx));
                setting_line(line, icon, &label, about, switch.on_click(press))
            }
            _ if self.brain.values(set).is_some() => {
                let (names, now) = self.brain.values(set).unwrap_or_default();
                let (this, to) = (cx.weak_entity(), set.clone());
                let button = Button::new(id).ghost().small().label(super::pages::sentence(&value)).dropdown_caret(true);
                let button = button.dropdown_menu(move |menu, _, _| {
                    names.iter().enumerate().fold(menu, |menu, (n, name)| {
                        let (this, to) = (this.clone(), to.clone());
                        menu.item(PopupMenuItem::new(name.clone()).checked(n == now).on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.set_to(to.clone(), n, window, cx));
                        }))
                    })
                });
                setting_line(line, icon, &label, about, at_end(button))
            }
            _ => {
                let shown = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .max_w(px(240.0))
                    .text_color(theme::muted())
                    .child(div().min_w_0().truncate().child(value.clone()))
                    .child(small_icon(IconName::ChevronRight));
                let press = cx.listener(move |this, _, window: &mut Window, cx| this.open_row(row.clone(), window, cx));
                setting_line(parts::row(id, false).on_click(press), icon, &label, about, parts::told("value", shown, value))
            }
        };
        Some(Line { words, element: element.test_support().into_any_element() })
    }

    /// Accounts that can take work here, from the same look as the Agents page.
    fn spare_keys(&self, spares: &str) -> Vec<String> {
        let mut keys = Vec::new();
        if let Some(all) = &self.chats.agents {
            for (login, stands) in all {
                match stands {
                    Standing::Connected | Standing::Alone => keys.push(login.key()),
                    Standing::Models(n) if *n > 0 => {
                        // Those the window knows already, as asking for them takes a moment and this is drawn often.
                        let known = self.chats.logins.iter().flatten().filter(|l| l.provider == login.provider && l.ready());
                        keys.extend(known.map(Login::key));
                    }
                    _ => {}
                }
            }
        } else {
            keys = switch::logins_here();
        }
        if spares.trim() != "none" {
            for name in spares.split_whitespace() {
                let key = if name == "usual" { String::new() } else { name.into() };
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    fn plan_used(&self, key: &str) -> Option<f64> {
        let device = self.brain.data.as_ref()?.device.as_str();
        let usage = self.brain.usage.as_ref()?;
        let plans = &usage.iter().find(|(computer, _)| computer == device)?.1.plans;
        let plan = plans.iter().find(|plan| plan.login == key)?;
        switch::plan_used(plan, now())
    }

    fn spare_lines(&self, spares: &str, cx: &mut Context<Self>) -> Vec<Line> {
        let mut lines = Vec::new();
        let about = view::about_setting(&Set::AccountSpares);
        let head = parts::section("May take over").into_any_element();
        lines.push(Line { words: format!("spare accounts may take over {about}"), element: head });
        if self.chats.agents.is_none() {
            let line = parts::muted("Looking for accounts…").py_2().into_any_element();
            lines.push(Line { words: "looking for accounts".into(), element: line });
            return lines;
        }
        let keys = self.spare_keys(spares);
        if keys.is_empty() {
            let line = parts::muted("No account is signed in here.").py_2().into_any_element();
            lines.push(Line { words: "no account signed in".into(), element: line });
            return lines;
        }
        for key in keys {
            let login = providers::parse(&key).ok();
            let name = login.as_ref().map(Login::name).unwrap_or_else(|| key.clone());
            let used = self.plan_used(&key).map(|used| format!("{used:.0}%"));
            let on = switch::spare_on(spares, &key);
            let id = if key.is_empty() { "claude".to_string() } else { key.clone() };
            let to = key.clone();
            let press = cx.listener(move |this, _: &bool, window, cx| this.toggle_spare(to.clone(), window, cx));
            let switch = Switch::new(SharedString::from(format!("spare-{id}")))
                .small()
                .checked(on)
                .accessibility_label(name.clone())
                .on_click(press);
            let mut row = parts::row(SharedString::from(format!("spare-row-{id}")), false).py_2();
            if let Some(login) = &login {
                row = row.child(parts::agent_icon(login.provider.icon));
            }
            row = row.child(div().flex_1().min_w_0().truncate().child(name.clone()));
            if let Some(used) = &used {
                row = row.child(parts::muted(used.clone()).flex_none());
            }
            row = row.child(div().flex_none().pl_4().child(switch));
            let words = format!("{name} {key} spare account take over {}", used.unwrap_or_default());
            lines.push(Line { words, element: row.test_support().into_any_element() });
        }
        lines
    }

    fn toggle_spare(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spares) = self.brain.data.as_ref().map(|d| d.settings.account_spares.clone()) else { return };
        let all = self.spare_keys(&spares);
        let mut on: Vec<String> = all.iter().filter(|here| switch::spare_on(&spares, here)).cloned().collect();
        match on.iter().position(|here| here == &key) {
            Some(at) => {
                on.remove(at);
            }
            None => on.push(key),
        }
        let value = switch::store_spares(on.iter().map(String::as_str), &all);
        let done = match value.as_str() {
            "" => "Every other account here may be used when switching".into(),
            "none" => "No other account may be used when switching".into(),
            names => format!("Spares: {names}"),
        };
        self.act(
            |_| vec![Act::Call(Request::Configure { key: "account-spares".into(), value: value.clone() }, done.clone())],
            window,
            cx,
        );
    }

    fn kinds(&self, cx: &mut Context<Self>) -> Vec<Kind> {
        let mut kinds: Vec<Kind> = vec![(WINDOW, IconName::LayoutDashboard, self.window_lines(cx))];
        let Some(data) = self.brain.data.clone() else { return kinds };
        let d = &data;
        let spares = d.settings.account_spares.clone();
        for row in self.brain.rows_of(Tab::Settings) {
            let Row::Set(set) = row else { continue };
            let (name, icon) = kind_of(&set);
            let extra = match &set {
                Set::Room(room) => self
                    .room_line(room, cx)
                    .map(|element| Line { words: format!("{room} environment room folder"), element })
                    .into_iter()
                    .collect(),
                Set::AccountSpares => self.spare_lines(&spares, cx),
                _ => self.set_line(d, &set, cx).into_iter().collect(),
            };
            for line in extra {
                match kinds.iter_mut().find(|(known, ..)| *known == name) {
                    Some((.., lines)) => lines.push(line),
                    None => kinds.push((name, icon, vec![line])),
                }
            }
        }
        // What is set for all of them stands below them.
        let sets = kinds.iter().position(|(name, ..)| *name == COMPUTERS).map(|at| kinds.remove(at).2).unwrap_or_default();
        let about = "For sessions that begin here by themselves. They then ask you on this computer.";
        let mode = setting_line(
            parts::row("look-help-mode", false),
            IconName::Hand,
            "What they may do without asking",
            about,
            self.help_mode_menu(cx),
        );
        let about = "You and your agents write to this computer by its name, and this agent answers. Its session begins by itself when \
            something comes. Only your own computers reach it.";
        let contact = setting_line(
            parts::row("set-contact", false),
            IconName::MessageCircle,
            "Agent for messages",
            about,
            self.contact_menu(cx),
        );
        let contact = Line { words: format!("Agent for messages {about} contact"), element: contact.into_any_element() };
        let mode = (d.settings.help == "asked" || d.settings.help == "idle" || !d.settings.contact.is_empty())
            .then(|| Line { words: format!("What they may do without asking {about}"), element: mode.into_any_element() });
        let lines = self.computer_lines(d, cx).into_iter().chain(Some(contact)).chain(sets).chain(mode).collect();
        kinds.insert(2.min(kinds.len()), (COMPUTERS, IconName::Network, lines));
        // First who can work here, and below that what counts for all of them.
        if let Some((.., rules)) = kinds.iter_mut().find(|(name, ..)| *name == AGENTS) {
            let mut lines: Vec<Line> = self.agent_lines(cx).into_iter().map(|(words, element)| Line { words, element }).collect();
            let head = parts::section("How they work together").into_any_element();
            lines.push(Line { words: String::new(), element: head });
            lines.append(rules);
            *rules = lines;
        }
        if let Some((.., lines)) = kinds.iter_mut().find(|(name, ..)| *name == ACCOUNTS) {
            let keys = self.key_lines(cx).into_iter().map(|(words, element)| Line { words, element });
            let head = parts::section("Plans").into_any_element();
            // First, as the rest is long.
            lines.splice(0..0, keys.chain([Line { words: String::new(), element: head }]));
        }
        let hub = self.github_lines(cx).into_iter().map(|(words, element)| Line { words, element }).collect();
        kinds.push(("GitHub", IconName::GitPullRequest, hub));
        let tools = self.tool_lines(cx).into_iter().map(|(words, element)| Line { words, element }).collect();
        let at = kinds.iter().position(|(name, ..)| *name == AGENTS).map_or(kinds.len(), |at| at + 1);
        kinds.insert(at, (PLUGINS, IconName::Plug, tools));
        let tells = self.tell_lines(cx).into_iter().map(|(words, element)| Line { words, element }).collect();
        kinds.insert(1, (NOTIFICATIONS, IconName::Bell, tells));
        kinds
    }

    pub(super) fn settings_sheet(&self, sheet: &Sheet, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let wanted = sheet.search.read(cx).value().to_lowercase();
        let wanted: Vec<&str> = wanted.split_whitespace().collect();
        let searches = !wanted.is_empty();
        let kinds = self.kinds(cx);
        let tabs: Vec<_> = kinds
            .iter()
            .map(|(name, icon, _)| {
                let name = *name;
                let press = cx.listener(move |this, _, window: &mut Window, cx| {
                    if let Some(Front::Settings(sheet)) = &mut this.front {
                        (sheet.kind, sheet.room) = (name, None);
                        sheet.scroll.set_offset(point(px(0.0), px(0.0)));
                        sheet.search.clone().update(cx, |search, cx| search.set_value("", window, cx));
                    }
                    if name == PLUGINS {
                        this.look_at_tools(window, cx);
                    }
                    cx.notify();
                });
                parts::side_row(SharedString::from(format!("kind-{name}")), parts::icon(*icon), name, false, press).test_support()
            })
            .collect();
        let at = kinds.iter().position(|(name, ..)| *name == sheet.kind).unwrap_or_default() as f32;
        let ground = div().absolute().left_0().right_0().h(px(30.0)).rounded(px(8.0)).bg(theme::selected());
        let ground = motion::follow(ground, "kind-ground", at, None, |g, at| g.top(px(at * 30.0)));
        let tabs = div().relative().flex().flex_col().when(!searches, |tabs| tabs.child(ground)).children(tabs);

        let fits = |line: &Line| {
            let words = line.words.to_lowercase();
            !words.is_empty() && wanted.iter().all(|w| words.contains(w))
        };
        let mut shown = Vec::new();
        let page = sheet.room.as_ref().filter(|_| !searches).map(|room| self.room_page(room, cx));
        let kinds = if page.is_some() { Vec::new() } else { kinds };
        if let (Some(page), Some(room)) = (page, &sheet.room) {
            let id = SharedString::from(format!("page-of-{room}"));
            shown.push(motion::come(div().flex().flex_none().flex_col().children(page), id, 0));
        }
        for (name, _, lines) in kinds {
            let whole = searches && wanted.iter().all(|w| name.to_lowercase().contains(w));
            let lines: Vec<AnyElement> = match searches {
                true => lines.into_iter().filter(|l| whole || fits(l)).map(|l| l.element).collect(),
                false if name == sheet.kind => lines.into_iter().map(|l| l.element).collect(),
                false => continue,
            };
            if !lines.is_empty() {
                let first = shown.is_empty();
                let head = parts::heading(name).text_size(px(15.0)).when(!first, |head| head.mt_4());
                let id = SharedString::from(format!("lines-{name}-{searches}"));
                shown.push(motion::come(div().flex().flex_none().flex_col().child(head).children(lines), id, 0));
            }
        }
        let nothing = shown.is_empty();
        let field = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.0))
            .pl_2()
            .mb_2()
            .rounded(px(8.0))
            .bg(theme::raised())
            .child(small_icon(IconName::Search))
            .child(Input::new(&sheet.search).id("search-settings").aria_label("Search settings").small().appearance(false));
        let close = parts::key_button("close-settings", IconName::X, "Close", &super::Back)
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let size = window.viewport_size();
        div()
            .id("settings")
            .occlude()
            .relative()
            .flex()
            .w((size.width - px(64.0)).min(px(880.0)))
            .h((size.height - px(64.0)).min(px(620.0)))
            .rounded(px(14.0))
            .bg(theme::pane())
            .shadow(theme::shadow())
            .overflow_hidden()
            .child(div().flex().flex_none().flex_col().w(px(208.0)).p_3().child(field).child(tabs))
            .child(
                div()
                    .id("settings-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&sheet.scroll)
                    .px_6()
                    .pt_3()
                    .pb_6()
                    .when(nothing, |list| list.child(parts::empty(IconName::Search, "No setting is called that", None)))
                    .children(shown),
            )
            .child(div().absolute().top(px(17.0)).right(px(24.0 - parts::ICON_INSET)).child(close))
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_a_kind_with_one_icon() {
        let sets = [Set::Device, Set::Network, Set::Remote, Set::Limits, Set::AddRoom, Set::Level, Set::Quiet, Set::Me];
        let mut icons = std::collections::HashMap::new();
        for set in sets {
            let (name, icon) = kind_of(&set);
            assert!(icons.insert(name, icon).is_none_or(|known| known == icon), "{name}");
        }
        assert_eq!(icons.len(), 6);
    }
}
