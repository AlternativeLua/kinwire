//! Clusters in the settings: several computers under one name, one model on several computers, and servers that run jobs.

use super::menu::{DropdownMenu as _, PopupMenuItem};
use super::parts::{self, Mark};
use super::{Front, Shell, pages, reach};
use crate::clusters::Cluster;
use crate::ipc::{self, Request};
use crate::machine::size;
use crate::providers;
use crate::servers::{self, Kind, Server, Stands};
use crate::tui::Act;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{BTreeSet, HashMap};

/// How long a code for several computers works, as one has to walk to each of them.
const MINUTES: i64 = 60;

type Pool = ((usize, u64), Vec<String>);

/// What was found when somebody looked at them last.
#[derive(Default)]
pub struct Found {
    servers: HashMap<String, Result<Stands, String>>,
    pool: Option<Result<Pool, String>>,
}

#[cfg(feature = "gui-preview")]
impl Found {
    pub fn sample() -> Self {
        let stands = Stands { nodes: 12, ready: 11, runs: 3, waits: 2 };
        let servers = [("lab", Ok(stands)), ("hpc", Err("Permission denied (publickey)".to_string()))];
        Self {
            servers: servers.into_iter().map(|(name, how)| (name.to_string(), how)).collect(),
            pool: Some(Ok(((3, 320 << 30), vec!["mlx-community/Qwen3-Coder-480B-4bit".into()]))),
        }
    }
}

/// A cluster that is made or changed.
pub struct Editing {
    /// One that is there keeps its name, as agents and presets know it by that.
    name: Result<String, Entity<InputState>>,
    on: BTreeSet<String>,
}

/// Computers that are added with one code.
pub struct Inviting {
    name: String,
    count: usize,
    /// The command for each of them, once there is one.
    command: Option<String>,
    busy: bool,
    problem: String,
}

/// Servers that are added.
pub struct Adding {
    slurm: bool,
    name: Entity<InputState>,
    place: Entity<InputState>,
    part: Entity<InputState>,
    /// The contexts that `kubectl` has here.
    contexts: Vec<String>,
    problem: String,
}

#[cfg(feature = "gui-preview")]
impl Inviting {
    pub fn state(&self) -> String {
        format!("invite {} to {}: {:?}", self.count, self.name, self.command)
    }
}

#[cfg(feature = "gui-preview")]
impl Adding {
    pub fn state(&self) -> String {
        format!("new servers, slurm: {}, {:?}", self.slurm, self.problem)
    }
}

fn said(error: anyhow::Error) -> String {
    pages::sentence(&format!("{error:#}"))
}

fn stands(how: &Stands) -> String {
    let nodes = match how.nodes {
        0 => String::new(),
        all => format!("{} of {all} nodes ready, ", how.ready),
    };
    pages::sentence(&format!("{nodes}{} running, {} waiting", how.runs, how.waits))
}

impl Shell {
    fn clusters(&self) -> Vec<Cluster> {
        self.brain.data.as_ref().map(|d| d.clusters.clone()).unwrap_or_default()
    }

    /// Asks all of them how they stand. Only for whoever looks at them, as it goes over the network.
    pub(super) fn look_at_clusters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chats.engine.stand_in.is_some() {
            return;
        }
        for server in self.chats.servers.clone() {
            let (path, name) = (self.path.clone(), server.name.clone());
            let found = cx.background_spawn(async move { servers::look(&server, path.as_deref()).map_err(said) });
            cx.spawn_in(window, async move |this, cx| {
                let found = found.await;
                reach(&this, cx, |this, _, cx| {
                    this.chats.clusters.servers.insert(name, found);
                    cx.notify();
                })
                .await;
            })
            .detach();
        }
        let pool = cx.background_spawn(async { providers::pool().map_err(said) });
        cx.spawn_in(window, async move |this, cx| {
            let pool = pool.await;
            reach(&this, cx, |this, _, cx| {
                this.chats.clusters.pool = Some(pool);
                cx.notify();
            })
            .await;
        })
        .detach();
    }

    /// Each line with the words it is found by.
    pub(super) fn cluster_lines(&self, cx: &mut Context<Self>) -> Vec<(String, AnyElement)> {
        let head = |text: &'static str, about: &'static str| {
            let words = div().flex().flex_col().pt_2().pb_1();
            let words = words.child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(text));
            (
                format!("{text} {about}"),
                words.child(parts::muted(about).text_size(super::theme::letters(12.0))).into_any_element(),
            )
        };
        let line = |button: gpui_kit::component::button::Button| {
            div().flex().pt_1().ml(px(-parts::INSET)).child(button).into_any_element()
        };
        let mut out = vec![head(
            "Your computers",
            "Several under one name. Work for a cluster goes to the computer in it that has the least to do.",
        )];
        let all = self.clusters();
        out.extend(all.iter().map(|c| self.cluster_line(c, cx)));
        let new = parts::text_button("new-cluster", "New cluster…").icon(IconName::Plus);
        let new = new.on_click(cx.listener(|this, _, window, cx| this.edit_cluster(None, window, cx)));
        out.push(("new cluster of computers".into(), line(new)));

        out.push(head(
            "One model on several computers",
            "exo joins the memory of computers in one network for a model that is too large for each of them. Agents here can then use it.",
        ));
        let (sign, words) = match &self.chats.clusters.pool {
            None => (Mark::Works, "Looking for exo…".to_string()),
            Some(Err(_)) => (Mark::Empty, "exo does not run on this computer".into()),
            Some(Ok(((count, memory), models))) => {
                let those = if *count == 1 { "1 computer".to_string() } else { format!("{count} computers") };
                let runs = match models.is_empty() {
                    true => "no model is started yet".to_string(),
                    false => format!("runs {}", models.join(", ")),
                };
                (Mark::Good, format!("{those}, {} of memory, {runs}", size(*memory, true)))
            }
        };
        let there = matches!(self.chats.clusters.pool, Some(Ok(_)));
        let row = parts::row("exo", false)
            .min_h(px(36.0))
            .child(parts::agent_icon(providers::icon("exo")))
            .child(parts::state(sign, words).flex_1().min_w_0())
            .when(there, |row| {
                let open = parts::text_button("open-exo", "Start a model…").icon(IconName::ExternalLink);
                row.child(open.on_click(|_, _, cx: &mut App| cx.open_url("http://localhost:52415")))
            });
        out.push(("exo model several computers memory".into(), row.test_support().into_any_element()));
        if !there {
            let how = "Install exo on each of them, in the same version, and start it. They find each other by themselves. A Mac and a Linux \
                       computer do not join each other. Only use it in a network you trust.";
            let site = parts::text_button("get-exo", "Get exo").icon(IconName::ExternalLink);
            let site = site.on_click(|_, _, cx: &mut App| cx.open_url("https://github.com/exo-explore/exo"));
            out.push((format!("exo {how}"), parts::muted(how).text_size(super::theme::letters(12.0)).pt_1().into_any_element()));
            out.push(("get install exo".into(), line(site)));
        }

        out.push(head(
            "Servers",
            "Kubernetes and Slurm. Add one to a session with “Add agent”, and its agent can run jobs there, with the same questions to you as \
             for any other command.",
        ));
        out.extend(self.chats.servers.iter().map(|s| self.server_row(s, cx)));
        let new = parts::text_button("new-servers", "Add servers…").icon(IconName::Plus);
        let new = new.on_click(cx.listener(|this, _, window, cx| this.ask_for_servers(window, cx)));
        out.push(("add servers kubernetes slurm kubectl hpc".into(), line(new)));
        out
    }

    fn cluster_line(&self, c: &Cluster, cx: &mut Context<Self>) -> (String, AnyElement) {
        let id = |what: &str| SharedString::from(format!("{what}-{}", c.name));
        let all = if c.computers.is_empty() { "No computers yet".to_string() } else { c.computers.join(", ") };
        let (edit, gone, invite) = (c.clone(), c.name.clone(), c.name.clone());
        let add = parts::text_button(id("invite-to"), "Add computers…");
        let add = add.on_click(cx.listener(move |this, _, window: &mut Window, cx| {
            let inviting = Inviting { name: invite.clone(), count: 2, command: None, busy: false, problem: String::new() };
            this.front = Some(Front::ClusterCode(inviting));
            window.focus(&this.focus, cx);
            cx.notify();
        }));
        let change = parts::icon_button(id("change-cluster"), IconName::Pencil, "Choose its computers");
        let change = change.on_click(cx.listener(move |this, _, window, cx| this.edit_cluster(Some(edit.clone()), window, cx)));
        let away = parts::icon_button(id("remove-cluster"), IconName::Trash, "Remove it. Its computers stay paired");
        let away = away.on_click(cx.listener(move |this, _, window, cx| {
            let done = format!("{gone} is gone. Its computers stay paired");
            this.act(|_| vec![Act::Call(Request::RemoveCluster { name: gone.clone() }, done)], window, cx);
        }));
        let row = parts::row(id("cluster"), false)
            .min_h(px(36.0))
            .child(parts::lead(parts::icon(IconName::Boxes)))
            .child(div().flex_none().child(c.name.clone()))
            .child(parts::muted(all.clone()).flex_1().min_w_0().truncate())
            .child(add)
            .child(change)
            .child(away);
        (format!("{} {all} cluster computers", c.name), row.test_support().into_any_element())
    }

    fn server_row(&self, s: &Server, cx: &mut Context<Self>) -> (String, AnyElement) {
        let id = |what: &str| SharedString::from(format!("{what}-{}", s.name));
        let (sign, words) = match self.chats.clusters.servers.get(&s.name) {
            None => (Mark::Works, "Looking…".to_string()),
            Some(Ok(how)) => (Mark::Good, stands(how)),
            Some(Err(why)) => (Mark::Bad, why.clone()),
        };
        let gone = s.name.clone();
        let away = parts::icon_button(id("remove-servers"), IconName::Trash, "Remove it here. Nothing changes on the servers");
        let away = away.on_click(cx.listener(move |this, _, _, cx| {
            let all: Vec<Server> = this.chats.servers.iter().filter(|s| s.name != gone).cloned().collect();
            this.keep_servers(all, cx);
        }));
        let row = parts::row(id("servers"), false)
            .py_2()
            .child(parts::lead(parts::icon(IconName::Server)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(s.name.clone()))
                    .child(parts::muted(s.place()).text_size(super::theme::letters(12.0)).truncate()),
            )
            .child(parts::state(sign, words.clone()).max_w(px(280.0)))
            .child(away);
        (format!("{} {} {words} servers cluster", s.name, s.place()), row.test_support().into_any_element())
    }

    fn keep_servers(&mut self, all: Vec<Server>, cx: &mut Context<Self>) -> bool {
        let kept = self.chats.store.set_servers(&all);
        match &kept {
            Ok(()) => self.chats.servers = all,
            Err(error) => self.say(false, format!("Not kept: {error:#}")),
        }
        cx.notify();
        kept.is_ok()
    }

    fn edit_cluster(&mut self, known: Option<Cluster>, window: &mut Window, cx: &mut Context<Self>) {
        let on = known.iter().flat_map(|c| c.computers.iter().cloned()).collect();
        let name = known.map(|c| c.name).ok_or_else(|| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("home"));
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_cluster(window, cx);
                }
            })
            .detach();
            field
        });
        match &name {
            Err(field) => field.update(cx, |field, cx| field.focus(window, cx)),
            Ok(_) => window.focus(&self.focus, cx),
        }
        self.front = Some(Front::Cluster(Editing { name, on }));
        cx.notify();
    }

    fn save_cluster(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Cluster(editing)) = &self.front else { return };
        let name = match &editing.name {
            Ok(name) => name.clone(),
            Err(field) => field.read(cx).value().trim().to_lowercase(),
        };
        if !crate::guard::is_slug(&name) {
            self.say(false, "The name can use a-z, 0-9, - and _, up to 32 characters".into());
            return cx.notify();
        }
        let (computers, done) = (editing.on.iter().cloned().collect(), format!("{name} is kept"));
        self.open_settings_from_dialog(window, cx);
        self.act(|_| vec![Act::Call(Request::SaveCluster { name, computers }, done)], window, cx);
    }

    fn open_settings_from_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.front = None;
        self.open_settings_at(super::settings::CLUSTERS, window, cx);
    }

    pub(super) fn cluster_dialog(&self, editing: &Editing, cx: &mut Context<Self>) -> Div {
        let label = |text: &'static str| parts::muted(text).text_size(super::theme::letters(12.0)).pt_4().pb_1();
        let peers = self.brain.data.iter().flat_map(|d| &d.peers).filter(|p| p.mine);
        let rows: Vec<AnyElement> = peers
            .map(|p| {
                let (name, on) = (p.name.clone(), editing.on.contains(&p.name));
                let id = SharedString::from(format!("in-cluster-{name}"));
                let switch = Switch::new(id.clone()).small().checked(on).accessibility_label(name.clone());
                let to = name.clone();
                let switch = switch.on_click(cx.listener(move |this, on: &bool, _, cx| {
                    if let Some(Front::Cluster(editing)) = &mut this.front {
                        if *on {
                            editing.on.insert(to.clone())
                        } else {
                            editing.on.remove(&to)
                        };
                    }
                    cx.notify();
                }));
                let row = div().flex().items_center().gap_2().min_h(px(34.0));
                let row =
                    row.child(parts::lead(parts::icon(IconName::Monitor))).child(div().flex_1().min_w_0().truncate().child(name));
                row.child(switch).into_any_element()
            })
            .collect();
        let none = rows.is_empty();
        let save = parts::primary_button("save-cluster", "Keep")
            .on_click(cx.listener(|this, _, window, cx| this.save_cluster(window, cx)));
        div()
            .flex()
            .flex_col()
            .when_some(editing.name.as_ref().err(), |card, field| {
                card.child(label("Name")).child(Input::new(field).id("cluster-name").aria_label("Name"))
            })
            .child(label("Computers"))
            .children(rows)
            .when(none, |card| {
                card.child(parts::muted(
                    "No other computer of yours is paired yet. Keep the cluster, and then add them to it with one code.",
                ))
            })
            .child(div().flex().justify_end().pt_6().child(save))
    }

    fn make_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::ClusterCode(inviting)) = &mut self.front else { return };
        if inviting.busy {
            return;
        }
        (inviting.busy, inviting.problem) = (true, String::new());
        let request = Request::InviteToCluster { name: inviting.name.clone(), count: inviting.count, minutes: MINUTES };
        #[cfg(feature = "gui-preview")]
        if self.link.is_none() {
            (inviting.busy, inviting.command) = (false, Some("kinwire join k7f2-9qxm-4wtr --take-work".into()));
            return cx.notify();
        }
        let Some(home) = self.link.as_ref().map(|l| l.home.clone()) else { return };
        let work = async move { ipc::call::<ipc::Code>(&home, &request).await };
        let then = |this: &mut Self, code: anyhow::Result<ipc::Code>, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(Front::ClusterCode(inviting)) = &mut this.front {
                inviting.busy = false;
                match code {
                    Ok(code) => inviting.command = Some(format!("kinwire join {} --take-work", code.short.unwrap_or(code.long))),
                    Err(error) => inviting.problem = said(error),
                }
            }
            cx.notify();
        };
        self.ask(work, then, window, cx);
        cx.notify();
    }

    pub(super) fn cluster_code_dialog(&self, inviting: &Inviting, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col().gap_3();
        if let Some(command) = &inviting.command {
            let many = if inviting.count == 1 { "one computer".into() } else { format!("{} computers", inviting.count) };
            let words = format!(
                "Run this on each computer. It works for {many}, within {MINUTES} minutes. Each of them asks you once more before it joins."
            );
            let code = div()
                .flex_1()
                .min_w_0()
                .font_family(super::theme::mono())
                .text_size(super::theme::letters(13.0))
                .child(parts::text("cluster-code", command.clone()));
            let block = div()
                .flex()
                .items_center()
                .gap_2()
                .p_3()
                .rounded(super::theme::corner(10.0))
                .bg(super::theme::raised())
                .child(code);
            let block = block.child(parts::copy_button("copy-cluster-code", command.clone().into()));
            let care = "Whoever has this code can make a computer yours and reach every session here. Pass it on to nobody.";
            return body.child(words).child(block).child(parts::muted(care).text_size(super::theme::letters(12.0)));
        }
        let (this, now) = (cx.weak_entity(), inviting.count);
        let count = parts::text_button("how-many", now.to_string()).dropdown_caret(true).dropdown_menu(move |menu, _, _| {
            [1, 2, 3, 4, 5, 8, 12, 20].into_iter().fold(menu, |menu, n| {
                let this = this.clone();
                menu.item(PopupMenuItem::new(n.to_string()).checked(n == now).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(Front::ClusterCode(inviting)) = &mut this.front {
                            inviting.count = n;
                        }
                        cx.notify();
                    });
                }))
            })
        });
        let go =
            parts::primary_button("make-code", if inviting.busy { "One moment…" } else { "Make a code" }).disabled(inviting.busy);
        let go = go.on_click(cx.listener(|this, _, window, cx| this.make_code(window, cx)));
        let about = "One code adds several of your own computers. Kinwire has to be installed on each. Each then also takes work while it is \
                     idle and its window is open, which can be turned off in its settings.";
        body.child(parts::muted(about))
            .child(div().flex().items_center().justify_between().child("How many computers").child(count))
            .children(Self::wrong(&inviting.problem))
            .child(div().flex().justify_end().pt_3().child(go))
    }

    fn ask_for_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = |words: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(words));
            cx.subscribe_in(&field, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_servers(window, cx);
                }
            })
            .detach();
            field
        };
        let (name, place, part) = (field("lab", window, cx), field("", window, cx), field("", window, cx));
        name.update(cx, |name, cx| name.focus(window, cx));
        self.front =
            Some(Front::Servers(Adding { slurm: false, name, place, part, contexts: Vec::new(), problem: String::new() }));
        if self.chats.engine.stand_in.is_none() {
            let path = self.path.clone();
            let found = cx.background_spawn(async move { servers::contexts(path.as_deref()).unwrap_or_default() });
            cx.spawn_in(window, async move |this, cx| {
                let found = found.await;
                reach(&this, cx, |this, _, cx| {
                    if let Some(Front::Servers(adding)) = &mut this.front {
                        adding.contexts = found;
                    }
                    cx.notify();
                })
                .await;
            })
            .detach();
        }
        cx.notify();
    }

    fn add_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Front::Servers(adding)) = &mut self.front else { return };
        let [name, place, part] = [&adding.name, &adding.place, &adding.part].map(|f| f.read(cx).value().trim().to_string());
        let kind = match adding.slurm {
            true => Kind::Slurm { host: place, partition: part },
            false => Kind::Kubernetes { context: place, namespace: if part.is_empty() { "default".into() } else { part } },
        };
        let server = Server { name: name.to_lowercase(), kind };
        let twice = self.chats.servers.iter().any(|s| s.name == server.name);
        let problem = match server.check() {
            Err(error) => said(error),
            Ok(()) if twice => format!("There is one called {} already", server.name),
            Ok(()) => String::new(),
        };
        if !problem.is_empty() {
            adding.problem = problem;
            return cx.notify();
        }
        let all = self.chats.servers.iter().cloned().chain([server]).collect();
        if self.keep_servers(all, cx) {
            self.open_settings_from_dialog(window, cx);
        }
    }

    pub(super) fn servers_dialog(&self, adding: &Adding, cx: &mut Context<Self>) -> Div {
        let label = |text: &'static str| parts::muted(text).text_size(super::theme::letters(12.0)).pt_4().pb_1();
        let kind = |id: &'static str, name: &'static str, slurm: bool, cx: &mut Context<Self>| {
            use gpui_kit::component::Selectable as _;
            let button = parts::text_button(id, name).selected(adding.slurm == slurm);
            button.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Front::Servers(adding)) = &mut this.front {
                    (adding.slurm, adding.problem) = (slurm, String::new());
                }
                cx.notify();
            }))
        };
        let kinds =
            div().flex().gap_1().child(kind("kubernetes", "Kubernetes", false, cx)).child(kind("slurm", "Slurm", true, cx));
        let (place, part, about) = match adding.slurm {
            false => (
                "Context of kubectl",
                "Namespace, or nothing for “default”",
                "Uses kubectl and the access it has on this computer.",
            ),
            true => (
                "Computer to sign in to, as with ssh",
                "Partition, or nothing for the usual one",
                "Uses ssh with your keys. It has to work without a password, and you must have signed in there once before.",
            ),
        };
        let choices = (!adding.slurm && !adding.contexts.is_empty()).then(|| {
            let (this, all) = (cx.weak_entity(), adding.contexts.clone());
            parts::text_button("contexts", "Choose").dropdown_caret(true).dropdown_menu(move |menu, _, _| {
                all.iter().fold(menu, |menu, name| {
                    let (this, name) = (this.clone(), name.clone());
                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(Front::Servers(adding)) = &this.front {
                                adding.place.clone().update(cx, |field, cx| field.set_value(name.clone(), window, cx));
                            }
                        });
                    }))
                })
            })
        });
        let add =
            parts::primary_button("add-servers", "Add").on_click(cx.listener(|this, _, window, cx| this.add_servers(window, cx)));
        div()
            .flex()
            .flex_col()
            .child(kinds)
            .child(parts::muted(about).text_size(super::theme::letters(12.0)).pt_2())
            .child(label("Name"))
            .child(Input::new(&adding.name).id("servers-name").aria_label("Name"))
            .child(label(place))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&adding.place).id("servers-place").aria_label(place)))
                    .children(choices),
            )
            .child(label(part))
            .child(Input::new(&adding.part).id("servers-part").aria_label(part))
            .children(Self::wrong(&adding.problem))
            .child(div().flex().justify_end().pt_6().child(add))
    }
}
