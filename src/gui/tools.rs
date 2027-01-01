//! What the agents can reach besides the project, in the settings: MCP servers, the connectors of a Claude account, and plugins.

use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Mark};
use super::terminal::pty::Launch;
use super::{Front, Shell, pages, reach, start};
use crate::plugins::{self, Do, From, Plugin, Server, Stands};
use crate::providers::{self, Login};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    div, px,
};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

const CONNECTORS: &str = "https://claude.ai/settings/connectors";

type Found<T> = Option<Result<Vec<T>, String>>;

/// What is known of one login. Another one has others.
#[derive(Default)]
pub struct Tools {
    login: Option<Login>,
    servers: Found<Server>,
    plugins: Found<Plugin>,
    /// What can be installed, once somebody looked for that.
    offered: Found<Plugin>,
    /// What is being changed right now, by its name.
    busy: HashSet<String>,
    /// Counts up, so that an answer about another login is not taken for one about this.
    turn: u64,
}

impl Tools {
    #[cfg(feature = "gui-preview")]
    pub fn sample() -> Self {
        let server = |id: &str, name: &str, place: &str, from, stands| Server {
            id: id.into(),
            name: name.into(),
            place: place.into(),
            from,
            stands,
        };
        let plugin = |name: &str, about: &str, on| Plugin {
            id: format!("{name}@official"),
            name: name.into(),
            shop: "official".into(),
            about: about.into(),
            on,
            scope: "user".into(),
        };
        Self {
            servers: Some(Ok(vec![
                server("docs", "docs", "mcp.example.com", From::Own, Stands::Connected),
                server("tracker", "tracker", "tracker.example.com", From::Own, Stands::SignIn),
                server("claude.ai Calendar", "Calendar", "calendar.example.com", From::Connector, Stands::Connected),
                server("plugin:kinwire:kinwire", "kinwire", "kinwire", From::Plugin, Stands::Connected),
            ])),
            plugins: Some(Ok(vec![plugin("kinwire", "", true), plugin("reviewer", "", false)])),
            offered: Some(Ok(vec![
                plugin("formatter", "Keeps the code in one style", false),
                plugin("tests", "Writes tests for what changed", false),
            ])),
            ..Self::default()
        }
    }
}

/// A server that is being added.
pub struct NewServer {
    name: Entity<InputState>,
    what: Entity<InputState>,
    token: Entity<InputState>,
    problem: String,
    busy: bool,
}

/// A plugin that is being chosen.
pub struct NewPlugin {
    search: Entity<InputState>,
    /// The one the person is asked about.
    one: Option<Plugin>,
    problem: String,
    busy: bool,
}

/// Something that goes once the person says so.
#[derive(Debug, Clone, PartialEq)]
pub enum Gone {
    Server(Server),
    Plugin(Plugin),
    /// A cluster of one's computers, by its name.
    Cluster(String),
    /// Servers that run jobs, by their name.
    Jobs(String),
    /// An automation: what it is known by, and its name.
    Plan(String, String),
}

impl Gone {
    pub fn name(&self) -> &str {
        match self {
            Gone::Server(server) => &server.name,
            Gone::Plugin(plugin) => &plugin.name,
            Gone::Cluster(name) | Gone::Jobs(name) | Gone::Plan(_, name) => name,
        }
    }

    /// The page of the settings that it is on.
    pub fn page(&self) -> Option<&'static str> {
        match self {
            Gone::Server(_) | Gone::Plugin(_) => Some(super::settings::PLUGINS),
            Gone::Cluster(_) | Gone::Jobs(_) => Some(super::settings::CLUSTERS),
            Gone::Plan(..) => None,
        }
    }
}

#[cfg(feature = "gui-preview")]
impl NewServer {
    /// Without the token, and without the command, which can have a key in it.
    pub fn state(&self) -> String {
        format!("new server, {:?}", self.problem)
    }
}

#[cfg(feature = "gui-preview")]
impl NewPlugin {
    pub fn state(&self) -> String {
        format!("new plugin {:?}, {:?}", self.one.as_ref().map(|p| &p.id), self.problem)
    }
}

fn said(error: anyhow::Error) -> String {
    pages::sentence(&format!("{error:#}"))
}

impl Shell {
    fn tools_login(&self) -> Login {
        self.chats.tools.login.clone().unwrap_or(Login { provider: &providers::ALL[0], account: String::new() })
    }

    /// The project that counts, as some servers and plugins are only for one.
    fn tools_folder(&self) -> PathBuf {
        let folder = self.open_talk().map(|t| t.thread.folder.clone()).or_else(|| self.chats.draft.folder.clone());
        folder.filter(|f| f.is_dir()).or_else(std::env::home_dir).unwrap_or_else(|| "/".into())
    }

    /// Does this beside the window. Nothing of it is real while the window is only tried.
    fn with_tools<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Login, &std::path::Path, Option<&str>) -> anyhow::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (login, folder, path) = (self.tools_login(), self.tools_folder(), self.path.clone());
        let tries = self.chats.engine.stand_in.is_some();
        let done = cx.background_spawn(async move {
            anyhow::ensure!(!tries, "Nothing is changed in a preview");
            work(&login, &folder, path.as_deref())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            reach(&this, cx, |this, window, cx| {
                then(this, done, window, cx);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// Asks the agent what it has. That starts its servers for a moment, so only for whoever looks at them.
    pub(super) fn look_at_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        self.chats.tools.turn += 1;
        let turn = self.chats.tools.turn;
        self.with_tools(
            plugins::servers,
            move |this, found, _, _| {
                if this.chats.tools.turn == turn {
                    this.chats.tools.servers = Some(found.map_err(said));
                }
            },
            window,
            cx,
        );
        if plugins::has_plugins(&self.tools_login()) {
            self.with_tools(
                plugins::plugins,
                move |this, found, _, _| {
                    if this.chats.tools.turn == turn {
                        this.chats.tools.plugins = Some(found.map_err(said));
                    }
                },
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn change_plugin(&mut self, plugin: Plugin, what: Do, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chats.tools.busy.insert(plugin.id.clone()) {
            return;
        }
        let of = plugin.clone();
        self.with_tools(
            move |login, folder, path| plugins::change(login, folder, path, &plugin, what),
            move |this, done, window, cx| {
                this.chats.tools.busy.remove(&of.id);
                match done {
                    Ok(()) => {
                        if let Some(Ok(all)) = &mut this.chats.tools.plugins {
                            match what {
                                Do::Remove => all.retain(|p| (&p.id, &p.scope) != (&of.id, &of.scope)),
                                _ => all.iter_mut().filter(|p| p.id == of.id).for_each(|p| p.on = what == Do::Enable),
                            }
                        }
                        this.say(true, "It counts for sessions that start from now on".into());
                        this.look_at_tools(window, cx);
                    }
                    Err(error) => this.say(false, said(error)),
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn drop_tool(&mut self, gone: &Gone, window: &mut Window, cx: &mut Context<Self>) {
        self.front = None;
        if let Some(page) = gone.page() {
            self.open_settings_at(page, window, cx);
        }
        let server = match gone {
            Gone::Cluster(name) => return self.drop_cluster(name, window, cx),
            Gone::Jobs(name) => return self.drop_servers(name, cx),
            Gone::Plan(id, _) => return self.delete_plan(id, window, cx),
            Gone::Plugin(plugin) => return self.change_plugin(plugin.clone(), Do::Remove, window, cx),
            Gone::Server(server) => server.clone(),
        };
        let id = server.id.clone();
        self.with_tools(
            move |login, folder, path| plugins::remove_server(login, folder, path, &id),
            move |this, done, _, _| match done {
                Ok(()) => {
                    if let Some(Ok(all)) = &mut this.chats.tools.servers {
                        all.retain(|s| s.id != server.id);
                    }
                    this.say(true, format!("{} is removed", server.name));
                }
                Err(error) => this.say(false, said(error)),
            },
            window,
            cx,
        );
    }

    /// Signs in to a server, which the agent does itself in a terminal, with the browser.
    fn sign_in_to_server(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let login = self.tools_login();
        // A project can name its servers, and one must not read as an option.
        let Some(program) = login.provider.path().filter(|_| !id.starts_with('-')) else { return };
        let mut args: Vec<OsString> = Vec::new();
        // Which account it is for, as the terminal knows nothing of that.
        let var = if login.provider.is_claude() { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" };
        if let Some(folder) = login.folder().ok().filter(|_| !login.account.is_empty()) {
            let mut one = OsString::from(format!("{var}="));
            one.push(folder);
            args.push(one);
        }
        args.push(program.into());
        args.extend(["mcp", "login", id].map(OsString::from));
        let launch = Launch { program: "/usr/bin/env".into(), args, folder: self.tools_folder(), path: self.path.clone() };
        self.front = None;
        self.open_session(launch, login.provider.icon, window, cx);
    }

    /// Each line with the words it is found by.
    pub(super) fn tool_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        let (tools, login) = (&self.chats.tools, self.tools_login());
        let mut out = Vec::new();
        let all: Vec<Login> = self.chats.agents.iter().flatten().map(|(l, _)| l.clone()).collect();
        let all: Vec<Login> = all.into_iter().filter(|l| plugins::has_servers(l) && l.provider.path().is_some()).collect();
        if all.len() > 1 {
            let (this, now) = (cx.weak_entity(), login.clone());
            let choose = parts::text_button("tools-of", login.name()).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                all.iter().cloned().fold(menu, |menu, login| {
                    let this = this.clone();
                    let item = PopupMenuItem::new(login.name()).agent(login.provider.icon).checked(login == now);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            let turn = this.chats.tools.turn;
                            this.chats.tools = Tools { login: Some(login.clone()), turn, ..Tools::default() };
                            this.look_at_tools(window, cx);
                        });
                    }))
                })
            });
            let about = "Each account has servers and plugins of its own.";
            let row = super::settings::setting_line(parts::row("tools-login", false), IconName::Bot, "Agent", about, choose);
            out.push((format!("agent account plugins {about}"), row.into_any_element()));
        }
        let head = |text: &'static str, about: &'static str| {
            let words = div().flex().flex_col().pt_2().pb_1();
            let words = words.child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(text));
            (
                format!("{text} {about}"),
                words.child(parts::muted(about).text_size(super::theme::letters(12.0))).into_any_element(),
            )
        };
        let add = |id: &'static str, label: &'static str, icon| parts::text_button(id, label).icon(icon);
        let line = |button: gpui_kit::component::button::Button| {
            div().flex().pt_1().ml(px(-parts::INSET)).child(button).into_any_element()
        };
        out.push(head("MCP servers", "Tools and data that the agent can use, from a program here or an address on the web."));
        let mut servers = Vec::new();
        match &tools.servers {
            None => {
                servers.push(("mcp servers".into(), parts::state(Mark::Works, "Trying each of them…").py_2().into_any_element()))
            }
            Some(Err(why)) => {
                servers.push(("mcp servers".into(), parts::state(Mark::Bad, why.clone()).py_2().into_any_element()))
            }
            Some(Ok(all)) => servers.extend(all.iter().filter(|s| s.from != From::Connector).map(|s| self.server_line(s, cx))),
        }
        out.extend(servers);
        let new = add("new-server", "Add a server…", IconName::Plus);
        let new = new.on_click(cx.listener(|this, _, window, cx| this.ask_for_server(window, cx)));
        out.push(("add mcp server".into(), line(new)));
        if !plugins::has_plugins(&login) {
            return out;
        }
        out.push(head(
            "Connectors",
            "They belong to your Claude account, such as Gmail or a calendar, and come along by themselves.",
        ));
        if let Some(Ok(all)) = &tools.servers {
            out.extend(all.iter().filter(|s| s.from == From::Connector).map(|s| self.server_line(s, cx)));
        }
        let manage = add("connectors", "Manage them on claude.ai", IconName::ExternalLink);
        out.push(("connectors claude.ai manage".into(), line(manage.on_click(|_, _, cx: &mut App| cx.open_url(CONNECTORS)))));
        out.push(head(
            "Plugins",
            "Commands, skills and servers in one package. They run with your rights, so take them only from people you trust.",
        ));
        match &tools.plugins {
            None => out.push(("plugins".into(), parts::state(Mark::Works, "Looking…").py_2().into_any_element())),
            Some(Err(why)) => out.push(("plugins".into(), parts::state(Mark::Bad, why.clone()).py_2().into_any_element())),
            Some(Ok(all)) => out.extend(all.iter().map(|p| self.plugin_line(p, cx))),
        }
        let new = add("new-plugin", "Find a plugin…", IconName::Search);
        let new = new.on_click(cx.listener(|this, _, window, cx| this.ask_for_plugin(window, cx)));
        out.push(("add find install plugin marketplace".into(), line(new)));
        out
    }

    fn server_line(&self, server: &Server, cx: &mut Context<Self>) -> (String, AnyElement) {
        let id = |what: &str| SharedString::from(format!("{what}-{}", server.id));
        let (sign, word) = match server.stands {
            Stands::Connected => (Mark::Good, "Connected"),
            Stands::SignIn => (Mark::Waits, "Needs a sign-in"),
            Stands::Failed => (Mark::Bad, "Does not answer"),
            Stands::Unknown => (Mark::Empty, "Not tried"),
        };
        let icon = if server.from == From::Plugin { IconName::Puzzle } else { IconName::Plug };
        let mut row = parts::row(id("server"), false)
            .min_h(px(36.0))
            .child(parts::lead(parts::icon(icon)))
            .child(div().flex_none().max_w(px(180.0)).truncate().child(server.name.clone()))
            .child(parts::muted(server.place.clone()).flex_1().min_w_0().truncate())
            .child(parts::state(sign, word).flex_none());
        if server.stands == Stands::SignIn {
            let to = server.id.clone();
            let go = parts::text_button(id("sign-in"), "Sign in…");
            row = row.child(go.on_click(cx.listener(move |this, _, window, cx| this.sign_in_to_server(&to, window, cx))));
        }
        if server.from == From::Own {
            let gone = Gone::Server(server.clone());
            row = row.child(self.away_button(id("remove-server"), gone, cx));
        }
        (format!("{} {} {word} mcp server connector", server.name, server.place), row.test_support().into_any_element())
    }

    pub(super) fn away_button(&self, id: SharedString, gone: Gone, cx: &mut Context<Self>) -> AnyElement {
        let button = parts::icon_button(id, IconName::Trash, "Remove it");
        let button = button.on_click(cx.listener(move |this, _, window: &mut Window, cx| {
            this.front = Some(Front::Drop(gone.clone()));
            window.focus(&this.focus, cx);
            cx.notify();
        }));
        button.into_any_element()
    }

    fn plugin_line(&self, plugin: &Plugin, cx: &mut Context<Self>) -> (String, AnyElement) {
        let id = |what: &str| SharedString::from(format!("{what}-{}-{}", plugin.id, plugin.scope));
        let busy = self.chats.tools.busy.contains(&plugin.id);
        let to = plugin.clone();
        let switch =
            Switch::new(id("plugin-on")).small().checked(plugin.on).disabled(busy).accessibility_label(plugin.name.clone());
        let switch = switch.on_click(cx.listener(move |this, on: &bool, window, cx| {
            this.change_plugin(to.clone(), if *on { Do::Enable } else { Do::Disable }, window, cx);
        }));
        let scope = if plugin.scope == "user" { "" } else { ", only in this project" };
        let row = parts::row(id("plugin"), false)
            .min_h(px(36.0))
            .child(parts::lead(parts::icon(IconName::Puzzle)))
            .child(div().flex_none().max_w(px(220.0)).truncate().child(plugin.name.clone()))
            .child(parts::muted(format!("{}{scope}", plugin.shop)).flex_1().min_w_0().truncate())
            .children(busy.then(|| parts::mark(Mark::Works)))
            .child(self.away_button(id("remove-plugin"), Gone::Plugin(plugin.clone()), cx))
            .child(div().flex_none().child(switch));
        (format!("{} {} plugin", plugin.name, plugin.shop), row.test_support().into_any_element())
    }

    fn ask_for_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("For example docs"));
        let what = cx.new(|cx| InputState::new(window, cx).placeholder("https://… or npx -y some-server"));
        let token = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Only if it asks for one"));
        for field in [&name, &what, &token] {
            cx.subscribe_in(field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_server(window, cx);
                }
            })
            .detach();
        }
        name.update(cx, |name, cx| name.focus(window, cx));
        self.front = Some(Front::Server(NewServer { name, what, token, problem: String::new(), busy: false }));
        cx.notify();
    }

    fn add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Server(new)) = &mut self.front else { return };
        if new.busy {
            return;
        }
        (new.busy, new.problem) = (true, String::new());
        let [name, what, token] = [&new.name, &new.what, &new.token].map(|field| field.read(cx).value().to_string());
        let called = name.trim().to_string();
        self.with_tools(
            move |login, _, path| plugins::add_server(login, path, &name, &what, &token),
            move |this, done, window, cx| match (done, &mut this.front) {
                (Ok(()), _) => {
                    this.say(true, format!("{called} is added. It counts for sessions that start from now on"));
                    this.chats.tools.servers = None;
                    if matches!(this.front, Some(Front::Server(_))) {
                        this.front = None;
                        this.open_settings_at(super::settings::PLUGINS, window, cx);
                    }
                    this.look_at_tools(window, cx);
                }
                (Err(error), Some(Front::Server(new))) => (new.busy, new.problem) = (false, said(error)),
                (Err(error), _) => this.say(false, said(error)),
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn wrong(problem: &str) -> Option<Div> {
        (!problem.is_empty()).then(|| {
            let line = div().flex().items_start().gap_2().pt_3().child(div().pt(px(4.0)).child(parts::mark(Mark::Bad)));
            line.child(div().flex_1().min_w_0().child(problem.to_string()))
        })
    }

    pub(super) fn server_dialog(&self, new: &NewServer, cx: &mut Context<Self>) -> Div {
        let label = |text: &'static str| parts::muted(text).text_size(super::theme::letters(12.0)).pt_4().pb_1();
        let about = format!(
            "{} can use it in every project. A command runs on this computer with your rights.",
            self.tools_login().name()
        );
        let add = parts::primary_button("add-server", if new.busy { "One moment…" } else { "Add server" }).disabled(new.busy);
        let add = add.on_click(cx.listener(|this, _, window, cx| this.add_server(window, cx)));
        div()
            .flex()
            .flex_col()
            .child(parts::muted(about))
            .child(label("Name"))
            .child(Input::new(&new.name).id("server-name").aria_label("Name"))
            .child(label("Address, or the command that starts it"))
            .child(Input::new(&new.what).id("server-what").aria_label("Address or command"))
            .child(label("Token"))
            .child(Input::new(&new.token).id("server-token").aria_label("Token"))
            .children(Self::wrong(&new.problem))
            .child(div().flex().justify_end().pt_6().child(add))
    }

    fn ask_for_plugin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search, or write owner/name to add a marketplace"));
        cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add_shop(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        search.update(cx, |search, cx| search.focus(window, cx));
        self.front = Some(Front::Plugin(NewPlugin { search, one: None, problem: String::new(), busy: false }));
        self.look_at_offers(window, cx);
        cx.notify();
    }

    fn look_at_offers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        let turn = self.chats.tools.turn;
        self.with_tools(
            |login, _, path| plugins::offered(login, path),
            move |this, found, _, _| {
                if this.chats.tools.turn == turn {
                    this.chats.tools.offered = Some(found.map_err(said));
                }
            },
            window,
            cx,
        );
    }

    /// The marketplace that the search names, as `owner/name`.
    fn shop_named(&self, cx: &App) -> Option<String> {
        let Some(Front::Plugin(new)) = &self.front else { return None };
        super::talk::hub::name_in(&new.search.read(cx).value())
    }

    fn add_shop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shop) = self.shop_named(cx) else { return };
        let Some(Front::Plugin(new)) = &mut self.front else { return };
        if new.busy {
            return;
        }
        (new.busy, new.problem) = (true, String::new());
        self.with_tools(
            move |login, _, path| plugins::add_shop(login, path, &shop).map(|()| shop),
            |this, done, window, cx| {
                let Some(Front::Plugin(new)) = &mut this.front else { return };
                new.busy = false;
                match done {
                    Ok(shop) => {
                        // What it offers is shown under its own name.
                        let name = shop.split('/').nth(1).unwrap_or_default().to_string();
                        new.search.clone().update(cx, |search, cx| search.set_value(name, window, cx));
                        this.chats.tools.offered = None;
                        this.look_at_offers(window, cx);
                    }
                    Err(error) => new.problem = said(error),
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Plugin(new)) = &mut self.front else { return };
        let Some(plugin) = new.one.clone().filter(|_| !new.busy) else { return };
        (new.busy, new.problem) = (true, String::new());
        let name = plugin.name.clone();
        self.with_tools(
            move |login, folder, path| plugins::change(login, folder, path, &plugin, Do::Install),
            move |this, done, window, cx| match (done, &mut this.front) {
                (Ok(()), _) => {
                    this.say(true, format!("{name} is installed. It counts for sessions that start from now on"));
                    if matches!(this.front, Some(Front::Plugin(_))) {
                        this.front = None;
                        this.open_settings_at(super::settings::PLUGINS, window, cx);
                    }
                    this.look_at_tools(window, cx);
                }
                (Err(error), Some(Front::Plugin(new))) => (new.busy, new.problem) = (false, said(error)),
                (Err(error), _) => this.say(false, said(error)),
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn plugin_dialog(&self, new: &NewPlugin, cx: &mut Context<Self>) -> Div {
        const MOST: usize = 60;
        let page = div().flex().flex_col();
        if let Some(one) = &new.one {
            let about = format!(
                "It comes from the marketplace {}. A plugin runs programs on this computer with your rights and can read what the \
                 agent reads, so install it only if you trust who made it.",
                one.shop
            );
            let back = parts::text_button("other-plugin", "Back").disabled(new.busy).on_click(cx.listener(|this, _, _, cx| {
                if let Some(Front::Plugin(new)) = &mut this.front {
                    (new.one, new.problem) = (None, String::new());
                }
                cx.notify();
            }));
            let go = parts::primary_button("install", if new.busy { "One moment…" } else { "Install" }).disabled(new.busy);
            let go = go.on_click(cx.listener(|this, _, window, cx| this.install(window, cx)));
            let name = div().font_weight(gpui_kit::FontWeight::MEDIUM).child(one.name.clone());
            let words = page.child(name).child(div().pt_1().child(one.about.clone())).child(parts::muted(about).pt_3());
            let foot = div().flex().justify_end().gap_2().pt_6().child(back).child(go);
            return words.children(Self::wrong(&new.problem)).child(foot);
        }
        let wanted = new.search.read(cx).value().to_lowercase();
        let words: Vec<&str> = wanted.split_whitespace().collect();
        let fits = |p: &&Plugin| {
            let text = format!("{} {} {}", p.name, p.shop, p.about).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        let mut found: Vec<&Plugin> = match &self.chats.tools.offered {
            Some(Ok(all)) => all.iter().filter(fits).collect(),
            _ => Vec::new(),
        };
        // Its name is what one mostly looks for.
        found.sort_by_key(|p| !words.iter().all(|w| p.name.to_lowercase().contains(w)));
        let all = found.len();
        let rows = found.into_iter().take(MOST).map(|plugin| {
            let one = plugin.clone();
            let row = parts::row(SharedString::from(format!("offer-{}", plugin.id)), false);
            let row = row.child(parts::lead(parts::icon(IconName::Puzzle)));
            let row = row.child(div().flex_none().max_w(px(200.0)).truncate().child(plugin.name.clone()));
            let row = row.child(parts::muted(plugin.about.clone()).flex_1().min_w_0().truncate());
            let row = row.on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                if let Some(Front::Plugin(new)) = &mut this.front {
                    (new.one, new.problem) = (Some(one.clone()), String::new());
                }
                window.focus(&this.focus, cx);
                cx.notify();
            }));
            row.test_support().into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        let shop = self.shop_named(cx).map(|shop| {
            let label = if new.busy { "One moment…".to_string() } else { format!("Add the marketplace {shop}") };
            let add = parts::text_button("add-shop", label).icon(IconName::Plus).disabled(new.busy);
            div()
                .flex()
                .ml(px(-parts::INSET))
                .pt_2()
                .child(add.on_click(cx.listener(|this, _, window, cx| this.add_shop(window, cx))))
        });
        let note = match &self.chats.tools.offered {
            None => Some("Looking at what there is…".to_string()),
            Some(Err(why)) => Some(why.clone()),
            Some(Ok(_)) if all > MOST => Some(format!("{} more. Search to see them", all - MOST)),
            Some(Ok(_)) if all == 0 && shop.is_none() => Some("No plugin is called that in the marketplaces you have".into()),
            _ => None,
        };
        let list = div().id("offers").flex().flex_col().max_h(px(360.0)).overflow_y_scroll().px_2().mx(px(-8.0)).pt_2();
        page.child(Input::new(&new.search).id("plugin-search").aria_label("Search plugins"))
            .children(shop)
            .child(list.children(rows))
            .children(note.map(|n| parts::muted(n).pt_2()))
            .children(Self::wrong(&new.problem))
    }

    /// What is lost with it.
    pub(super) fn drop_words(&self, gone: &Gone) -> String {
        let place = start::short(&self.tools_folder());
        match gone {
            Gone::Server(_) => "The agent can no longer use it, and a sign-in to it is forgotten as well.".into(),
            Gone::Plugin(p) if p.scope == "user" => "Its commands, skills and servers go with it, in every project.".into(),
            Gone::Plugin(_) => format!("Its commands, skills and servers go with it, in {place}."),
            Gone::Cluster(_) => "Its computers stay paired, and only no longer count as one.".into(),
            Gone::Jobs(_) => "Sessions can no longer run jobs there. Nothing changes on the servers.".into(),
            Gone::Plan(..) => "It begins no more sessions. Those it began stay.".into(),
        }
    }
}
