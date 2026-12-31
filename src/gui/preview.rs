//! Draws the real window without showing it, with made-up content, does what it is told and saves pictures.
//!
//!     cargo run --features gui-preview --example window -- shot:overview click:page-Messages shot:messages

use super::{Icons, Shell, init, theme::Look, theme::Shade};
use crate::credit::CreditView;
use crate::issues::{Issue, Issues};
use crate::locks::LockView;
use crate::net::PeerStatus;
use crate::node::{Letter, Overview, Seen, Settings, Step};
use crate::runs::RunView;
use crate::tui::{Act, Event};
use crate::wire::{Agent, Check, Computer, Credit, Level, Mark, Page, Piece, Plan, Run, Spent, Status, Usage, Window, now};
use anyhow::{Context as _, Result, bail};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, MouseButton, PlatformHeadlessRenderer, px, size,
    test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MINUTE: i64 = 60_000;

fn agent(address: &str, room: &str, level: Level, program: &str, state: (&str, &str, &str, u64)) -> Seen {
    let (state, doing, waits, age) = state;
    let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
    let status = Status {
        state: state.into(),
        doing: some(doing),
        waits_for: some(waits),
        file: (state == "works").then(|| "src/net/predict.rs".into()),
        age_seconds: age * 60,
    };
    let steps = [("works", "Reading the plan", 40), ("works", "Running the tests", 22), ("idle", "", 9), (state, doing, 2)];
    let steps = steps.map(|(state, doing, ago)| Step {
        at: now() - ago * MINUTE,
        state: state.into(),
        doing: some(doing),
        waits_for: None,
    });
    let agent = Agent {
        name: address.split('@').next().unwrap_or_default().into(),
        room: some(room),
        level,
        status,
        program: program.into(),
        ..Agent::default()
    };
    Seen { steps: steps.into(), address: address.into(), person: None, agent }
}

fn letter(seq: i64, from: &str, to: &str, text: &str, state: &str, to_human: bool) -> Letter {
    Letter {
        seq,
        id: format!("m-{seq}"),
        from: from.into(),
        person: None,
        to: to.into(),
        room: Some("game".into()),
        reply_to: None,
        text: text.into(),
        sent_at: now() - (60 - seq) * 7 * MINUTE,
        state: state.into(),
        note: String::new(),
        incoming: true,
        human: None,
        to_human,
        answer_to: from.into(),
        urgent: false,
        read_at: 0,
        readers: String::new(),
    }
}

fn lock(id: &str, path: &str, holder: &str, why: Option<&str>) -> LockView {
    LockView {
        id: id.into(),
        room: "game".into(),
        path: path.into(),
        holder: holder.into(),
        person: None,
        here: holder.ends_with("@studio"),
        why: why.map(String::from),
        since: now() - 6 * MINUTE,
        until: now() + 12 * MINUTE,
        auto: false,
        ignored: false,
        branch: None,
    }
}

/// Two people, three computers and a day of work, none of it real.
pub fn sample() -> Overview {
    let peer = |name: &str, person: &str, mine: bool, online: bool| PeerStatus {
        name: name.into(),
        person: person.into(),
        mine,
        readable: mine && online,
        rooms: if mine { vec![] } else { vec!["game".into()] },
        trust: mine.then_some(Level::Lead),
        paused: false,
        online,
        agents: 1,
        fingerprint: format!("{name}-key"),
        path: online.then(|| "direct, 24.1 ms".into()),
        problem: None,
    };
    let mark = |computer: usize, agent: &str, state: &str| Mark {
        computer,
        agent: agent.into(),
        state: state.into(),
        ..Mark::default()
    };
    let check = |text: &str, place: &str, running: Vec<Mark>, results: Vec<Mark>| Check {
        text: text.into(),
        place: place.into(),
        after: None,
        running,
        results,
    };
    let run = Run {
        id: "t-1".into(),
        room: "game".into(),
        title: "Before the release".into(),
        by: "api".into(),
        commit: Some("4f2c1d9aa0".into()),
        branch: Some("main".into()),
        age_seconds: 1900,
        computers: [("studio", "mac"), ("arch", "linux")]
            .map(|(name, system)| Computer { name: name.into(), system: Some(system.into()), gone: false })
            .into(),
        you: 0,
        checks: vec![
            check("The app opens and shows the lobby", "every", vec![], vec![mark(0, "api", "passed"), mark(1, "net", "passed")]),
            check("Two players see each other move", "any", vec![], vec![mark(1, "net", "failed")]),
            check("The installer works without a network", "linux", vec![mark(1, "net", "running")], vec![]),
            check("Sound stops when the window is hidden", "mac", vec![], vec![]),
        ],
    };
    Overview {
        device: "studio".into(),
        person: "Ann".into(),
        fingerprint: "abc".into(),
        agents: vec![
            agent("api@studio", "game", Level::Lead, "claude", ("works", "Splitting the server into modules", "", 4)),
            agent("docs@studio", "site", Level::Member, "codex", ("waits", "Rewriting the setup page", "a permission", 11)),
            agent("tools@studio", "site", Level::Helper, "ollama", ("idle", "", "", 95)),
            agent("net@arch", "game", Level::Member, "claude", ("works", "Hiding lag behind prediction", "", 2)),
        ],
        peers: vec![peer("arch", "Ben", false, true), peer("desk", "Ann", true, false)],
        rooms: vec![("game".into(), std::env::temp_dir()), ("site".into(), "/work/site".into())],
        locks: vec![
            lock("l-1", "src/net/predict.rs", "net@arch", Some("reworking the netcode")),
            lock("l-2", "server/src/very/deep/folder/with/a/long/name/session.rs", "api@studio", None),
        ],
        claims: vec![lock("c-1", "128", "net@arch", Some("Players jump when lag spikes"))],
        runs: vec![RunView {
            run,
            name: "t-1".into(),
            keeper: String::new(),
            foreign: vec![],
            person: None,
            here: true,
            connected: true,
        }],
        credits: vec![CreditView {
            computer: "arch".into(),
            person: "Ben".into(),
            credit: Credit { name: "Ben".into(), email: "7+ben@users.noreply.github.com".into() },
            allowed: false,
        }],
        settings: Settings {
            locks: "auto".into(),
            lock_minutes: 10,
            coauthor: "helped".into(),
            coauthor_hours: 4,
            network: "public".into(),
            lock_scope: "project".into(),
            receipts: true,
            keep_days: 30,
            account_switch: "off".into(),
            ..Settings::default()
        },
        room_settings: vec![],
        last_paired: None,
        letters: vec![
            letter(41, "net@arch", "api@studio", "Which port does the server use?", "handed", false),
            letter(48, "api@studio", "net@arch", "7777, set in config.toml", "sent", false),
            letter(55, "api@studio", "tools@desk", "Run the benchmark when you are back", "queued", false),
            letter(
                58,
                "net@arch",
                "human@studio",
                "The new prediction is ready to try. It hides up to 180 ms of lag.\n\nShall I merge it, or do you want to play first?",
                "handed",
                true,
            ),
        ],
    }
}

fn usage() -> Vec<(String, Usage)> {
    let spent = |agent: &str, room: &str, context: u64, output: u64| Spent {
        agent: agent.into(),
        room: Some(room.into()),
        model: "model".into(),
        context,
        window: Some(200_000),
        input: output * 3,
        cached: output * 61,
        output,
    };
    let window = |used: f64, hours: i64| Some(Window { used_percentage: used, resets_at: now() / 1000 + hours * 3600 });
    let plan = Plan { login: String::new(), five_hour: window(64.0, 2), seven_day: window(23.0, 90), seen_at: now() };
    vec![(
        "studio".into(),
        Usage { sessions: vec![spent("api", "game", 84_000, 61_300), spent("docs", "site", 31_500, 9_800)], plans: vec![plan] },
    )]
}

fn issues() -> Vec<(String, Result<Issues, String>)> {
    let list =
        [(128, "Players jump when lag spikes"), (131, "The lobby forgets the chosen map"), (140, "Add a colour-blind mode")];
    let list = list.map(|(number, title)| Issue {
        number,
        title: title.into(),
        url: "https://github.com/example/game/issues/1".into(),
        ..Issue::default()
    });
    let known = Issues { list: list.into(), ..Issues::default() };
    vec![("game".into(), Ok(known)), ("site".into(), Err("gh is not signed in".into()))]
}

fn conversation() -> Page {
    let piece = |who: &str, text: &str| Piece { who: who.into(), text: text.into() };
    let pieces = vec![
        piece("you", "Split the server into modules. Keep the public functions as they are."),
        piece(
            "claude",
            "I’ll start with **the parts that nothing else depends on**:\n\n1. `config`\n2. `session`\n\nThen I run the tests.",
        ),
        piece("tool", "Read src/server.rs"),
        piece(
            "result",
            "pub struct Server {\n    port: u16,\n    sessions: Vec<Session>,\n}\n\nimpl Server {\n    pub fn new() -> Self {",
        ),
        piece("tool", "cargo test"),
        piece("failed", "error[E0433]: failed to resolve: use of undeclared type `Session`"),
        piece("claude", "One import is missing. I’ll add it."),
    ];
    Page { start: 0, end: 900, pieces }
}

/// What the background program would say, for the little that is tried here. Everything else it would just do.
pub(super) fn answer(act: &Act) -> Option<Event> {
    match act {
        Act::Read(seq) => sample().letters.into_iter().find(|l| l.seq == *seq).map(|l| Event::Letter(Box::new(l))),
        Act::Say { to, .. } => Some(Event::Done(Ok(format!("{}: delivered", to.as_deref().unwrap_or("The answer"))))),
        Act::OpenCode(_) => Some(Event::Done(Err(anyhow::anyhow!("no computer answers to that code")))),
        Act::Call(_, text) => Some(Event::Done(Ok(text.clone()))),
        Act::Invite { mine, rooms } => {
            let code = crate::ipc::Code { short: Some("k7f2-9qxm-4wtr".into()), long: "kinwire-made-up".into() };
            Some(Event::Invited { code, mine: *mine, rooms: rooms.clone() })
        }
        _ => None,
    }
}

/// Looks like an agent, and does nothing.
const STAND_IN: &str = r#"#!/bin/sh
printf '\033]0;✳ Hiding lag behind prediction\007'
printf '\033[?2004h'
printf '\n \033[38;5;173m▐▛███▜▌\033[0m   \033[1mStand-in\033[0m v1.0\n'
printf '\033[38;5;173m▝▜█████▛▘\033[0m  Does nothing at all\n\n'
printf '\033[1m> %s\033[0m\n\n' "$*"
printf '\033[32m●\033[0m Update(\033[1msrc/net/predict.rs\033[0m)\n'
printf '  \033[2m⎿  Added 2 lines, removed 1 line\033[0m\n'
printf '     12   \033[36mfn\033[0m step(&mut self) {\n'
printf '\033[48;2;75;20;24m     13 -     self.place = place; \033[0m\n'
printf '\033[48;2;20;65;28m     13 +     self.past.push(place); \033[0m\n'
printf '\033[48;2;20;65;28m     14 +     self.place = self.guess(); \033[0m\n\n'
printf '\033[38;5;245m╭──────────────────────────────────────────────────────────╮\033[0m\n'
printf '\033[38;5;245m│\033[0m > %-54s \033[38;5;245m│\033[0m\n' ''
printf '\033[38;5;245m╰──────────────────────────────────────────────────────────╯\033[0m\n'
printf '  \033[31m⏵⏵ red\033[0m \033[33myellow\033[0m \033[34mblue\033[0m \033[7m inverse \033[0m  é ü 漢字\n'
while read -r line; do printf 'you said: %s\n' "$line"; [ "$line" = stop ] && exit 3; done
"#;

pub struct Preview {
    pub cx: HeadlessAppContext,
    pub window: AnyWindowHandle,
    shell: Entity<Shell>,
    shots: PathBuf,
    _folder: PathBuf,
}

impl Preview {
    pub fn new(wide: f32, high: f32, light: bool, colored: bool, empty: bool) -> Result<Self> {
        let folder = std::env::temp_dir().join(format!("kinwire-window-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&folder)?;
        let program = folder.join("stand-in");
        std::fs::write(&program, STAND_IN)?;
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::bench_text_system(),
            Arc::new(Icons),
            || -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> { gpui_platform::current_headless_renderer() },
        );
        cx.allow_parking();
        let look = Look { shade: if light { Shade::Light } else { Shade::Dark }, colored };
        cx.update(|cx| init(look, cx));
        let mut kept = None;
        let handle = cx.open_window(size(px(wide), px(high)), |window, cx| {
            let shell = cx.new(|cx| Shell::new(None, look, program, cx));
            shell.update(cx, |shell, cx| {
                window.focus(&shell.focus, cx);
                let mut data = sample();
                if empty {
                    (data.agents, data.peers, data.rooms, data.locks) = Default::default();
                    (data.claims, data.runs, data.letters) = Default::default();
                }
                shell.event(Event::Data(Ok(Box::new(data))), window, cx);
                shell.event(Event::Usage(if empty { Vec::new() } else { usage() }), window, cx);
                shell.event(Event::Issues(issues()), window, cx);
                shell.event(Event::Limits(Ok(!empty)), window, cx);
            });
            kept = Some(shell.clone());
            cx.new(|cx| gpui_kit::base::Root::new(shell, window, cx))
        })?;
        let shots = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/shots");
        std::fs::create_dir_all(&shots)?;
        let shell = kept.context("the window did not open")?;
        let mut preview = Self { cx, window: handle.into(), shell, shots, _folder: folder };
        preview.cx.update_window(preview.window, |_, window, _| window.activate_window())?;
        preview.settle()?;
        Ok(preview)
    }

    pub fn settle(&mut self) -> Result<()> {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.advance_clock(Duration::from_millis(200));
            self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx))?;
        }
        Ok(())
    }

    /// Every element that can be found, with what it says.
    pub fn ids(&mut self) -> Result<Vec<String>> {
        self.cx.update_window(self.window, |_, window, _| window.elements().iter().map(describe).collect())
    }

    pub fn session_text(&mut self) -> String {
        let shell = self.shell.clone();
        self.cx.update(|cx| shell.read(cx).session_text(cx))
    }

    /// What is in front, what was said, and where the person is.
    pub fn state(&mut self) -> String {
        let shell = self.shell.clone();
        self.cx.update(|cx| shell.read(cx).state(cx))
    }

    /// How far any point of the picture is from being grey, from 0 to 255.
    pub fn colour(&mut self) -> Result<u8> {
        let picture = self.cx.capture_screenshot(self.window)?;
        let away = |p: &[u8]| p[..3].iter().max().zip(p[..3].iter().min()).map_or(0, |(most, least)| most - least);
        Ok(picture.pixels().map(|p| away(&p.0)).max().unwrap_or(0))
    }

    /// Waits until the session shows this.
    pub fn wait_for(&mut self, text: &str) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.session_text().contains(text) {
            if Instant::now() > until {
                bail!("{text:?} never came:\n{}", self.session_text());
            }
            std::thread::sleep(Duration::from_millis(20));
            self.settle()?;
        }
        self.settle()
    }

    /// One step, such as `click:page-Usage`, `type:hello`, `press:enter`, `read:api@studio` or `shot:name`.
    pub fn step(&mut self, step: &str) -> Result<()> {
        let (verb, rest) = step.split_once(':').unwrap_or((step, ""));
        let rest = rest.to_string();
        let shell = self.shell.clone();
        match verb {
            "shot" => {
                let path = self.shots.join(format!("{rest}.png"));
                self.cx.capture_screenshot(self.window)?.save(&path)?;
                println!("{}", path.display());
            }
            "ids" => self.ids()?.iter().for_each(|line| println!("{line}")),
            "wait" => self.wait_for(&rest)?,
            _ => self.cx.update_window(self.window, |_, window, cx| {
                match verb {
                    "click" => {
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == rest);
                        let found = window.elements().into_iter().find(|e| known(e) || e.label() == Some(&rest));
                        let found = found.with_context(|| format!("there is no {rest}"))?;
                        click_at(found.bounds().center(), window, cx);
                    }
                    "at" => {
                        let (x, y) = rest.split_once(',').context("at:X,Y")?;
                        click_at(gpui_kit::point(px(x.parse()?), px(y.parse()?)), window, cx);
                    }
                    "type" => window.input(&rest, cx),
                    "press" => window.press(&rest, cx),
                    // As if the background program were of another version.
                    "older" => shell.update(cx, |shell, _| shell.other_version = Some(rest)),
                    "read" => shell.update(cx, |shell, cx| {
                        shell.read(&rest, window, cx);
                        let page = Event::Page { address: rest.clone(), back: true, page: Ok(conversation()) };
                        shell.event(Event::Answer(0, Box::new(page)), window, cx);
                    }),
                    _ => bail!("there is no step {verb}"),
                }
                anyhow::Ok(())
            })??,
        }
        self.settle()
    }
}

fn describe(e: &ElementSnapshot) -> String {
    let id = e.path().last().map(ToString::to_string).unwrap_or_default();
    format!("{id} {:?} {:?}", e.label().unwrap_or_default(), e.bounds())
}

fn click_at(at: gpui_kit::Point<gpui_kit::Pixels>, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self._folder);
    }
}

/// What the example runs: options that begin with dashes, and then steps.
pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let (options, steps): (Vec<_>, Vec<_>) = args.partition(|a| a.starts_with("--"));
    let has = |name: &str| options.iter().any(|o| o == name);
    let (wide, high) = if has("--small") { (820.0, 520.0) } else { (1180.0, 760.0) };
    let mut preview = Preview::new(wide, high, has("--light"), has("--colored"), has("--empty"))?;
    for step in steps {
        preview.step(&step).with_context(|| format!("step {step:?}"))?;
    }
    Ok(())
}
