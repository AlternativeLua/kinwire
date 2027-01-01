use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::mcp;
use kinwire::node::Node;
use kinwire::providers;
use kinwire::store::Forget;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

/// Prints a line. When nobody reads on, as with `kinwire log | head`, the program just ends.
macro_rules! println {
    ($($part:tt)*) => {
        {
            use std::io::Write as _;
            if writeln!(std::io::stdout(), $($part)*).is_err() {
                std::process::exit(0);
            }
        }
    };
}

mod commands;
mod hooks;
mod others;

/// A private, encrypted line between coding agents on different computers and accounts.
///
/// Run it without a command to open the overview: every computer, agent, lock and message on one screen.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Name this computer and yourself, as others will see them
    Init {
        /// Short name for this computer, such as `laptop`
        #[arg(long)]
        device: String,
        /// Your name, shown to people you pair with
        #[arg(long)]
        person: String,
    },
    /// Open the overview screen
    Overview,
    /// Open the window, with the overview and sessions in it
    #[cfg(feature = "gui")]
    App,
    /// Show this computer, its rooms and the computers it is paired with
    Status,
    /// Show which files are locked, and by whom
    Locks,
    /// Release a lock held here, or work past one held on another computer
    Unlock {
        /// The file or folder as `kinwire locks` shows it
        file: String,
    },
    /// Show the open issues of the project in this folder, and which agent is on which
    Issues {
        #[command(subcommand)]
        command: Option<IssuesCmd>,
    },
    /// Show the test runs, or start one and take part
    Tests {
        #[command(subcommand)]
        command: Option<TestsCmd>,
    },
    /// Begin a session with a task on another computer of yours, on `any` that is idle, or `here`: `kinwire hand-out desk Run the tests`
    HandOut {
        computer: String,
        /// The coding agent that is to do it, such as codex or grok
        #[arg(long)]
        agent: Option<String>,
        #[arg(required = true)]
        task: Vec<String>,
    },
    /// Show the tasks that were handed out between your computers
    Jobs,
    /// Show which agents have more say, or change it: `kinwire level api lead`
    Level {
        /// An open session here, or a paired computer (for the most say its agents can have here)
        who: Option<String>,
        /// lead, member or helper; for another person's computer also `default`, which never puts them above yours
        #[arg(requires = "who")]
        level: Option<String>,
    },
    /// Name people in the commits their agents helped with
    #[command(subcommand)]
    Coauthor(CoauthorCmd),
    /// Write to an agent (api@laptop), a room (#game) or a person (human@laptop) yourself
    Say {
        to: String,
        #[arg(required = true)]
        text: Vec<String>,
        /// Get through quiet mode
        #[arg(long)]
        urgent: bool,
    },
    /// Hold incoming messages for a while: `kinwire quiet 2h`, or `kinwire quiet off`
    Quiet {
        /// Such as 30m, 2h or 1d
        time: Option<String>,
        /// Only for one session here
        #[arg(long)]
        agent: Option<String>,
    },
    /// Delete messages from this computer for good
    #[command(group = clap::ArgGroup::new("what").required(true))]
    Forget {
        #[arg(long, group = "what")]
        all: bool,
        /// Older than this many days
        #[arg(long, group = "what")]
        older_than: Option<i64>,
        /// With this computer
        #[arg(long, group = "what")]
        with: Option<String>,
        #[arg(long, group = "what")]
        room: Option<String>,
    },
    /// Show the settings, or change one: `kinwire set locks manual`
    Set {
        name: Option<String>,
        value: Option<String>,
        /// Only in this room; the value `default` goes back to what counts everywhere
        #[arg(long)]
        room: Option<String>,
    },
    /// Open the agent and account chosen for this project: `kinwire set account codex/work --room game`
    Open {
        /// Another one just for now, such as work, codex, grok/work, antigravity or ollama/qwen3:8b
        #[arg(long)]
        with: Option<String>,
        /// Passed on to the agent
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Show the agents Kinwire works with, or set one up: gets its command, adds Kinwire and signs you in
    Connect {
        agent: Option<String>,
        /// Take Kinwire out of it again
        #[arg(long, requires = "agent")]
        remove: bool,
        /// Do not ask first
        #[arg(long, short, requires = "agent", conflicts_with = "remove")]
        yes: bool,
    },
    /// Open Claude Code with the account chosen for this project
    Claude {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Link project folders to rooms
    #[command(subcommand)]
    Room(RoomCmd),
    /// Make a one-time code that pairs another computer with this one
    Invite {
        /// The other computer is mine: it may reach every session here
        #[arg(long, conflicts_with = "room")]
        mine: bool,
        /// A room to share with another person (repeat for more)
        #[arg(long)]
        room: Vec<String>,
        /// How long the code works
        #[arg(long, default_value_t = 15)]
        minutes: i64,
        /// Show the long code, for a computer with kinwire 0.3.0 or older
        #[arg(long)]
        long: bool,
    },
    /// Pair with the computer that made this code
    Join {
        #[arg(required = true)]
        code: Vec<String>,
        /// This computer also takes work from your others while it is idle
        #[arg(long)]
        take_work: bool,
    },
    /// Give several of your computers one name, and work to all of them together
    #[command(subcommand)]
    Cluster(ClusterCmd),
    /// Manage paired computers
    #[command(subcommand)]
    Peer(PeerCmd),
    /// Measure the round trip to a paired computer
    Ping {
        computer: String,
        #[arg(long, default_value_t = 10)]
        count: usize,
    },
    /// Show recent messages in and out of this computer
    Log {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Choose how computers find each other: public, direct, or your own relay's https:// address
    Network { mode: String },
    /// Start the background program
    Start,
    /// Stop the background program
    Stop,
    /// Restart the background program
    Restart,
    #[command(hide = true)]
    Daemon,
    #[command(hide = true)]
    Mcp,
    /// The browser of the window, for an agent in it.
    #[command(hide = true)]
    Browser { socket: std::path::PathBuf, talk: String },
    /// The apps of this computer, for an agent in the window.
    #[command(hide = true)]
    Computer { socket: std::path::PathBuf, talk: String },
    #[command(hide = true)]
    Statusline,
    #[command(hide = true)]
    Hook {
        event: String,
        file: Option<PathBuf>,
        /// The agent that calls it, where it is not Claude Code
        #[arg(long)]
        from: Option<String>,
    },
}

#[derive(Subcommand)]
enum IssuesCmd {
    /// End an agent's claim on an issue
    Free {
        /// The number of the issue
        issue: String,
    },
}

#[derive(Subcommand)]
enum TestsCmd {
    /// Start a run from a Markdown list with one check per line, such as `- mac: The app opens`
    Start {
        file: PathBuf,
        /// Only needed when the file is in no linked folder
        #[arg(long)]
        room: Option<String>,
    },
    /// Say that a check passed on this computer
    Pass {
        check: u32,
        note: Vec<String>,
        #[arg(long)]
        run: Option<String>,
    },
    /// Say that a check failed on this computer, and what went wrong
    Fail {
        check: u32,
        #[arg(required = true)]
        note: Vec<String>,
        #[arg(long)]
        run: Option<String>,
    },
    /// Leave a check out on this computer
    Skip {
        check: u32,
        note: Vec<String>,
        #[arg(long)]
        run: Option<String>,
    },
    /// Give a check free that an agent has taken and no longer does
    Free {
        check: u32,
        #[arg(long)]
        run: Option<String>,
    },
    /// Do all checks of a run once more
    Again { run: String },
    /// Remove a run and its results
    Remove { run: String },
}

#[derive(Subcommand)]
enum ClusterCmd {
    /// Make a cluster, or choose its computers anew
    Set {
        name: String,
        computers: Vec<String>,
    },
    /// Make one code that adds several of your computers to it
    Invite {
        name: String,
        /// How many computers may use the code
        #[arg(long)]
        count: usize,
        /// How long the code works
        #[arg(long, default_value_t = 60)]
        minutes: i64,
    },
    /// Its computers stay paired
    Remove {
        name: String,
    },
    List,
}

#[derive(Subcommand)]
enum RoomCmd {
    /// Sessions opened in this folder join the room
    Add {
        name: String,
        folder: PathBuf,
    },
    /// Unlink a room from its folder
    Remove {
        name: String,
    },
    List,
}

#[derive(Subcommand)]
enum CoauthorCmd {
    /// Show who can be named, and who is
    List,
    /// Say how others may name you: your GitHub username, or an address with --email
    Me {
        github: Option<String>,
        #[arg(long, conflicts_with = "github")]
        email: Option<String>,
        /// Take it back
        #[arg(long, conflicts_with_all = ["github", "email"])]
        clear: bool,
    },
    /// Name people whose agent wrote to the session that commits, in the last few hours
    Helped,
    /// Name everyone who shares the room
    Everyone,
    Off,
    /// Agree to name the person at this computer
    Allow {
        computer: String,
    },
    Deny {
        computer: String,
    },
}

#[derive(Subcommand)]
enum PeerCmd {
    List,
    /// Stop all contact until you resume it
    Pause {
        computer: String,
    },
    Resume {
        computer: String,
    },
    /// Unpair a computer
    Remove {
        computer: String,
    },
    Rename {
        computer: String,
        name: String,
    },
    /// Replace the rooms another person's computer may use
    Rooms {
        computer: String,
        rooms: Vec<String>,
    },
}

/// Pairing and sharing are the user's decisions, so an agent may not make them on its own.
fn person_only() -> Result<()> {
    if !std::io::stdin().is_terminal() || in_agent() {
        bail!("only a person can do this. Ask your user to run it in their own terminal");
    }
    Ok(())
}

fn in_agent() -> bool {
    std::env::var_os("CLAUDECODE").is_some() || providers::started_by().is_some_and(|(p, _)| p.hooked())
}

/// Opened from the desktop, there are no arguments and no terminal.
#[cfg(feature = "gui")]
fn in_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| kinwire::reach::in_bundle(&exe))
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

#[tokio::main]
async fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("KINWIRE_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("error,kinwire=info"));
    #[cfg(not(feature = "gui"))]
    let out = std::io::stderr;
    // What Kinwire says itself has another target.
    #[cfg(feature = "gui")]
    let out = tracing_subscriber::fmt::writer::MakeWriterExt::with_filter(std::io::stderr, |about: &tracing::Metadata<'_>| {
        about.target() != "log" || !kinwire::gui::is_leaving()
    });
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(out).with_ansi(false).init();
    let command = match Cli::parse().command {
        Some(command) => command,
        #[cfg(feature = "gui")]
        None if in_bundle() => Cmd::App,
        None if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() => Cmd::Overview,
        None => Cmd::Status,
    };
    if let Err(error) = run(command).await {
        eprintln!("kinwire: {error:#}");
        std::process::exit(1);
    }
}

/// What an agent may run as well: it only shows something, or starts what should be running anyway.
fn only_looks(command: &Cmd) -> bool {
    matches!(
        command,
        Cmd::Status
            | Cmd::Start
            | Cmd::Restart
            | Cmd::Ping { .. }
            | Cmd::Log { .. }
            | Cmd::Locks
            | Cmd::Jobs
            | Cmd::Issues { command: None }
            | Cmd::Tests { command: None }
            | Cmd::Set { name: None, .. }
            | Cmd::Connect { agent: None, .. }
            | Cmd::Quiet { time: None, .. }
            | Cmd::Level { level: None, .. }
            | Cmd::Coauthor(CoauthorCmd::List)
            | Cmd::Room(RoomCmd::List)
            | Cmd::Cluster(ClusterCmd::List)
            | Cmd::Peer(PeerCmd::List)
    )
}

async fn run(command: Cmd) -> Result<()> {
    let home = Home::find()?;
    match command {
        Cmd::Daemon => {
            let _ = rustix::process::setsid();
            let _lock = home.lock()?;
            let node = Node::start(&home).await?;
            return ipc::serve(node, &home).await;
        }
        Cmd::Mcp => return mcp::serve(home).await,
        Cmd::Computer { socket, talk } => return kinwire::operate::serve(socket, talk).await,
        Cmd::Browser { socket, talk } => return kinwire::browse::serve(socket, talk).await,
        #[cfg(feature = "gui")]
        Cmd::App => {
            // It has no terminal when it is opened from the desktop, so only this can be asked.
            anyhow::ensure!(!in_agent(), "only a person can open the window. Ask your user to do it");
            return kinwire::gui::open(home).await;
        }
        Cmd::Statusline => return hooks::status_line(&home).await,
        Cmd::Hook { event, from: Some(from), .. } => return others::run(&home, &event, &from).await,
        Cmd::Hook { event, file, .. } => return hooks::run(&home, &event, file).await,
        _ if !only_looks(&command) => person_only()?,
        // An agent does not put back on what the person switched off.
        _ if home.stopped().exists() && !ipc::running(&home).await && person_only().is_err() => {
            bail!("your user has stopped kinwire. They can start it again with: kinwire start")
        }
        Cmd::Restart => ipc::stop(&home).await?,
        _ => {}
    }
    if matches!(command, Cmd::Stop) {
        ipc::stop(&home).await?;
        kinwire::home::private().create(true).truncate(true).write(true).open(home.stopped())?;
        return Ok(());
    }
    ipc::ensure_running(&home).await?;
    let status: ipc::Status = ipc::call(&home, &Request::Status).await?;
    match command {
        Cmd::Overview => kinwire::tui::open(home).await,
        Cmd::Init { device, person } => commands::init(&home, device, person).await,
        Cmd::Status => commands::status(&home, &status).await,
        Cmd::Locks => commands::locks(&home).await,
        Cmd::Unlock { file } => commands::unlock(&home, file).await,
        Cmd::HandOut { computer, agent, task } => commands::hand_out(&home, computer, agent, task.join(" ")).await,
        Cmd::Jobs => commands::jobs(&home).await,
        Cmd::Issues { command } => commands::issue_command(&home, command).await,
        Cmd::Tests { command } => commands::test_command(&home, command).await,
        Cmd::Level { who: Some(who), level: Some(level) } => commands::set_level(&home, who, level).await,
        Cmd::Level { who, .. } => commands::levels(&home, who).await,
        Cmd::Coauthor(command) => commands::coauthor(&home, command, &status).await,
        Cmd::Say { to, text, urgent } => commands::say(&home, to, text.join(" "), urgent).await,
        Cmd::Quiet { time, agent } => commands::quiet(&home, time, agent).await,
        Cmd::Forget { all, older_than, with, room } => {
            let (what, words) = match (all, older_than, with, room) {
                (true, ..) => (Forget::All, "all messages".to_string()),
                (_, Some(days), ..) => (Forget::OlderThan { days }, format!("messages older than {days} days")),
                (_, _, Some(computer), _) => (Forget::With { computer: computer.clone() }, format!("messages with {computer}")),
                (_, _, _, Some(name)) => (Forget::Room { name: name.clone() }, format!("messages in #{name}")),
                _ => unreachable!(),
            };
            commands::forget(&home, what, words).await
        }
        Cmd::Set { name: None, .. } => commands::settings(&home).await,
        Cmd::Set { name: Some(name), value: None, .. } => bail!("say what {name} should be: kinwire set {name} <value>"),
        Cmd::Set { name: Some(name), value: Some(value), room: Some(room) } => {
            commands::set_in_room(&home, room, name, value).await
        }
        Cmd::Set { name: Some(name), value: Some(value), room: None } => commands::set(&home, name, value).await,
        Cmd::Open { with, args } => commands::open(&home, with, args).await,
        Cmd::Claude { args } => commands::open_claude(&home, args).await,
        Cmd::Connect { agent: None, .. } => commands::agents(),
        Cmd::Connect { agent: Some(agent), remove, yes } => commands::connect(&agent, remove, yes),
        Cmd::Room(command) => commands::room(&home, command).await,
        Cmd::Invite { mine, room, minutes, long } => commands::invite(&home, mine, room, minutes, long).await,
        Cmd::Join { code, take_work } => commands::join(&home, code.join(" "), take_work).await,
        Cmd::Cluster(command) => commands::cluster(&home, command).await,
        Cmd::Peer(command) => commands::peer(&home, command).await,
        Cmd::Ping { computer, count } => commands::ping(&home, computer, count).await,
        Cmd::Log { limit } => commands::log(&home, limit).await,
        Cmd::Network { mode } => commands::network(&home, mode).await,
        Cmd::Start | Cmd::Restart => {
            println!("kinwire is running.");
            Ok(())
        }
        #[cfg(feature = "gui")]
        Cmd::App => unreachable!(),
        Cmd::Stop | Cmd::Daemon | Cmd::Mcp | Cmd::Browser { .. } | Cmd::Computer { .. } | Cmd::Statusline | Cmd::Hook { .. } => {
            unreachable!()
        }
    }
}
