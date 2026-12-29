use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use kinwire::credit::{self, CreditView};
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::issues;
use kinwire::locks::{LockView, Taken, issue_key, issue_name};
use kinwire::mcp;
use kinwire::net::PeerChange;
use kinwire::node::{Caller, Node, Overview, Settings, more_say};
use kinwire::runs::{self, Plan, Planned, Report, RunView};
use kinwire::short;
use kinwire::store::Forget;
use kinwire::wire::{Credit, Invite, Level, Turn, now};
use serde::Deserialize;
use serde_json::json;
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Prints a line. When nobody reads on, as with `kinwire log | head`, the program just ends.
macro_rules! println {
    ($($part:tt)*) => {
        if writeln!(std::io::stdout(), $($part)*).is_err() {
            std::process::exit(0);
        }
    };
}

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
    },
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
    #[command(hide = true)]
    Hook { event: String, file: Option<PathBuf> },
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
    /// Do all checks of a run once more
    Again { run: String },
    /// Remove a run and its results
    Remove { run: String },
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
    if std::env::var_os("CLAUDECODE").is_some() || !std::io::stdin().is_terminal() {
        bail!("only a person can do this. Ask your user to run it in their own terminal");
    }
    Ok(())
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
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
    let command = match Cli::parse().command {
        Some(command) => command,
        None if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() => Cmd::Overview,
        None => Cmd::Status,
    };
    if let Err(error) = run(command).await {
        eprintln!("kinwire: {error:#}");
        std::process::exit(1);
    }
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
        Cmd::Hook { event, file } if event == "commit" => {
            // A commit must never fail because of kinwire.
            if let Some(file) = file
                && let Err(error) = name_coauthors(&home, &file).await
            {
                eprintln!("kinwire: no co-authors were added: {error:#}");
            }
            return Ok(());
        }
        Cmd::Hook { event, .. } if event == "edit" => return before_edit(&home).await,
        Cmd::Hook { event, .. } if event == "prompt" || event == "turn" => return seen(&home).await,
        Cmd::Hook { event, .. } if matches!(event.as_str(), "asks" | "tool" | "idle") => return turned(&home, &event).await,
        Cmd::Hook { event, .. } if event == "start" || event == "end" => return hook(&home, &event).await,
        // A newer plugin may know hooks that this program does not.
        Cmd::Hook { .. } => return Ok(()),
        Cmd::Stop => {
            // Without the background program no lock holds, so this is not for agents.
            person_only()?;
            ipc::stop(&home).await?;
            kinwire::home::private().create(true).truncate(true).write(true).open(home.stopped())?;
            return Ok(());
        }
        Cmd::Restart => ipc::stop(&home).await?,
        Cmd::Status | Cmd::Start | Cmd::Ping { .. } | Cmd::Log { .. } | Cmd::Locks => {}
        Cmd::Issues { command: None } | Cmd::Tests { command: None } => {}
        Cmd::Set { name: None, .. }
        | Cmd::Quiet { time: None, .. }
        | Cmd::Level { level: None, .. }
        | Cmd::Coauthor(CoauthorCmd::List) => {}
        Cmd::Room(RoomCmd::List) | Cmd::Peer(PeerCmd::List) => {}
        _ => person_only()?,
    }
    ipc::ensure_running(&home).await?;
    let ask = async |request: Request| ipc::call::<()>(&home, &request).await;
    let status: ipc::Status = ipc::call(&home, &Request::Status).await?;
    match command {
        Cmd::Init { device, person } => {
            ask(Request::Configure { key: "device".into(), value: device.clone() }).await?;
            ask(Request::Configure { key: "person".into(), value: person }).await?;
            println!("This computer is now called {device}. Next: kinwire room add <name> <folder>");
        }
        Cmd::Status => {
            println!("{} ({}), key {}, version {}", status.device, status.person, status.fingerprint, status.version);
            println!("\nRooms:");
            rooms(&home).await?;
            println!("\nPaired computers:");
            peers(&home).await?;
            println!("\nAgents:");
            let all: Overview = ipc::call(&home, &Request::Overview).await?;
            if all.agents.is_empty() {
                println!("  none are open");
            }
            for a in &all.agents {
                println!("  {}{}", a.address, mcp::standing_now(&a.agent));
            }
            println!("\nLocked files:");
            locks(&home).await?;
        }
        Cmd::Overview => return kinwire::tui::open(home).await,
        Cmd::Locks => locks(&home).await?,
        Cmd::Issues { command } => issue_command(&home, command).await?,
        Cmd::Tests { command } => test_command(&home, command).await?,
        Cmd::Unlock { file } => {
            let all: Vec<LockView> = ipc::call(&home, &Request::Locks).await?;
            let hits: Vec<_> = all.into_iter().filter(|l| l.path == file).collect();
            if hits.is_empty() {
                bail!("{file} is not locked; see: kinwire locks");
            }
            for l in hits {
                ask(Request::BreakLock { id: l.id }).await?;
                match l.here {
                    true => println!("Released {file}, which {} had.", l.holder),
                    false => {
                        println!("Agents here may now edit {file}. {} still has it locked there, so agree with them.", l.holder)
                    }
                }
            }
        }
        Cmd::Level { who: Some(who), level: Some(level) } => {
            let level = if level == "default" { None } else { Some(Level::parse(&level)?) };
            let all: Overview = ipc::call(&home, &Request::Overview).await?;
            let own = format!("@{}", all.device);
            let session = who.strip_suffix(&own).unwrap_or(&who);
            let is_session = !who.starts_with('@') && all.agents.iter().any(|a| a.address == format!("{session}{own}"));
            let peer = all.peers.iter().find(|p| p.name == who.strip_prefix('@').unwrap_or(&who));
            let done: String = match (is_session, peer) {
                (true, Some(_)) if session == who => {
                    bail!(
                        "{who} is a session here and also a computer; write {who}{own} for the session, or @{who} for the computer"
                    )
                }
                (true, _) => {
                    let Some(level) = level else { bail!("a session is a lead, member or helper") };
                    ipc::call(&home, &Request::SetLevel { session: session.into(), level }).await?
                }
                (false, Some(p)) => {
                    if let Some(level) = level.filter(|l| !p.mine && *l != Level::Helper) {
                        println!("{}", more_say(&p.person, level));
                        if !confirm("Allow it?")? {
                            println!("Nothing was changed.");
                            return Ok(());
                        }
                    }
                    ipc::call(&home, &Request::SetTrust { computer: p.name.clone(), level }).await?
                }
                _ => bail!(
                    "there is no open session or paired computer called {who}. The level of another computer's agent is set over there"
                ),
            };
            println!("Done: {done}.");
        }
        Cmd::Level { who, .. } => {
            let all: Overview = ipc::call(&home, &Request::Overview).await?;
            let mut agents: Vec<_> =
                all.agents.iter().filter(|a| who.as_ref().is_none_or(|w| a.address.starts_with(w.as_str()))).collect();
            agents.sort_by_key(|a| std::cmp::Reverse(a.agent.level));
            for a in &agents {
                let whose = a.person.as_ref().map(|p| format!(" ({p})")).unwrap_or_default();
                println!("  {:7} {}{whose}", a.agent.level.name(), a.address);
            }
            if agents.is_empty() {
                println!("  no agents are open");
            }
            println!("\nNew sessions here start as {}. Change that with: kinwire set level <level>", all.settings.level.name());
            for p in all.peers.iter().filter(|p| !p.mine) {
                match p.trust {
                    None => println!("Agents of {} ({}) never have more say than yours.", p.name, p.person),
                    Some(level) => println!("Agents of {} ({}) count here as {} at most.", p.name, p.person, level.name()),
                }
            }
        }
        Cmd::Coauthor(command) => coauthor(&home, command, &status).await?,
        Cmd::Say { to, text, urgent } => {
            let request = Request::Say { to: Some(to), text: text.join(" "), reply_to: None, urgent };
            for r in ipc::call::<ipc::Receipts>(&home, &request).await? {
                println!("{}: {}", r.to, r.result);
            }
        }
        Cmd::Quiet { time: None, .. } => {
            let s: Settings = ipc::call(&home, &Request::Settings).await?;
            match s.quiet_until > now() {
                true => println!("Quiet mode is on for {} more min.", ((s.quiet_until - now()) as u64).div_ceil(60_000)),
                false => println!("Quiet mode is off. Turn it on with: kinwire quiet 2h"),
            }
        }
        Cmd::Quiet { time: Some(time), agent } => {
            let minutes = if time == "off" { None } else { Some(length(&time)?) };
            let done: String = ipc::call(&home, &Request::Quiet { session: agent, minutes }).await?;
            println!("Done: {done}. Messages marked urgent by people and leads still get through.");
        }
        Cmd::Forget { all, older_than, with, room } => {
            let (what, words) = match (all, older_than, with, room) {
                (true, ..) => (Forget::All, "all messages".to_string()),
                (_, Some(days), ..) => (Forget::OlderThan { days }, format!("messages older than {days} days")),
                (_, _, Some(computer), _) => (Forget::With { computer: computer.clone() }, format!("messages with {computer}")),
                (_, _, _, Some(name)) => (Forget::Room { name: name.clone() }, format!("messages in #{name}")),
                _ => unreachable!(),
            };
            println!(
                "This deletes {words} from this computer. The other side keeps its own copy, and messages on their way stay."
            );
            if !confirm("It cannot be undone. Delete them?")? {
                println!("Nothing was deleted.");
                return Ok(());
            }
            let (count, wiped): (usize, bool) = ipc::call(&home, &Request::Forget { what }).await?;
            println!("Deleted {count}.");
            if !wiped {
                println!("Another program has the database open. The text is wiped from the files once that program closes it.");
            }
        }
        Cmd::Set { name: Some(name), value: Some(value), room: Some(room) } => {
            let value = Some(value).filter(|v| v != "default");
            let words = value.clone().unwrap_or_else(|| "as everywhere else".into());
            ask(Request::ConfigureRoom { room: room.clone(), key: name.clone(), value }).await?;
            println!("{name} in #{room} is now {words}.");
        }
        Cmd::Set { name: Some(name), value: Some(value), room: None } => {
            if name == "network" {
                bail!("use: kinwire network {value}");
            }
            if !matches!(
                name.as_str(),
                "locks" | "lock-minutes" | "lock-scope" | "level" | "coauthor" | "coauthor-hours" | "receipts" | "keep-days"
            ) {
                bail!("there is no setting called {name}; see: kinwire set");
            }
            ask(Request::Configure { key: name.clone(), value: value.clone() }).await?;
            println!("{name} is now {value}.");
            if name == "coauthor" {
                hooks(&home, value != "off").await?;
            }
        }
        Cmd::Set { name: Some(name), value: None, .. } => bail!("say what {name} should be: kinwire set {name} <value>"),
        Cmd::Set { name: None, .. } => {
            let s: Settings = ipc::call(&home, &Request::Settings).await?;
            println!("locks           {:10} auto (editing locks a file), manual (only what agents lock by name) or off", s.locks);
            println!("lock-minutes    {:<10} how long a file stays locked after an edit", s.lock_minutes);
            println!(
                "lock-scope      {:10} project (locks count everywhere) or branch (only on the same git branch)",
                s.lock_scope
            );
            println!(
                "receipts        {:10} on or off: tell senders when their message was read",
                if s.receipts { "on" } else { "off" }
            );
            println!("keep-days       {:<10} how long messages are kept here", s.keep_days);
            println!("level           {:10} lead, member or helper: what new sessions here start as", s.level.name());
            println!("coauthor        {:10} off, helped or everyone; see: kinwire coauthor list", s.coauthor);
            println!("coauthor-hours  {:<10} how far back help counts", s.coauthor_hours);
            println!("network         {:10} change with: kinwire network <mode>", s.network);
            let all: Overview = ipc::call(&home, &Request::Overview).await?;
            for (room, key, value) in all.room_settings {
                println!("in #{room}: {key} {value}");
            }
        }
        Cmd::Room(RoomCmd::List) => rooms(&home).await?,
        Cmd::Room(RoomCmd::Add { name, folder }) => {
            let path = std::path::absolute(folder)?;
            ask(Request::SaveRoom { name: name.clone(), path: path.clone() }).await?;
            println!("Sessions in {} are now in #{name}.", path.display());
            let settings: Settings = ipc::call(&home, &Request::Settings).await?;
            if settings.coauthor != "off" {
                hooks(&home, true).await?;
            }
        }
        Cmd::Room(RoomCmd::Remove { name }) => {
            let rooms: ipc::Rooms = ipc::call(&home, &Request::Rooms).await?;
            ask(Request::RemoveRoom { name: name.clone() }).await?;
            // Another room may use the same repository, whose hook then comes back.
            let (gone, kept): (Vec<_>, Vec<_>) = rooms.into_iter().partition(|(n, _)| *n == name);
            let settings: Settings = ipc::call(&home, &Request::Settings).await?;
            credit::sync_hooks(&gone, false);
            if settings.coauthor != "off" {
                credit::sync_hooks(&kept, true);
            }
            println!("#{name} is no longer linked to a folder.");
        }
        Cmd::Invite { mine, room, minutes, long } => {
            if status.device == "this-computer" {
                bail!("name this computer first: kinwire init --device laptop --person Sam");
            }
            let code: ipc::Code = ipc::call(&home, &Request::Invite { mine, rooms: room.clone(), minutes }).await?;
            match mine {
                true => println!("This code makes another computer one of YOURS. It can reach every session here."),
                false => println!("This code shares #{} with another person.", room.join(" and #")),
            }
            match code.short.filter(|_| !long) {
                Some(short) => {
                    println!("On the other computer, open kinwire, press a and choose \"I was sent a code\", or run:\n");
                    println!("kinwire join {short}\n");
                }
                None => {
                    println!("Run this on the other computer:\n");
                    println!("kinwire join {}\n", code.long);
                }
            }
            println!("It works once, for {minutes} minutes. Pass it on privately.");
        }
        Cmd::Join { code } => {
            if status.device == "this-computer" {
                bail!("name this computer first: kinwire init --device laptop --person Sam");
            }
            let code = code.join(" ");
            let code = match short::parse(&code) {
                Some(short) => {
                    println!("Looking for the other computer...");
                    ipc::call(&home, &Request::OpenCode { code: short }).await?
                }
                None => code,
            };
            let invite = Invite::decode(&code)?;
            let (person, device) = (kinwire::guard::person(&invite.person), kinwire::guard::slug(&invite.device));
            println!("Invite from {person}, computer {device}, key {}.", invite.addr.id.fmt_short());
            let question = match invite.mine {
                true => "It says this is YOUR OWN computer. It would reach every session here. Is it yours?".to_string(),
                false => format!("Share #{} with {person}?", invite.rooms.join(" and #")),
            };
            if !confirm(&question)? {
                println!("Nothing was changed.");
                return Ok(());
            }
            let paired: ipc::Joined = ipc::call(&home, &Request::Join { code }).await?;
            println!("Paired with {} ({}).", paired.name, paired.person);
            for room in paired.unlinked_rooms {
                println!("Link a folder to #{room}: kinwire room add {room} <folder>");
            }
        }
        Cmd::Peer(PeerCmd::List) => peers(&home).await?,
        Cmd::Peer(command) => {
            let (name, change, done) = match command {
                PeerCmd::Pause { computer } => (computer, PeerChange::Pause, "is paused"),
                PeerCmd::Resume { computer } => (computer, PeerChange::Resume, "is resumed"),
                PeerCmd::Remove { computer } => (computer, PeerChange::Remove, "is no longer paired"),
                PeerCmd::Rename { computer, name } => (computer, PeerChange::Rename(name), "is renamed"),
                PeerCmd::Rooms { computer, rooms } => (computer, PeerChange::Rooms(rooms), "has a new list of rooms"),
                PeerCmd::List => unreachable!(),
            };
            ask(Request::ChangePeer { name: name.clone(), change }).await?;
            println!("{name} {done}.");
        }
        Cmd::Ping { computer, count } => {
            let (path, mut times): ipc::Pings = ipc::call(&home, &Request::Ping { name: computer, count }).await?;
            times.sort();
            let ms = |t: u64| t as f64 / 1000.0;
            println!(
                "{path}: fastest {:.2} ms, median {:.2} ms, slowest {:.2} ms over {} round trips",
                ms(times[0]),
                ms(times[times.len() / 2]),
                ms(times[times.len() - 1]),
                times.len()
            );
        }
        Cmd::Log { limit } => {
            let letters: ipc::Letters = ipc::call(&home, &Request::Log { limit }).await?;
            for l in letters {
                println!("[{}] to {}\n{}\n", mcp::fate(&l), l.to, mcp::show(&l));
            }
        }
        Cmd::Network { mode } => {
            ask(Request::Configure { key: "network".into(), value: mode.clone() }).await?;
            ipc::stop(&home).await?;
            ipc::ensure_running(&home).await?;
            println!("Network is now {mode}.");
        }
        Cmd::Start | Cmd::Restart => println!("kinwire is running."),
        Cmd::Stop | Cmd::Daemon | Cmd::Mcp | Cmd::Hook { .. } => unreachable!(),
    }
    Ok(())
}

async fn rooms(home: &Home) -> Result<()> {
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    if rooms.is_empty() {
        println!("  none yet; add one with: kinwire room add <name> <folder>");
    }
    for (name, path) in rooms {
        println!("  #{name}  {}", path.display());
    }
    Ok(())
}

async fn peers(home: &Home) -> Result<()> {
    let peers: ipc::Peers = ipc::call(home, &Request::Peers).await?;
    if peers.is_empty() {
        println!("  none yet; pair one with: kinwire invite --mine, or kinwire invite --room <name>");
    }
    for p in peers {
        let access = if p.mine { "yours, every room".into() } else { format!("{}, #{}", p.person, p.rooms.join(" #")) };
        let state = match (p.paused, p.online, p.path, p.problem) {
            (true, ..) => "paused".into(),
            (_, true, path, _) => format!("online, {} agents, {}", p.agents, path.unwrap_or_else(|| "connecting".into())),
            (_, _, _, Some(problem)) => format!("offline: {problem}"),
            _ => "offline".into(),
        };
        println!("  {} ({access}), key {}: {state}", p.name, p.fingerprint);
    }
    Ok(())
}

async fn locks(home: &Home) -> Result<()> {
    let locks: Vec<LockView> = ipc::call(home, &Request::Locks).await?;
    if locks.is_empty() {
        println!("  none");
    }
    for l in locks {
        let why = l.why.as_ref().map(|w| format!(", \"{w}\"")).unwrap_or_default();
        let past = if l.ignored { ", ignored here" } else { "" };
        println!("  #{}  {}  {}, {}{why}{past}", l.room, l.path, l.holder, mcp::left(&l));
    }
    Ok(())
}

/// The room whose folder this path is in.
async fn room_of(home: &Home, path: &std::path::Path) -> Result<Option<(String, PathBuf)>> {
    let path = std::path::absolute(path)?;
    let path = path.canonicalize().unwrap_or(path);
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    Ok(rooms.into_iter().filter(|(_, folder)| path.starts_with(folder)).max_by_key(|(_, folder)| folder.components().count()))
}

async fn issue_command(home: &Home, command: Option<IssuesCmd>) -> Result<()> {
    let claims: Vec<LockView> = ipc::call(home, &Request::Claims).await?;
    if let Some(IssuesCmd::Free { issue }) = command {
        let key = issue_key(&issue)?;
        let hits: Vec<_> = claims.into_iter().filter(|c| c.path == key).collect();
        if hits.is_empty() {
            bail!("nobody has claimed issue {}", issue_name(&key));
        }
        for c in hits {
            ipc::call::<LockView>(home, &Request::BreakLock { id: c.id }).await?;
            match c.here {
                true => println!("Issue {} is free. {} had it.", issue_name(&key), c.holder),
                false => println!(
                    "Agents here may now claim issue {}. {} still has it there, so agree with them.",
                    issue_name(&key),
                    c.holder
                ),
            }
        }
        return Ok(());
    }
    let here = std::env::current_dir()?;
    let room = room_of(home, &here).await?;
    let claims: Vec<LockView> = claims.into_iter().filter(|c| room.as_ref().is_none_or(|(name, _)| c.room == *name)).collect();
    println!("Claimed:");
    if claims.is_empty() {
        println!("  none");
    }
    for c in &claims {
        println!("  {:6} {}  {}", issue_name(&c.path), c.holder, c.why.as_deref().unwrap_or_default());
    }
    println!("\nFree:");
    match issues::open(&here).await {
        Err(error) => println!("  not listed: {error:#}"),
        Ok(open) => {
            let around = issues::Around { claims: &claims, login: open.login.clone(), ..Default::default() };
            let fits = issues::fit(&open.list, &around);
            let free: Vec<_> = fits.iter().filter(|f| f.standing < issues::Standing::Taken).collect();
            if free.is_empty() {
                println!("  none");
            }
            for f in free {
                let remarks = if f.remarks.is_empty() { String::new() } else { format!("  ({})", f.remarks.join("; ")) };
                println!("  {:6} {}{remarks}", format!("#{}", f.issue.number), f.issue.title);
            }
        }
    }
    Ok(())
}

async fn test_command(home: &Home, command: Option<TestsCmd>) -> Result<()> {
    let (_, all): (String, Vec<RunView>) = ipc::call(home, &Request::Runs { caller: None }).await?;
    let folder_of = async |id: Option<&String>| -> Result<Option<PathBuf>> {
        let room = all.iter().find(|v| id.is_none_or(|id| v.run.id == *id)).map(|v| v.run.room.clone());
        let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
        Ok(rooms.into_iter().find(|(name, _)| Some(name) == room.as_ref()).map(|(_, path)| path))
    };
    let say = async |state: &str, check: u32, note: Vec<String>, run: Option<String>| -> Result<()> {
        let commit = match folder_of(run.as_ref()).await? {
            Some(folder) => mcp::commit_of(&folder).await.0,
            None => None,
        };
        let note = Some(note.join(" ")).filter(|n| !n.is_empty());
        let report = Box::new(Report { run, check, state: state.into(), note, commit });
        let answer: String = ipc::call(home, &Request::Report { caller: None, report }).await?;
        println!("{answer}");
        Ok(())
    };
    let plan = async |plan: Plan| -> Result<()> {
        let planned: Planned = ipc::call(home, &Request::PlanRun { caller: None, plan: Box::new(plan) }).await?;
        println!("{}", runs::show(&planned.view, None));
        for remark in planned.remarks {
            println!("{remark}");
        }
        Ok(())
    };
    match command {
        None if all.is_empty() => println!("There are no test runs. Start one with: kinwire tests start <file>"),
        None => {
            let texts: Vec<String> = all.iter().map(|v| runs::show(v, Some(kinwire::wire::HUMAN))).collect();
            println!("{}", texts.join("\n\n"));
        }
        Some(TestsCmd::Start { file, room }) => {
            let text = std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("cannot read {}: {e}", file.display()))?;
            let room = match room {
                Some(room) => room,
                None => match room_of(home, &file).await? {
                    Some((room, _)) => room,
                    None => bail!("that file is in no linked folder; say which room with --room"),
                },
            };
            let (title, checks) = runs::checklist(&text);
            let title = title.unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            let folder = std::path::absolute(&file)?.parent().map(PathBuf::from).unwrap_or_default();
            let (commit, branch, missing) = mcp::commit_of(&folder).await;
            plan(Plan { room: Some(room), title, checks, commit, branch, again: None }).await?;
            if let Some(missing) = missing {
                println!("{missing}");
            }
        }
        Some(TestsCmd::Again { run }) => {
            let room = match all.iter().find(|v| v.run.id == run) {
                Some(v) => v.run.room.clone(),
                None => bail!("there is no test run {run}"),
            };
            let (commit, branch, _) = match folder_of(Some(&run)).await? {
                Some(folder) => mcp::commit_of(&folder).await,
                None => (None, None, None),
            };
            plan(Plan { room: Some(room), commit, branch, again: Some(run), ..Plan::default() }).await?;
        }
        Some(TestsCmd::Pass { check, note, run }) => say("pass", check, note, run).await?,
        Some(TestsCmd::Fail { check, note, run }) => say("fail", check, note, run).await?,
        Some(TestsCmd::Skip { check, note, run }) => say("skip", check, note, run).await?,
        Some(TestsCmd::Remove { run }) => {
            ipc::call::<()>(home, &Request::RemoveRun { run: run.clone() }).await?;
            println!("{run} is removed.");
        }
    }
    Ok(())
}

async fn hooks(home: &Home, on: bool) -> Result<()> {
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    for line in credit::sync_hooks(&rooms, on) {
        println!("  {line}");
    }
    Ok(())
}

async fn coauthor(home: &Home, command: CoauthorCmd, status: &ipc::Status) -> Result<()> {
    match command {
        CoauthorCmd::List => {
            let s: Settings = ipc::call(home, &Request::Settings).await?;
            println!("Naming co-authors: {}", s.coauthor);
            match s.credit {
                Some(c) => println!("Others may name you as: {} <{}>", c.name, c.email),
                None => println!("Others cannot name you yet; run: kinwire coauthor me <your GitHub username>"),
            }
            let credits: Vec<CreditView> = ipc::call(home, &Request::Credits).await?;
            println!("\nPeople who want to be named:");
            if credits.is_empty() {
                println!("  none yet; they run: kinwire coauthor me <their GitHub username>");
            }
            for c in credits {
                let state = match c.allowed {
                    true => "you agreed".into(),
                    false => format!("not yet; agree with: kinwire coauthor allow {}", c.computer),
                };
                println!("  {}, {} <{}>: {state}", c.computer, c.credit.name, c.credit.email);
            }
        }
        CoauthorCmd::Me { clear: true, .. } => {
            ipc::call::<()>(home, &Request::SetCredit { credit: None }).await?;
            println!("Others can no longer name you in new commits.");
        }
        CoauthorCmd::Me { github, email, .. } => {
            let email = match (github, email) {
                (Some(name), _) => credit::github_address(&name)?,
                (_, Some(email)) => email,
                _ => bail!("give your GitHub username: kinwire coauthor me <username>"),
            };
            let mine = Credit { name: status.person.clone(), email };
            println!("People you are paired with will see this, and it becomes public in commits they push:");
            println!("  {} <{}>", mine.name, mine.email);
            if !confirm("Share it?")? {
                println!("Nothing was changed.");
                return Ok(());
            }
            ipc::call::<()>(home, &Request::SetCredit { credit: Some(mine) }).await?;
            println!("Shared. Each of them still has to agree to name you.");
        }
        CoauthorCmd::Helped | CoauthorCmd::Everyone | CoauthorCmd::Off => {
            let mode = match command {
                CoauthorCmd::Helped => "helped",
                CoauthorCmd::Everyone => "everyone",
                _ => "off",
            };
            ipc::call::<()>(home, &Request::Configure { key: "coauthor".into(), value: mode.into() }).await?;
            println!("Naming co-authors is now: {mode}");
            hooks(home, mode != "off").await?;
        }
        CoauthorCmd::Allow { computer } => {
            let credit = shown(home, &computer).await?;
            println!("Your commits, which may be public, will name {} <{}>.", credit.name, credit.email);
            if !confirm("Agree?")? {
                println!("Nothing was changed.");
                return Ok(());
            }
            let c: CreditView = ipc::call(home, &Request::AllowCredit { computer, credit, allowed: true }).await?;
            println!("Your commits may now name {} <{}>.", c.credit.name, c.credit.email);
        }
        CoauthorCmd::Deny { computer } => {
            let credit = shown(home, &computer).await?;
            let c: CreditView = ipc::call(home, &Request::AllowCredit { computer, credit, allowed: false }).await?;
            println!("Your commits no longer name {}.", c.credit.name);
        }
    }
    Ok(())
}

async fn shown(home: &Home, computer: &str) -> Result<Credit> {
    let credits: Vec<CreditView> = ipc::call(home, &Request::Credits).await?;
    match credits.into_iter().find(|c| c.computer == computer) {
        Some(c) => Ok(c.credit),
        None => bail!("{computer} has not said how to be named in commits; they run: kinwire coauthor me <GitHub username>"),
    }
}

/// The session a command was started from, if there is one.
fn from_session() -> Option<Caller> {
    Some(Caller {
        session: std::env::var("CLAUDE_CODE_SESSION_ID").ok()?,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: PathBuf::new(),
        socket: None,
    })
}

async fn name_coauthors(home: &Home, file: &std::path::Path) -> Result<()> {
    let here = std::env::current_dir()?;
    let Some(top) = credit::new_commit_in(&here) else { return Ok(()) };
    if !ipc::running(home).await {
        return Ok(());
    }
    let request = Request::CreditFor { top, caller: from_session() };
    let credits: Vec<Credit> = tokio::time::timeout(Duration::from_secs(3), ipc::call(home, &request)).await??;
    match credits.is_empty() {
        true => Ok(()),
        false => credit::add_to_message(&here, file, &credits),
    }
}

#[derive(Deserialize)]
struct EditInput {
    session_id: String,
    cwd: PathBuf,
    tool_input: EditTarget,
}

#[derive(Deserialize)]
struct EditTarget {
    #[serde(alias = "notebook_path")]
    file_path: String,
}

#[derive(Deserialize)]
struct SeenInput {
    session_id: String,
    cwd: PathBuf,
    transcript_path: Option<PathBuf>,
    prompt: Option<String>,
}

/// A message counts as read once it stands in the conversation: in what was just submitted, or in what is written down of it.
async fn seen(home: &Home) -> Result<()> {
    let input: SeenInput = serde_json::from_reader(std::io::stdin().take(64 * 1024 * 1024))?;
    let mark = "[kinwire message ";
    let caller = Caller {
        session: input.session_id,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: input.cwd,
        socket: None,
    };
    if ipc::running(home).await {
        let turn = if input.prompt.is_some() { Turn::Works } else { Turn::Idle };
        ipc::call::<()>(home, &Request::Turn { caller: caller.clone(), turn }).await?;
    }
    // What kinwire, other sessions or Claude Code itself put in begins with a tag.
    if input.prompt.as_ref().is_some_and(|p| !p.trim_start().starts_with('<') && !p.contains(mark)) && ipc::running(home).await {
        let request = Request::PersonWrote { caller: caller.clone() };
        tokio::time::timeout(Duration::from_secs(3), ipc::call::<()>(home, &request)).await??;
    }
    let ids: Vec<String> = match input.prompt {
        Some(prompt) => prompt
            .split(mark)
            .skip(1)
            .filter_map(|rest| rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').next())
            .filter(|id| kinwire::wire::valid_id(id))
            .map(String::from)
            .collect(),
        None if ipc::running(home).await => {
            let waiting: Vec<String> = ipc::call(home, &Request::Unread { caller: caller.clone() }).await?;
            let Some(path) = input.transcript_path.filter(|_| !waiting.is_empty()) else { return Ok(()) };
            let mut file = std::fs::File::open(path)?;
            let length = file.metadata()?.len();
            file.seek(SeekFrom::Start(length.saturating_sub(16 * 1024 * 1024)))?;
            let mut text = Vec::new();
            file.read_to_end(&mut text)?;
            let text = String::from_utf8_lossy(&text);
            waiting.into_iter().filter(|id| text.contains(&format!("{mark}{id}"))).collect()
        }
        None => Vec::new(),
    };
    if !ids.is_empty() && ipc::running(home).await {
        let request = Request::MarkRead { caller, ids };
        tokio::time::timeout(Duration::from_secs(3), ipc::call::<()>(home, &request)).await??;
    }
    Ok(())
}

#[derive(Deserialize)]
struct TurnInput {
    session_id: String,
    cwd: PathBuf,
    #[serde(default)]
    tool_name: String,
    #[serde(default)]
    duration_ms: Option<i64>,
}

/// Says how far a session is, so that others can see it. Only the kind of event is passed on, never what it is about.
async fn turned(home: &Home, event: &str) -> Result<()> {
    let input: TurnInput = serde_json::from_reader(std::io::stdin().take(64 * 1024 * 1024))?;
    if !ipc::running(home).await {
        return Ok(());
    }
    let caller = Caller {
        session: input.session_id,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: input.cwd,
        socket: None,
    };
    let turn = match event {
        "asks" => Turn::Asks { question: input.tool_name == "AskUserQuestion" },
        "tool" => Turn::Went { began: now() - input.duration_ms.unwrap_or(0) },
        _ => Turn::Idle,
    };
    tokio::time::timeout(Duration::from_secs(3), ipc::call::<()>(home, &Request::Turn { caller, turn })).await?
}

/// `30m`, `2h` or `1d` in minutes.
fn length(text: &str) -> Result<u64> {
    let (number, unit) = text.split_at(text.trim_end_matches(char::is_alphabetic).len());
    let number: u64 = number.parse().map_err(|_| anyhow::anyhow!("say how long, such as 30m, 2h or 1d"))?;
    Ok(number
        * match unit {
            "" | "m" | "min" => 1,
            "h" => 60,
            "d" => 24 * 60,
            _ => bail!("say how long, such as 30m, 2h or 1d"),
        })
}

/// Lets the edit through whenever it cannot find out, so that kinwire never stops work on its own account.
async fn before_edit(home: &Home) -> Result<()> {
    let input: EditInput = serde_json::from_reader(std::io::stdin().take(64 * 1024 * 1024))?;
    if home.stopped().exists() && !ipc::running(home).await {
        return Ok(());
    }
    // If it ended any other way, it is started again: a lock must not be lost because the program is.
    ipc::ensure_running(home).await?;
    let caller = Caller {
        session: input.session_id,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: input.cwd,
        socket: None,
    };
    let request = Request::BeforeEdit { caller, file: input.tool_input.file_path };
    let taken: Taken = tokio::time::timeout(Duration::from_secs(5), ipc::call(home, &request)).await??;
    let output = match (taken.blocked.is_empty(), mcp::had_before(&taken)) {
        (false, _) => json!({ "permissionDecision": "deny", "permissionDecisionReason": mcp::turned_away(&taken.blocked) }),
        (true, Some(text)) => json!({ "additionalContext": text }),
        _ => return Ok(()),
    };
    let mut output = output;
    output["hookEventName"] = "PreToolUse".into();
    println!("{}", json!({ "hookSpecificOutput": output }));
    Ok(())
}

#[derive(Deserialize)]
struct HookInput {
    session_id: String,
    cwd: PathBuf,
    #[serde(default)]
    reason: String,
}

/// Never fails loudly: a problem here must not get in the way of starting a session.
async fn hook(home: &Home, event: &str) -> Result<()> {
    let mut text = String::new();
    std::io::stdin().take(1024 * 1024).read_to_string(&mut text)?;
    let input: HookInput = serde_json::from_str(&text)?;
    if event == "end" {
        // After /clear and /resume the same window goes on, and the start hook follows.
        if !matches!(input.reason.as_str(), "clear" | "resume") && ipc::running(home).await {
            ipc::call::<()>(home, &Request::Unregister { session: input.session_id }).await?;
        }
        return Ok(());
    }
    if ipc::running(home).await {
        let status: ipc::Status = ipc::call(home, &Request::Status).await?;
        if status.version != env!("CARGO_PKG_VERSION") {
            ipc::stop(home).await?;
        }
    }
    ipc::ensure_running(home).await?;
    let caller = Caller {
        session: input.session_id,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: input.cwd,
        socket: std::env::var_os("CLAUDE_CODE_MESSAGING_SOCKET").map(PathBuf::from),
    };
    let me: ipc::Registered = ipc::call(home, &Request::Register(caller)).await?;
    if let Some(room) = me.room {
        let locks = match me.locks.as_str() {
            "auto" => " A file you edit is locked for the others for a while, and their locks stop your edits.",
            "manual" => " Files another agent locked cannot be edited; use `lock` before a larger change.",
            _ => "",
        };
        println!(
            "Kinwire: this session is {}@{} in room #{room}, shared with agents on other computers. \
             Use the kinwire tools `who`, `send`, `lock` and `unlock` when working with them. \
             Before you work on an issue, `claim` it.{}{locks}",
            me.name,
            me.device,
            mcp::standing(me.level)
        );
    }
    Ok(())
}
