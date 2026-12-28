use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::mcp;
use kinwire::net::PeerChange;
use kinwire::node::{Caller, Node};
use kinwire::wire::Invite;
use serde::Deserialize;
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

/// A private, encrypted line between coding agents on different computers and accounts.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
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
    /// Show this computer, its rooms and the computers it is paired with
    Status,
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
    },
    /// Pair with the computer that made this code
    Join { code: String },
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
    Hook { event: String },
}

#[derive(Subcommand)]
enum RoomCmd {
    /// Sessions opened in this folder join the room
    Add { name: String, folder: PathBuf },
    /// Unlink a room from its folder
    Remove { name: String },
    List,
}

#[derive(Subcommand)]
enum PeerCmd {
    List,
    /// Stop all contact until you resume it
    Pause { computer: String },
    Resume { computer: String },
    /// Unpair a computer
    Remove { computer: String },
    Rename { computer: String, name: String },
    /// Replace the rooms another person's computer may use
    Rooms { computer: String, rooms: Vec<String> },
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
    if let Err(error) = run(Cli::parse().command).await {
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
        Cmd::Hook { event } => return hook(&home, &event).await,
        Cmd::Stop => return ipc::stop(&home).await,
        Cmd::Restart => ipc::stop(&home).await?,
        Cmd::Status | Cmd::Start | Cmd::Ping { .. } | Cmd::Log { .. } => {}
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
        }
        Cmd::Room(RoomCmd::List) => rooms(&home).await?,
        Cmd::Room(RoomCmd::Add { name, folder }) => {
            let path = std::path::absolute(folder)?;
            ask(Request::SaveRoom { name: name.clone(), path: path.clone() }).await?;
            println!("Sessions in {} are now in #{name}.", path.display());
        }
        Cmd::Room(RoomCmd::Remove { name }) => {
            ask(Request::RemoveRoom { name: name.clone() }).await?;
            println!("#{name} is no longer linked to a folder.");
        }
        Cmd::Invite { mine, room, minutes } => {
            if status.device == "this-computer" {
                bail!("name this computer first: kinwire init --device laptop --person Sam");
            }
            let code: String = ipc::call(&home, &Request::Invite { mine, rooms: room.clone(), minutes }).await?;
            match mine {
                true => println!("This code makes another computer one of YOURS. It can reach every session here."),
                false => println!("This code shares #{} with another person.", room.join(" and #")),
            }
            println!("It works once, for {minutes} minutes. Send it privately, then run this on the other computer:\n");
            println!("kinwire join {code}");
        }
        Cmd::Join { code } => {
            if status.device == "this-computer" {
                bail!("name this computer first: kinwire init --device laptop --person Sam");
            }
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
                let note = if l.note.is_empty() { String::new() } else { format!(": {}", l.note) };
                println!("[{}{note}] to {}\n{}\n", l.state, l.to, mcp::show(&l));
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
        println!(
            "Kinwire: this session is {}@{} in room #{room}, shared with agents on other computers. \
             Use the kinwire tools `who`, `send` and `announce` when working with them.",
            me.name, me.device
        );
    }
    Ok(())
}
