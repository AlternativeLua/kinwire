//! Draws the real window without showing it, with made-up content, does what it is told and saves pictures.
//!
//!     cargo run --features gui-preview --example window -- shot:overview click:page-Messages shot:messages

use super::agents::Standing;
use super::chat::{Chats, Engine};
use super::talk::{Item, Thread, Worktree, git, store::Store};
use super::{Icons, Shell, init, theme::Look, theme::Shade};
use crate::credit::CreditView;
use crate::issues::{Issue, Issues};
use crate::jobs::{Helper, JobView};
use crate::locks::LockView;
use crate::net::PeerStatus;
use crate::node::{Letter, Overview, Seen, Settings, Step};
use crate::runs::RunView;
use crate::tui::{Act, Event};
use crate::wire::{
    Agent, Card, Check, Computer, Credit, Level, Machine, Mark, Page, Piece, Plan, Run, Spent, Status, Usage, Window, now,
};
use anyhow::{Context as _, Result, bail};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BoxShadow, ClipboardItem, Context, Entity, FileDropEvent, HeadlessAppContext, Image,
    ImageFormat, IntoElement, MouseButton, ParentElement as _, PlatformHeadlessRenderer, Render, Styled as _, div, px, relative,
    size,
    test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
};
use std::path::{Path, PathBuf};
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
    Seen { steps: steps.into(), address: address.into(), person: None, agent, session: None }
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
        incoming: !from.ends_with("@studio"),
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
        jobs: vec![],
        helpers: vec![Helper {
            name: "desk".into(),
            online: true,
            helps: "idle".into(),
            open: true,
            idle: true,
            specs: "AMD Ryzen 9 7950X, 16 cores, 64 GB".into(),
            rooms: vec!["game".into(), "site".into()],
            has: vec!["claude".into(), "codex".into()],
            contact: "codex".into(),
        }],
        clusters: vec![crate::clusters::Cluster { name: "home".into(), computers: vec!["desk".into()] }],
        has: vec!["claude".into(), "codex".into(), "grok".into()],
        waiting: vec![],
        speaks: crate::wire::SPEAKS,
        contact_waits: false,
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
    let plan =
        Plan { login: String::new(), five_hour: window(64.0, 2), seven_day: window(23.0, 90), seen_at: now(), ..Plan::default() };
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

/// A project with a few files, as its agents find it.
fn project(folder: &Path) -> Result<PathBuf> {
    let predict = "// Where players are, and where they will be.\nfn step(&mut self) {\n    self.place = place;\n}\n";
    let files = [("src/net/predict.rs", predict), ("src/net/mod.rs", "mod predict;\n"), ("README.md", "# Game\n")];
    for (name, text) in files {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().context("no folder")?)?;
        std::fs::write(path, text)?;
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Ann"],
        &["config", "user.email", "ann@example.com"],
        &["add", "-A"],
        &["commit", "-q", "-m", "First"],
    ] {
        git::git(folder, args)?;
    }
    Ok(folder.canonicalize()?)
}

fn machines(busy: f32) -> Vec<(String, Machine)> {
    let own = Machine {
        system: "macOS 27.0".into(),
        chip: "Apple M1 Max".into(),
        cores: 10,
        memory: 32 << 30,
        disk: 994 * 1_000_000_000,
        busy,
        memory_used: 21 << 30,
        disk_free: 310 * 1_000_000_000,
        up_seconds: 190_000,
        cards: vec![Card { name: "Apple M1 Max, 24 graphics cores".into(), memory: 0, memory_used: 1 << 30, busy: busy / 2.0 }],
        battery: Some(crate::wire::Battery { percent: 64, plugged: true, charging: true, minutes: Some(48) }),
    };
    let desk = Machine {
        system: "Arch Linux".into(),
        chip: "AMD Ryzen 9 7950X".into(),
        cores: 16,
        memory: 64 << 30,
        busy: 94.0,
        disk_free: 120 * 1_000_000_000,
        cards: vec![Card { name: "NVIDIA GeForce RTX 3090".into(), memory: 24 << 30, memory_used: 19 << 30, busy: 98.0 }],
        battery: None,
        ..own.clone()
    };
    vec![("studio".into(), own), ("desk".into(), desk)]
}

/// A session as Claude Code writes it down.
fn past(folder: &Path) -> Result<PathBuf> {
    let (file, at) = (folder.join("s-past.jsonl"), "2026-12-01T10:00:00.000Z");
    let you = format!(r#"{{"type":"user","timestamp":"{at}","message":{{"content":"Why does the lobby flicker?"}}}}"#);
    let said = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Two lights are in the same place."}]}}"#;
    std::fs::write(&file, format!("{you}\n{said}\n"))?;
    Ok(file)
}

/// Something like a blurred desktop with a bright window on it, to see glass in a picture.
struct Desk(Entity<Shell>);

impl Render for Desk {
    fn render(&mut self, _: &mut gpui_kit::Window, _: &mut Context<Self>) -> impl IntoElement {
        let light = |x: f32, y: f32, size: f32, color: u32| {
            let glow = BoxShadow::new(px(0.0), px(0.0), gpui_kit::rgb(color).into()).blur_radius(px(size * 0.7));
            div().absolute().left(relative(x)).top(relative(y)).size(px(size)).rounded_full().shadow(vec![glow])
        };
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(gpui_kit::rgb(0x1d3350))
            .child(light(0.0, 0.05, 260.0, 0x5fa8e8))
            .child(light(0.05, 0.6, 240.0, 0xe08a4f))
            .child(light(0.4, 0.5, 320.0, 0x8a5fc0))
            .child(light(0.7, 0.0, 300.0, 0xffffff))
            .child(div().absolute().inset_0().child(self.0.clone()))
    }
}

/// Conversations from before, in every state one can be in.
fn earlier(game: &Path) -> Vec<Thread> {
    let thread = |id: &str, title: &str, folder: PathBuf, login: &str, ago: i64| Thread {
        id: id.into(),
        title: title.into(),
        folder,
        login: login.into(),
        session: Some("s-0".into()),
        used: now() - ago * MINUTE,
        ..Thread::default()
    };
    let mut done = thread("t-done", "Rewrite the quickstart guide", "/work/site".into(), "codex", 24);
    done.items = vec![
        Item::You { text: "Rewrite the quickstart guide".into(), at: now(), images: vec![] },
        Item::Said { text: "It is half as long now.".into() },
        Item::End { ms: 134_000, at: now() - 24 * MINUTE, spent: super::talk::Spent::default() },
    ];
    done.news = true;
    let mut tree = thread("t-tree", "Cache search results", game.into(), "", 190);
    tree.worktree = Some(Worktree { path: game.join("not-there"), branch: "kinwire/cache-search-3f2a".into() });
    let mut settled = thread("t-old", "Upgrade to Rust 1.100", game.into(), "", 2000);
    settled.settled = true;
    vec![done, tree, settled]
}

/// What the background program would say, for the little that is tried here. Everything else it would just do.
pub(super) fn answer(act: &Act) -> Option<Event> {
    match act {
        Act::Read(seq) => sample().letters.into_iter().find(|l| l.seq == *seq).map(|l| Event::Letter(Box::new(l))),
        Act::Say { to, .. } => Some(Event::Done(Ok(format!("{}: delivered", to.as_deref().unwrap_or("The answer"))))),
        Act::Session { address, back: true, at: None } => {
            Some(Event::Page { address: address.clone(), back: true, page: Ok(conversation()) })
        }
        Act::Session { address, .. } => {
            let page = Page { start: 900, end: 900, pieces: vec![] };
            Some(Event::Page { address: address.clone(), back: false, page: Ok(page) })
        }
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
if [ "$1" = connect ]; then
  printf '\nGetting %s from its maker\n\nAdding Kinwire to %s\n\nSigning in to %s. Your browser opens for that.\n' "$2" "$2" "$2"
  [ "$2" = grok ] && { echo 'kinwire: you are not signed in'; exit 1; }
  read -r line; exit 0
fi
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

/// Talks as Claude Code does with programs. What it is asked decides what it does: `ask` has it ask a question, `plan` make a
/// plan, `slow` go on until it is stopped, `count far` say a lot in many parts, and everything else change a file after asking.
const TALKS: &str = r##"#!/bin/sh
say() { printf '%s\n' "$1"; }
text() { say '{"type":"assistant","message":{"content":[{"type":"text","text":"'"$1"'"}]}}'; }
ends() { say '{"type":"result","subtype":"success","is_error":false,"result":"","usage":{"iterations":[{"input_tokens":2000,"cache_read_input_tokens":80000,"output_tokens":2000}]},"modelUsage":{"m":{"contextWindow":200000,"inputTokens":4000,"cacheReadInputTokens":80000,"outputTokens":2000,"costUSD":0.42}}}'; }
wants() { say '{"type":"control_request","request_id":"'"$1"'","request":{"subtype":"can_use_tool","tool_name":"'"$2"'","input":'"$3"',"permission_suggestions":[{"type":"setMode","mode":"acceptEdits"}]}}'; }
P='src/net/predict.rs'
while read -r line; do case "$line" in
*'"initialize"'*)
  say '{"type":"control_response","response":{"subtype":"success","response":{"models":[{"value":"default","resolvedModel":"o-55","description":"Opus 5.5 · For complex work","supportedEffortLevels":["low","medium","high"]},{"value":"opus","resolvedModel":"o-55","displayName":"Opus 5.5","supportedEffortLevels":["low"]},{"value":"fable","displayName":"Fable 5.2","supportedEffortLevels":["low","high"]},{"value":"sonnet","displayName":"Sonnet 5.5","supportedEffortLevels":["low","high"]},{"value":"haiku","displayName":"Haiku 5.5","supportedEffortLevels":["low","high"]},{"value":"claude-opus-5","displayName":"Opus 5","overflow":true},{"value":"claude-opus-4-8","displayName":"Opus 4.8","overflow":true}],"commands":[{"name":"compact","description":"Summarise what was said so far"},{"name":"code-review","description":"Look for mistakes in the changes"},{"name":"clear","description":"Begin with nothing in mind"}]}}}' ;;
*'"remote_control"'*'true'*) say '{"type":"control_response","response":{"subtype":"success","response":{"session_url":"https://claude.ai/code/session_made_up"}}}' ;;
*'"get_context_usage"'*) say '{"type":"control_response","response":{"subtype":"success","response":{"categories":[{"id":"system_prompt","name":"System prompt","tokens":3200,"kind":"used"},{"id":"system_tools","name":"System tools","tokens":23900,"kind":"used"},{"id":"mcp_tools","name":"MCP tools","tokens":6400,"kind":"used"},{"id":"memory_files","name":"Memory files","tokens":2100,"kind":"used"},{"id":"skills","name":"Skills","tokens":3000,"kind":"used"},{"id":"messages","name":"Messages","tokens":45400,"kind":"used"},{"id":"free_space","name":"Free space","tokens":83000,"kind":"free"}],"totalTokens":84000,"maxTokens":200000,"autoCompactThreshold":167000,"isAutoCompactEnabled":true}}}' ;;
*'"interrupt"'*) say '{"type":"result","subtype":"error_during_execution","is_error":true}' ;;
*'"type":"user"'*)
  say '{"type":"system","subtype":"init","session_id":"s-1"}'
  case "$line" in
  *slow*) say '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"This takes a while"}}}' ;;
  *"which drink"*) wants q AskUserQuestion '{"questions":[{"question":"Tea or coffee?","multiSelect":false,"options":[{"label":"Tea","description":"Calm"},{"label":"Coffee","description":"Quick"}]}]}' ;;
  *"make a plan"*) wants p ExitPlanMode '{"plan":"1. **Look** at the netcode\n2. Guess where players go\n3. Try it with 200 ms of lag"}' ;;
  *"count far"*)
    n=0; all=''
    while [ $n -lt 300 ]; do
      n=$((n + 1)); all="${all}Line $n\\n\\n"
      say '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Line '$n'\n\n"}}}'
    done
    text "$all"; ends ;;
  *"show code"*)
    say '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"c","name":"Bash","input":{"command":"cargo clippy --all-targets"}}]}}'
    say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c","is_error":true,"content":"   Compiling game v0.3.0\nwarning: unused variable: `lag`\n  --> src/net/predict.rs:3:9\nerror[E0433]: failed to resolve: use of undeclared type `Session`\n  --> src/net/mod.rs:12:5\nerror: could not compile `game` due to 1 previous error"}]}}'
    say '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"r","name":"Read","input":{"file_path":"'$P'"}}]}}'
    say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"r","content":"     1\u2192// Where players are, and where they will be.\n     2\u2192fn step(&mut self) {\n     3\u2192    self.place = place;\n     4\u2192}"}]}}'
    text 'One import is missing in `mod.rs`:\n\n```rust\n// The session of one player.\nuse crate::session::Session;\n\npub fn join(name: \u0026str) -> Session {\n    Session::new(name, 128)\n}\n```\n\nAnd in the game:\n\n```luau\nlocal Players = game:GetService(\"Players\") -- everyone\nreturn function(player) print(player.Name) end\n```'
    ends ;;
  *"sign me in"*) text 'Sign in yourself:\n\n```sh\necho signed in as $((40 + 2))\n```\n\nThis is what it looks like:\n\n```rust\nfn main() {}\n```'; ends ;;
  *fail*) say '{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key · Please run /login"}' ;;
  *)
    say '{"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"The jump comes from "}}}'
    say '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"The jump comes from placing players where they were, not where they are going. If each step guesses the next place from the last ones, the real place only has to correct a small mistake, and nobody sees the lag.\n\nI should look at how a step works now before I change anything."}]}}'
    text 'I’ll look at how players move first.'
    say '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"r","name":"Read","input":{"file_path":"'$P'"}}]}}'
    say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"r","content":"fn step(&mut self) {\n    self.place = place;\n}"}]}}'
    say '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"e","name":"Edit","input":{"file_path":"'$P'"}}]}}'
    wants a Edit '{"file_path":"'$P'","old_string":"    self.place = place;","new_string":"    self.past.push(place);\n    self.place = self.guess();"}' ;;
  esac ;;
*'"allow"'*'"questions"'*) text 'Good choice.'; ends ;;
*'"allow"'*'"plan"'*) text 'Then I begin.'; ends ;;
*'"allow"'*)
  printf '%s\n' '// Where players are, and where they will be.' 'fn step(&mut self) {' '    self.past.push(place);' '    self.place = self.guess();' '}' > "$P"
  say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"e","content":"ok"}]},"tool_use_result":{"filePath":"'$P'","structuredPatch":[{"oldStart":2,"newStart":2,"lines":[" fn step(&mut self) {","-    self.place = place;","+    self.past.push(place);","+    self.place = self.guess();"," }"]}]}}'
  say '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Bash","input":{"command":"cargo test net"}}]}}'
  say '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":"running 14 tests\ntest result: ok. 14 passed"}]}}'
  text 'Players no longer jump when lag spikes.\n\n- **Guess first.** Each step guesses the next place from the last ones.\n- **Then correct.** The real place comes in over 80 ms, in `predict.rs`.\n\n| Check | Result |\n|---|---|\n| Unit tests | 14 passed |\n| By hand | 200 ms of lag, no jumps |'
  ends ;;
*'"deny"'*) text 'Then I leave the file as it is.'; ends ;;
esac; done
"##;

pub struct Preview {
    pub cx: HeadlessAppContext,
    pub window: AnyWindowHandle,
    shell: Entity<Shell>,
    shots: PathBuf,
    web: crate::gui::web::Web,
    _folder: PathBuf,
    _tokio: tokio::runtime::Runtime,
}

impl Preview {
    pub fn new(wide: f32, high: f32, light: bool, colored: bool, empty: bool) -> Result<Self> {
        Self::with_glass(wide, high, (light, colored, empty), true, false)
    }

    pub fn with_glass(
        wide: f32,
        high: f32,
        (light, colored, empty): (bool, bool, bool),
        glass: bool,
        desk: bool,
    ) -> Result<Self> {
        let folder = std::env::temp_dir().join(format!("kinwire-window-{}-{}", std::process::id(), now()));
        std::fs::create_dir_all(&folder)?;
        let program = folder.join("stand-in");
        std::fs::write(&program, STAND_IN)?;
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let talks = folder.join("talks");
        std::fs::write(&talks, TALKS)?;
        std::fs::set_permissions(&talks, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let (news, heard) = tokio::sync::mpsc::unbounded_channel();
        let (finishing, stand_in) = (Arc::default(), Some(talks));
        let engine = Engine { home: None, tokio: tokio.handle().clone(), news, finishing, remote: true, stand_in };
        let store = Store::at(folder.join("threads"));
        let game = project(&folder.join("game"))?;
        if !empty {
            earlier(&game).iter().try_for_each(|thread| store.save(thread))?;
        }
        let (tell, told) = tokio::sync::mpsc::unbounded_channel();
        let web = crate::gui::web::Web::new(folder.join("browser"), true, tell);
        let (say, used) = tokio::sync::mpsc::unbounded_channel();
        let mut chats = Chats::new(engine, store, web.clone(), crate::gui::desk::Desk::stage(say));
        let agent = |key: &str, stands| (crate::providers::parse(key).expect("it is known"), stands);
        chats.agents = Some(vec![
            agent("", Standing::Connected),
            agent("codex", Standing::Connected),
            agent("grok", Standing::Alone),
            agent("antigravity", Standing::OnlyApp),
            agent("ollama", Standing::Models(3)),
            agent("lmstudio", Standing::Asleep("lms server start")),
        ]);
        chats.past = Some(vec![crate::gui::talk::past::Past {
            session: "s-past".into(),
            login: String::new(),
            folder: game.clone(),
            title: "Why does the lobby flicker?".into(),
            used: now() - 3000 * MINUTE,
            file: past(&folder)?,
        }]);
        use crate::gui::talk::hub::{Check as Checked, Pull, Remark, Went};
        let checked =
            |name: &str, went| Checked { name: name.into(), went, link: "https://github.com/example/game/runs/1".into() };
        let pull = Pull {
            number: 12,
            title: "Hide the lag of other players".into(),
            link: "https://github.com/example/game/pull/12".into(),
            state: "OPEN".into(),
            review: "CHANGES_REQUESTED".into(),
            checks: vec![checked("Test: macos", Went::Good), checked("Test: linux", Went::Bad), checked("Build", Went::Runs)],
            remarks: vec![Remark {
                by: "ben".into(),
                text: "Why is this `3`? A name would say it.".into(),
                place: "src/net/predict.rs:3".into(),
                link: "https://github.com/example/game/pull/12#r1".into(),
            }],
            ..Pull::default()
        };
        chats.pulls.insert(game.clone(), pull.into());
        chats.tools = crate::gui::tools::Tools::sample();
        chats.clusters = crate::gui::clusters::Found::sample();
        use crate::servers::{Kind, Server};
        chats.servers = vec![
            Server { name: "lab".into(), kind: Kind::Kubernetes { context: "admin@lab".into(), namespace: "games".into() } },
            Server { name: "hpc".into(), kind: Kind::Slurm { host: "ann@login.example.org".into(), partition: "gpu".into() } },
        ];
        chats.github = Some(crate::gui::github::Signed::Out);
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::bench_text_system(),
            Arc::new(Icons),
            || -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> { gpui_platform::current_headless_renderer() },
        );
        cx.allow_parking();
        let look =
            Look { shade: if light { Shade::Light } else { Shade::Dark }, colored, color: colored, glass, ..Look::default() };
        cx.update(|cx| init(look, cx));
        let mut kept = None;
        let handle = cx.open_window(size(px(wide), px(high)), |window, cx| {
            let shell = cx.new(|cx| Shell::new(None, chats, look, program, cx));
            shell.update(cx, |shell, cx| {
                window.focus(&shell.focus, cx);
                shell.hear(heard, window, cx);
                shell.hear_web(told, window, cx);
                shell.hear_desk(used, window, cx);
                let mut data = sample();
                data.rooms[0].1 = game.clone();
                if empty {
                    (data.agents, data.peers, data.rooms, data.locks) = Default::default();
                    (data.claims, data.runs, data.letters) = Default::default();
                }
                shell.event(Event::Data(Ok(Box::new(data))), window, cx);
                shell.event(Event::Usage(if empty { Vec::new() } else { usage() }), window, cx);
                shell.event(Event::Issues(issues()), window, cx);
                shell.event(Event::Limits(Ok(!empty)), window, cx);
                if !empty {
                    // The last minutes, with a break in them, as when nobody was connected.
                    let now = crate::wire::now();
                    for n in (0..90).filter(|n| !(18..50).contains(n)) {
                        let wave = (n as f32 * 0.37).sin() * 14.0 + (n as f32 * 0.11).sin() * 22.0;
                        shell.measured_at(now - (100 - n) * 5_500, machines((38.0 + wave).clamp(2.0, 99.0)), cx);
                    }
                    for (n, busy) in [12.0, 30.0, 55.0, 41.0, 78.0, 23.0].into_iter().enumerate() {
                        shell.measured_at(now - (5 - n as i64) * 8_000, machines(busy), cx);
                    }
                }
                if !empty {
                    shell.total = crate::gui::total::Total::sample();
                }
                shell.go(crate::tui::Tab::Overview, window, cx);
            });
            kept = Some(shell.clone());
            let view: gpui_kit::AnyView = if desk { cx.new(|_| Desk(shell)).into() } else { shell.into() };
            cx.new(|cx| gpui_kit::base::Root::new(view, window, cx))
        })?;
        let shots = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/shots");
        std::fs::create_dir_all(&shots)?;
        let shell = kept.context("the window did not open")?;
        let mut preview = Self { cx, window: handle.into(), shell, shots, web, _folder: folder, _tokio: tokio };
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

    /// The system holds the window, as it does while the person drags it, and work goes on all the while.
    fn hold(&mut self, time: Duration) -> Result<()> {
        self.cx.update_window(self.window, |_, _, cx| {
            let until = Instant::now() + time;
            while Instant::now() < until {
                cx.background_executor().run_until_parked();
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    }

    /// Writes a file into the project, as somebody else would.
    pub fn write(&self, name: &str, text: &str) {
        std::fs::write(self._folder.join("game").join(name), text).unwrap();
    }

    /// What git says about the project.
    pub fn git(&self, args: &[&str]) -> String {
        git::git(&self._folder.join("game"), args).unwrap_or_else(|error| format!("{error:#}"))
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

    /// Every button that runs a command of an answer.
    pub fn runs(&mut self) -> Result<Vec<String>> {
        let ids = self.ids()?.into_iter().filter_map(|line| line.split(' ').next().map(String::from));
        Ok(ids.filter(|id| id.starts_with("run-code-")).collect())
    }

    /// What was copied last.
    pub fn copied(&mut self) -> String {
        self.cx.update(|cx| cx.read_from_clipboard()).and_then(|item| item.text()).unwrap_or_default()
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
        while !self.session_text().contains(text) && !self.state().contains(text) {
            if Instant::now() > until {
                bail!("{text:?} never came:\n{}\n{}", self.session_text(), self.state());
            }
            std::thread::sleep(Duration::from_millis(20));
            self.settle()?;
        }
        self.settle()
    }

    /// One step, such as `click:page-Usage`, `type:hello`, `press:enter`, `read:api@studio` or `shot:name`.
    /// With `early:` before it, only the beginning of what then moves is drawn. With `held:`, the system holds the window right
    /// after it.
    pub fn step(&mut self, step: &str) -> Result<()> {
        if let Some(step) = step.strip_prefix("held:") {
            self.act(step)?;
            self.hold(Duration::from_millis(400))?;
            return self.settle();
        }
        if let Some(step) = step.strip_prefix("early:") {
            self.act(step)?;
            for wait in [0, 45, 45] {
                self.cx.run_until_parked();
                self.cx.advance_clock(Duration::from_millis(wait));
                self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx))?;
            }
            return Ok(());
        }
        self.act(step)?;
        // A picture is of what is there now.
        if step.starts_with("shot:") { Ok(()) } else { self.settle() }
    }

    fn act(&mut self, step: &str) -> Result<()> {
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
            // The same for an app of this computer. The person is asked in the meantime, so nobody waits for it here.
            "computer" => {
                let (tool, with) = rest.split_once(' ').unwrap_or((&rest, "{}"));
                let (desk, talk) = self.cx.update(|cx| match &shell.read(cx).place {
                    super::Place::Talk(id) => (shell.read(cx).chats.desk.clone(), id.clone()),
                    _ => (shell.read(cx).chats.desk.clone(), String::new()),
                });
                let tool = format!("{}{tool}", crate::operate::WAY);
                let wanted = crate::browse::Wanted { talk, tool, with: serde_json::from_str(with)? };
                self._tokio.spawn(async move { desk.call(&wanted).await });
            }
            // As if the agent of the open session wanted something of the browser: a tool, and what it is given as JSON.
            "agent" => {
                let (tool, with) = rest.split_once(' ').unwrap_or((&rest, "{}"));
                let talk = self.cx.update(|cx| match &shell.read(cx).place {
                    super::Place::Talk(id) => id.clone(),
                    _ => String::new(),
                });
                let wanted = crate::browse::Wanted { talk, tool: tool.into(), with: serde_json::from_str(with)? };
                let web = self.web.clone();
                let answer = self._tokio.block_on(async move { web.call(&wanted).await });
                anyhow::ensure!(!answer.failed, "{}", answer.text);
            }
            _ => self.cx.update_window(self.window, |_, window, cx| {
                match verb {
                    "click" => {
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == rest);
                        let found = window.elements().into_iter().find(|e| known(e) || e.label() == Some(&rest));
                        let found = found.with_context(|| format!("there is no {rest}"))?;
                        click_at(found.bounds().center(), window, cx);
                    }
                    // With the other button, for the menu that belongs to it.
                    "right" => {
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == rest);
                        let found = window.elements().into_iter().find(known);
                        let at = found.with_context(|| format!("there is no {rest}"))?.bounds().center();
                        window.pointer_move(at, None, cx);
                        window.pointer_down(at, MouseButton::Right, cx);
                        window.pointer_up(at, MouseButton::Right, cx);
                    }
                    // Rests there until the tooltip has come.
                    "hover" => {
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == rest);
                        let found = window.elements().into_iter().find(|e| known(e) || e.label() == Some(&rest));
                        let found = found.with_context(|| format!("there is no {rest}"))?;
                        window.pointer_move(found.bounds().center(), None, cx);
                    }
                    "over" => {
                        let (x, y) = rest.split_once(',').context("over:X,Y")?;
                        window.pointer_move(gpui_kit::point(px(x.parse()?), px(y.parse()?)), None, cx);
                    }
                    "at" => {
                        let (x, y) = rest.split_once(',').context("at:X,Y")?;
                        click_at(gpui_kit::point(px(x.parse()?), px(y.parse()?)), window, cx);
                    }
                    // Marks the text of an element, from its beginning to its end.
                    "mark" => {
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|id| id.to_string() == rest);
                        let found = window.elements().into_iter().find(known);
                        let at = found.with_context(|| format!("there is no {rest}"))?.bounds();
                        let inside = |x: f32, y: f32| at.origin + gpui_kit::point(px(x), px(y));
                        let (wide, high) = (at.size.width.as_f32(), at.size.height.as_f32());
                        window.pointer_move(inside(1.0, 1.0), None, cx);
                        window.pointer_down(inside(1.0, 1.0), MouseButton::Left, cx);
                        // A hand comes over the text on its way, and not only to both ends.
                        for n in 1..(high / 8.0) as usize {
                            for part in [0.05, 0.5, 0.95] {
                                window.pointer_move(inside(wide * part, n as f32 * 8.0), Some(MouseButton::Left), cx);
                            }
                        }
                        window.pointer_move(inside(wide - 1.0, high - 1.0), Some(MouseButton::Left), cx);
                        window.pointer_up(inside(wide - 1.0, high - 1.0), MouseButton::Left, cx);
                    }
                    // Files of the project from another program, held over the middle of the window, and let go there.
                    "holds" => {
                        let paths = rest.split(',').map(|name| self._folder.join("game").join(name));
                        let (size, paths) = (window.viewport_size(), gpui_kit::ExternalPaths(paths.collect()));
                        let position = gpui_kit::point(size.width * 0.6, size.height * 0.4);
                        window.dispatch_event(gpui_kit::PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }), cx);
                        window.render_frame(cx);
                    }
                    "lets-go" => {
                        let position = window.mouse_position();
                        window.dispatch_event(gpui_kit::PlatformInput::FileDrop(FileDropEvent::Submit { position }), cx);
                    }
                    // Somewhere inside of an element, counted from its corner.
                    "in" => {
                        let mut parts = rest.split(',');
                        let id = parts.next().unwrap_or_default();
                        let known = |e: &ElementSnapshot| e.path().last().is_some_and(|known| known.to_string() == id);
                        let found = window.elements().into_iter().find(known).with_context(|| format!("there is no {id}"))?;
                        let mut side = || parts.next().unwrap_or_default().parse::<f32>().map(px);
                        click_at(found.bounds().origin + gpui_kit::point(side()?, side()?), window, cx);
                    }
                    "type" => window.input(&rest, cx),
                    // A picture as from the clipboard.
                    "picture" => shell.update(cx, |shell, cx| {
                        let picture = image::RgbaImage::from_fn(160, 100, |x, y| {
                            let light = (x + y) as u8;
                            image::Rgba([light, light, light, 255])
                        });
                        let mut bytes = std::io::Cursor::new(Vec::new());
                        picture.write_to(&mut bytes, image::ImageFormat::Png)?;
                        let picture = Image::from_bytes(ImageFormat::Png, bytes.into_inner());
                        anyhow::ensure!(shell.paste(&ClipboardItem::new_image(&picture), window, cx), "it was not taken");
                        anyhow::Ok(())
                    })?,
                    // Written as on a Mac. Elsewhere it is the other key, with shift where a terminal needs that one itself.
                    "press" if cfg!(target_os = "macos") => window.press(&rest, cx),
                    "press" => {
                        let in_terminal = window.context_stack().iter().any(|c| c.contains(super::terminal::CONTEXT));
                        let letter =
                            rest.strip_prefix("cmd-").is_some_and(|key| key.len() == 1 && key.chars().all(char::is_alphabetic));
                        let shift = letter && (in_terminal || rest == "cmd-w");
                        window.press(&rest.replace("cmd-", if shift { "ctrl-shift-" } else { "ctrl-" }), cx)
                    }
                    // As if another computer of the person asked for something here.
                    "job" => shell.update(cx, |shell, cx| {
                        let (by, room, at) = ("ui@desk".into(), "game".into(), now());
                        let job = JobView { id: "j-1".into(), by, room, text: rest, here: true, at, ..JobView::default() };
                        shell.begin_job(job, cx);
                    }),
                    // As if the newest task that was handed out came to this.
                    "ends" => shell.update(cx, |shell, cx| {
                        let Some(mut d) = shell.brain.data.clone() else { return };
                        d.jobs.iter_mut().take(1).for_each(|j| (j.state, j.note) = (rest.clone(), "All 14 pass".into()));
                        shell.event(Event::Data(Ok(Box::new(d))), window, cx);
                    }),
                    // As if so many minutes had passed for the automations.
                    "later" => {
                        let minutes = rest.parse()?;
                        shell.update(cx, |shell, cx| shell.plans_later(minutes, cx));
                    }
                    // As if the background program were of another version.
                    "older" => shell.update(cx, |shell, _| shell.other_version = Some(rest)),
                    // As if the app was just put into its folder, and the command is not there.
                    "command" => shell.update(cx, |shell, cx| {
                        shell.command = match rest.as_str() {
                            "missing" => crate::reach::Stands::Missing,
                            _ => crate::reach::Stands::Older("/opt/bin/kinwire".into(), rest),
                        };
                        cx.notify();
                    }),
                    // As if the system drew no frame, as some do on Linux.
                    "frame" => super::parts::set_own_frame(rest == "own"),
                    // Or from before agents could work together, which has the same version.
                    "behind" => shell.update(cx, |shell, cx| {
                        let Some(mut d) = shell.brain.data.clone() else { return };
                        (d.speaks, d.has) = (rest.parse().unwrap_or_default(), Vec::new());
                        shell.event(Event::Data(Ok(Box::new(d))), window, cx);
                    }),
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
        Ok(())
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
        let web = self.web.clone();
        self._tokio.block_on(async move { web.end().await });
        let _ = std::fs::remove_dir_all(&self._folder);
    }
}

/// What the example runs: options that begin with dashes, and then steps.
pub fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let (options, steps): (Vec<_>, Vec<_>) = args.partition(|a| a.starts_with("--"));
    let has = |name: &str| options.iter().any(|o| o == name);
    // Or any other size, such as --size=820x1200.
    let size = options.iter().find_map(|o| o.strip_prefix("--size=")?.split_once('x'));
    let (wide, high) = match size {
        Some((wide, high)) => (wide.parse()?, high.parse()?),
        None if has("--small") => (820.0, 520.0),
        None => (1180.0, 760.0),
    };
    let mut preview =
        Preview::with_glass(wide, high, (has("--light"), !has("--grey"), has("--empty")), !has("--solid"), !has("--solid"))?;
    for step in steps {
        preview.step(&step).with_context(|| format!("step {step:?}"))?;
    }
    Ok(())
}
