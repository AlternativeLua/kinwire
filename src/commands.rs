use super::{ClusterCmd, CoauthorCmd, IssuesCmd, PeerCmd, RoomCmd, TestsCmd, confirm};
use anyhow::{Context, Result, bail, ensure};
use kinwire::claude;
use kinwire::connect;
use kinwire::credit::{self, CreditView};
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::issues;
use kinwire::launch;
use kinwire::locks::{LockView, issue_key, issue_name};
use kinwire::mcp;
use kinwire::net::PeerChange;
use kinwire::node::{Opening, Overview, Settings, more_say};
use kinwire::providers::{self, Kind, Login};
use kinwire::runs::{self, Plan, Planned, Report, RunView};
use kinwire::setup;
use kinwire::short;
use kinwire::store::Forget;
use kinwire::wire::{Credit, Invite, Level, now};
use std::ffi::OsString;
use std::path::PathBuf;

async fn tell(home: &Home, request: Request) -> Result<()> {
    ipc::call(home, &request).await
}

/// Others see this computer by its name, so it needs one before it is paired.
async fn named(home: &Home) -> Result<()> {
    let status: ipc::Status = ipc::call(home, &Request::Status).await?;
    if status.device == "this-computer" {
        bail!("name this computer first: kinwire init --device laptop --person Sam");
    }
    Ok(())
}

pub async fn status(home: &Home, status: &ipc::Status) -> Result<()> {
    println!("{} ({}), key {}, version {}", status.device, status.person, status.fingerprint, status.version);
    println!("\nRooms:");
    rooms(home).await?;
    println!("\nPaired computers:");
    peers(home).await?;
    println!("\nAgents:");
    let all: Overview = ipc::call(home, &Request::Overview).await?;
    if all.agents.is_empty() {
        println!("  none are open");
    }
    for a in &all.agents {
        let icon = Some(providers::icon(&a.agent.program)).filter(|i| !i.is_empty()).unwrap_or(" ");
        println!("{icon} {}{}", a.address, mcp::standing_now(&a.agent));
    }
    println!("\nLocked files:");
    locks(home).await?;

    Ok(())
}

pub async fn unlock(home: &Home, file: String) -> Result<()> {
    let all: Vec<LockView> = ipc::call(home, &Request::Locks).await?;
    let hits: Vec<_> = all.into_iter().filter(|l| l.path == file).collect();
    if hits.is_empty() {
        bail!("{file} is not locked; see: kinwire locks");
    }
    for l in hits {
        tell(home, Request::BreakLock { id: l.id }).await?;
        match l.here {
            true => println!("Released {file}, which {} had.", l.holder),
            false => {
                println!("Agents here may now edit {file}. {} still has it locked there, so agree with them.", l.holder)
            }
        }
    }

    Ok(())
}

pub async fn set_level(home: &Home, who: String, level: String) -> Result<()> {
    let level = if level == "default" { None } else { Some(Level::parse(&level)?) };
    let all: Overview = ipc::call(home, &Request::Overview).await?;
    let own = format!("@{}", all.device);
    let session = who.strip_suffix(&own).unwrap_or(&who);
    let is_session = !who.starts_with('@') && all.agents.iter().any(|a| a.address == format!("{session}{own}"));
    let peer = all.peers.iter().find(|p| p.name == who.strip_prefix('@').unwrap_or(&who));
    let done: String = match (is_session, peer) {
        (true, Some(_)) if session == who => {
            bail!("{who} is a session here and also a computer; write {who}{own} for the session, or @{who} for the computer")
        }
        (true, _) => {
            let Some(level) = level else { bail!("a session is a lead, member or helper") };
            ipc::call(home, &Request::SetLevel { session: session.into(), level }).await?
        }
        (false, Some(p)) => {
            if let Some(level) = level.filter(|l| !p.mine && *l != Level::Helper) {
                println!("{}", more_say(&p.person, level));
                if !confirm("Allow it?")? {
                    println!("Nothing was changed.");
                    return Ok(());
                }
            }
            ipc::call(home, &Request::SetTrust { computer: p.name.clone(), level }).await?
        }
        _ => bail!(
            "there is no open session or paired computer called {who}. The level of another computer's agent is set over there"
        ),
    };
    println!("Done: {done}.");

    Ok(())
}

pub async fn levels(home: &Home, who: Option<String>) -> Result<()> {
    let all: Overview = ipc::call(home, &Request::Overview).await?;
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

    Ok(())
}

pub async fn quiet(home: &Home, time: Option<String>, agent: Option<String>) -> Result<()> {
    let Some(time) = time else {
        let s: Settings = ipc::call(home, &Request::Settings).await?;
        match s.quiet_until > now() {
            true => println!("Quiet mode is on for {} more min.", ((s.quiet_until - now()) as u64).div_ceil(60_000)),
            false => println!("Quiet mode is off. Turn it on with: kinwire quiet 2h"),
        }
        return Ok(());
    };
    let minutes = if time == "off" { None } else { Some(length(&time)?) };
    let done: String = ipc::call(home, &Request::Quiet { session: agent, minutes }).await?;
    println!("Done: {done}. Messages marked urgent by people and leads still get through.");

    Ok(())
}

pub async fn forget(home: &Home, what: Forget, words: String) -> Result<()> {
    println!("This deletes {words} from this computer. The other side keeps its own copy, and messages on their way stay.");
    if !confirm("It cannot be undone. Delete them?")? {
        println!("Nothing was deleted.");
        return Ok(());
    }
    let (count, wiped): (usize, bool) = ipc::call(home, &Request::Forget { what }).await?;
    println!("Deleted {count}.");
    if !wiped {
        println!("Another program has the database open. The text is wiped from the files once that program closes it.");
    }

    Ok(())
}

pub async fn set_in_room(home: &Home, room: String, name: String, value: String) -> Result<()> {
    let value = Some(value).filter(|v| v != "default");
    let words = value.clone().unwrap_or_else(|| "as everywhere else".into());
    tell(home, Request::ConfigureRoom { room: room.clone(), key: name.clone(), value }).await?;
    println!("{name} in #{room} is now {words}.");

    Ok(())
}

pub async fn set(home: &Home, name: String, value: String) -> Result<()> {
    if name == "network" {
        bail!("use: kinwire network {value}");
    }
    if name == "remote-control" {
        return remote_control(&value);
    }
    if name == "plan-limits" {
        return plan_limits(home, &value);
    }
    if !matches!(
        name.as_str(),
        "locks"
            | "lock-minutes"
            | "lock-scope"
            | "level"
            | "coauthor"
            | "coauthor-hours"
            | "receipts"
            | "help"
            | "help-after"
            | "contact"
            | "keep-days"
            | "account-switch"
            | "account-spares"
            | "account-models"
    ) {
        bail!("there is no setting called {name}; see: kinwire set");
    }
    tell(home, Request::Configure { key: name.clone(), value: value.clone() }).await?;
    println!("{name} is now {value}.");
    if name == "coauthor" {
        hooks(home, value != "off").await?;
    }

    Ok(())
}

fn remote_control(value: &str) -> Result<()> {
    let on = match value {
        "on" => true,
        "off" => false,
        _ => bail!("remote-control can be on or off"),
    };
    let file = claude::settings_file()?;
    if on && claude::remote(&file)? != Some(true) {
        println!("{}", claude::REMOTE_MEANS);
        if !confirm("Turn it on?")? {
            println!("Nothing was changed.");
            return Ok(());
        }
    }
    claude::set_remote(&file, on)?;
    println!("remote-control is now {value}. It counts for new sessions; the setting is in {}.", file.display());
    Ok(())
}

/// The model named on the command line, if any.
fn named_model(args: &[OsString]) -> String {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else { continue };
        if text == "--model" {
            return args.next().and_then(|m| m.to_str()).unwrap_or_default().into();
        }
        if let Some(model) = text.strip_prefix("--model=") {
            return model.into();
        }
    }
    String::new()
}

/// The agent and account of this project. Switching happens only when the person turned it on.
async fn chosen(home: &Home, model: &str) -> Result<Opening> {
    ensure!(
        ipc::running(home).await || !home.stopped().exists(),
        "kinwire is stopped, so it cannot tell which account this project uses. Start it with: kinwire start"
    );
    ipc::ensure_running(home).await?;
    let folder = std::env::current_dir()?;
    let open: Opening = ipc::call(home, &Request::AccountFor { folder, model: model.into() }).await?;
    if open.named
        && let Some(room) = &open.room
    {
        println!("#{room} uses {}.", providers::said(&open.preferred));
    }
    if let Some(why) = &open.why {
        if open.login != open.preferred {
            println!("{}", launch::switched(&open, why));
        } else if !open.model.is_empty() {
            println!("{}", launch::switched_model(model, &open.model));
        }
    } else if open.blocked {
        println!("{}", launch::stuck(&open));
    }
    Ok(open)
}

pub async fn open(home: &Home, with: Option<String>, args: Vec<OsString>) -> Result<()> {
    let (login, model) = match with {
        Some(with) => (providers::parse(&with)?, String::new()),
        None => {
            let open = chosen(home, &named_model(&args)).await?;
            let args = if open.clear_model { without_model(args) } else { args };
            return start(home, &providers::parse(&open.login)?, with_model(args, &open.model));
        }
    };
    start(home, &login, with_model(args, &model))
}

pub async fn open_claude(home: &Home, args: Vec<OsString>) -> Result<()> {
    let open = chosen(home, &named_model(&args)).await?;
    let login = providers::parse(&open.login)?;
    ensure!(!login.provider.hooked(), "this project does not use Claude Code. Open it with: kinwire open");
    let args = if open.clear_model { without_model(args) } else { args };
    start(home, &login, with_model(args, &open.model))
}

/// Drops a Claude model when the session moves to another agent.
fn without_model(args: Vec<OsString>) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if arg == "--model" {
            skip = true;
            continue;
        }
        if arg.to_str().is_some_and(|a| a.starts_with("--model=")) {
            continue;
        }
        out.push(arg);
    }
    out
}

/// Puts the switched model in place of the one that was named, or in front when none was.
fn with_model(mut args: Vec<OsString>, model: &str) -> Vec<OsString> {
    if model.is_empty() {
        return args;
    }
    if let Some(at) = args.iter().position(|a| a == "--model")
        && let Some(named) = args.get_mut(at + 1)
    {
        *named = model.into();
        return args;
    }
    if let Some(at) = args.iter().position(|a| a.to_str().is_some_and(|a| a.starts_with("--model="))) {
        args[at] = format!("--model={model}").into();
        return args;
    }
    let mut out = vec!["--model".into(), model.into()];
    out.extend(args);
    out
}

/// Becomes the agent, so that the terminal is all its own.
fn start(home: &Home, login: &Login, args: Vec<OsString>) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let provider = login.provider;
    if provider.path().is_none() && setup::installer(provider).is_some() {
        super::person_only()?;
        connect(&login.key(), false, false)?;
    }
    let path = provider.path().with_context(|| match provider.is_local() {
        true => format!("{} needs Claude Code as well. Get it at {}", provider.name, providers::ALL[0].site),
        false => provider.missing(),
    })?;
    let mut agent = std::process::Command::new(path);
    match provider.kind {
        Kind::Claude if login.account.is_empty() => {}
        Kind::Claude => claude_account(home, login, &mut agent)?,
        Kind::Local { start, .. } => local_model(login, start, &mut agent)?,
        Kind::Folder { var, .. } => {
            take_part(login)?;
            if !login.account.is_empty() {
                agent.env(var, login.folder()?);
            }
        }
        Kind::Single => take_part(login)?,
    }
    kinwire::keys::hand_over(login, &mut agent)?;
    Err(agent.args(args).exec()).with_context(|| format!("cannot start {}", provider.program))
}

/// Asks before anything of the agent's own settings is changed. It can be opened without Kinwire as well.
fn take_part(login: &Login) -> Result<()> {
    if connect::connected(login) {
        return Ok(());
    }
    println!("{}", connect::means(login.provider));
    if confirm("Add them?")? {
        connect::connect(login)?;
    }
    Ok(())
}

fn claude_account(home: &Home, login: &Login, claude: &mut std::process::Command) -> Result<()> {
    let folder = login.folder()?;
    for key in ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
        if std::env::var_os(key).is_some_and(|v| !v.is_empty()) {
            println!("Note: {key} is set here, and Claude Code prefers it to the account.");
        }
    }
    if !claude::has_plugin(&folder)
        && confirm("Each account has settings and plugins of its own, and this one does not have Kinwire yet. Install it there?")?
    {
        setup::plugin(login)?;
    }
    // Whoever shows the limits of the plan does so for every account.
    if claude::limits(&claude::settings_file()?).unwrap_or(false) {
        claude::set_limits(&folder.join("settings.json"), &home.status_line(&login.account), true)?;
    }
    claude.env("CLAUDE_CONFIG_DIR", folder);
    Ok(())
}

/// Claude Code with a model on this computer. It has the usual settings and plugins, and none of the login.
fn local_model(login: &Login, start: &str, claude: &mut std::process::Command) -> Result<()> {
    const ENOUGH: u64 = launch::ENOUGH;
    let model = launch::model_of(login, start)?;
    println!("Claude Code uses {model} on {}, and not your Claude account. Loading it…", login.provider.name);
    let size = login.provider.context(&model);
    if let Some(size) = size.filter(|size| *size < ENOUGH) {
        println!("Note: {}", launch::too_small(size));
        ensure!(size >= ENOUGH / 2 || confirm("Open it anyway?")?, "it was not opened");
    }
    launch::use_local(login.provider, &model, size, claude)?;
    claude.args(["--model", &model]);
    Ok(())
}

pub fn agents() -> Result<()> {
    for provider in &providers::ALL {
        let state = match &provider.kind {
            Kind::Local { start, .. } => match provider.models() {
                Ok(models) if models.len() == 1 => "1 model".into(),
                Ok(models) => format!("{} models", models.len()),
                Err(_) => format!("not running; start it with: {start}"),
            },
            _ if provider.only_app() => {
                format!("only its app is here; set it up with: kinwire connect {}", provider.id)
            }
            _ if provider.path().is_none() => format!("not installed; set it up with: kinwire connect {}", provider.id),
            _ => "installed".into(),
        };
        println!("{} {:12} {state}", provider.icon, provider.name);
        for login in provider.logins() {
            let how = match provider.kind {
                Kind::Claude if !login.folder().is_ok_and(|f| claude::has_plugin(&f)) => "without the plugin of Kinwire",
                Kind::Folder { .. } | Kind::Single if !connect::connected(&login) => "without Kinwire",
                Kind::Local { .. } => "",
                _ => "with Kinwire",
            };
            let key = if login.key().is_empty() { "claude".into() } else { login.key() };
            println!("{}", format!("    {key:32} {how}").trim_end());
        }
    }
    println!("\nChoose one for a project: kinwire set account codex --room <room>. Then open it with: kinwire open");
    Ok(())
}

/// Gets an agent ready, or takes Kinwire out of it.
pub fn connect(agent: &str, remove: bool, yes: bool) -> Result<()> {
    let login = providers::parse(agent)?;
    ensure!(!login.provider.is_local(), "Claude Code works with the models on this computer: kinwire connect claude");
    if remove {
        connect::disconnect(&login)?;
        println!("Kinwire is no longer part of {}.", login.said());
        return Ok(());
    }
    let steps = setup::steps(&login);
    println!("To set up {}, Kinwire will:", login.said());
    steps.iter().enumerate().for_each(|(n, step)| println!("  {}. {step}", n + 1));
    if !yes && !confirm("Go on?")? {
        println!("Nothing was changed.");
        return Ok(());
    }
    setup::run(&login)
}

fn plan_limits(home: &Home, value: &str) -> Result<()> {
    let on = match value {
        "on" => true,
        "off" => false,
        _ => bail!("plan-limits can be on or off"),
    };
    let file = claude::settings_file()?;
    if on && !claude::limits(&file)? {
        println!("{}", claude::LIMITS_MEAN);
        if !confirm("Turn it on?")? {
            println!("Nothing was changed.");
            return Ok(());
        }
    }
    claude::set_limits_everywhere(home, on)?;
    println!("plan-limits is now {value}. The setting is in {}.", file.display());
    Ok(())
}

pub async fn settings(home: &Home) -> Result<()> {
    let s: Settings = ipc::call(home, &Request::Settings).await?;
    println!("locks           {:10} auto (editing locks a file), manual (only what agents lock by name) or off", s.locks);
    println!("lock-minutes    {:<10} how long a file stays locked after an edit", s.lock_minutes);
    println!("lock-scope      {:10} project (locks count everywhere) or branch (only on the same git branch)", s.lock_scope);
    println!("help            {:10} off, asked or idle: your other computers can begin sessions here", s.help);
    println!("help-after      {:10} minutes without work until this computer is idle", s.help_after);
    let contact = if s.contact.is_empty() { "off" } else { &s.contact };
    println!("contact         {contact:10} off, or the agent that answers what your computers write to this one, such as codex");
    println!("receipts        {:10} on or off: tell senders when their message was read", if s.receipts { "on" } else { "off" });
    println!("keep-days       {:<10} how long messages are kept here", s.keep_days);
    println!("level           {:10} lead, member or helper: what new sessions here start as", s.level.name());
    println!("coauthor        {:10} off, helped or everyone; see: kinwire coauthor list", s.coauthor);
    println!("coauthor-hours  {:<10} how far back help counts", s.coauthor_hours);
    println!("network         {:10} change with: kinwire network <mode>", s.network);
    let remote = match claude::settings_file().and_then(|file| claude::remote(&file)) {
        Ok(Some(on)) => if on { "on" } else { "off" }.to_string(),
        Ok(None) => "not set".into(),
        Err(_) => "unknown".into(),
    };
    println!("remote-control  {remote:10} on or off: whether new Claude Code sessions here connect to Remote Control");
    let limits = match claude::settings_file().and_then(|file| claude::limits(&file)) {
        Ok(on) => if on { "on" } else { "off" }.to_string(),
        Err(_) => "unknown".into(),
    };
    println!("plan-limits     {limits:10} on or off: show on the Usage page how much of your plan is used");
    let switch = if s.account_switch.is_empty() { "off" } else { &s.account_switch };
    println!("account-switch  {switch:10} off, hit, near, or 1 to 100: open another account when a limit is reached");
    let spares = match s.account_spares.as_str() {
        "" => "every other",
        "none" => "none",
        names => names,
    };
    println!(
        "account-spares  {spares:10} accounts that may be used instead, such as usual work codex. Empty means every other login here. none means no spare"
    );
    let models = if s.account_models.is_empty() { kinwire::switch::MODELS } else { &s.account_models };
    println!("account-models  {models:10} models to try, in order, when the current one has reached its own limit");
    let all: Overview = ipc::call(home, &Request::Overview).await?;
    for (room, key, value) in all.room_settings {
        println!("in #{room}: {key} {value}");
    }

    Ok(())
}

pub async fn room(home: &Home, command: RoomCmd) -> Result<()> {
    match command {
        RoomCmd::List => rooms(home).await?,
        RoomCmd::Add { name, folder } => {
            let path = std::path::absolute(folder)?;
            tell(home, Request::SaveRoom { name: name.clone(), path: path.clone() }).await?;
            println!("Sessions in {} are now in #{name}.", path.display());
            let settings: Settings = ipc::call(home, &Request::Settings).await?;
            if settings.coauthor != "off" {
                hooks(home, true).await?;
            }
        }
        RoomCmd::Remove { name } => {
            let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
            tell(home, Request::RemoveRoom { name: name.clone() }).await?;
            // Another room may use the same repository, whose hook then comes back.
            let (gone, kept): (Vec<_>, Vec<_>) = rooms.into_iter().partition(|(n, _)| *n == name);
            let settings: Settings = ipc::call(home, &Request::Settings).await?;
            credit::sync_hooks(&gone, false);
            if settings.coauthor != "off" {
                credit::sync_hooks(&kept, true);
            }
            println!("#{name} is no longer linked to a folder.");
        }
    }
    Ok(())
}

pub async fn invite(home: &Home, mine: bool, room: Vec<String>, minutes: i64, long: bool) -> Result<()> {
    named(home).await?;
    let code: ipc::Code = ipc::call(home, &Request::Invite { mine, rooms: room.clone(), minutes }).await?;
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

    Ok(())
}

pub async fn cluster(home: &Home, command: ClusterCmd) -> Result<()> {
    match command {
        ClusterCmd::Set { name, computers } => {
            tell(home, Request::SaveCluster { name: name.clone(), computers: computers.clone() }).await?;
            let all = if computers.is_empty() { "no computers yet".into() } else { computers.join(", ") };
            println!("The cluster {name} has {all}.");
        }
        ClusterCmd::Remove { name } => {
            tell(home, Request::RemoveCluster { name: name.clone() }).await?;
            println!("The cluster {name} is gone. Its computers stay paired.");
        }
        ClusterCmd::Invite { name, count, minutes } => {
            named(home).await?;
            let code: ipc::Code = ipc::call(home, &Request::InviteToCluster { name: name.clone(), count, minutes }).await?;
            println!("This code makes up to {count} computers YOURS. Each can reach every session here.");
            println!("Run this on each of them:\n");
            println!("kinwire join {} --take-work\n", code.short.unwrap_or(code.long));
            println!("It works {count} times, for {minutes} minutes. Pass it on to nobody else.");
        }
        ClusterCmd::List => {
            let data: kinwire::node::Overview = ipc::call(home, &Request::Overview).await?;
            if data.clusters.is_empty() {
                println!("There is no cluster. Make one with: kinwire cluster set <name> <computers>");
            }
            for c in data.clusters {
                let all = if c.computers.is_empty() { "no computers yet".into() } else { c.computers.join(", ") };
                println!("{}: {all}", c.name);
            }
        }
    }
    Ok(())
}

pub async fn join(home: &Home, code: String, take_work: bool) -> Result<()> {
    named(home).await?;
    let code = match short::parse(&code) {
        Some(short) => {
            println!("Looking for the other computer...");
            ipc::call(home, &Request::OpenCode { code: short }).await?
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
    let paired: ipc::Joined = ipc::call(home, &Request::Join { code }).await?;
    println!("Paired with {} ({}).", paired.name, paired.person);
    if take_work && invite.mine {
        tell(home, Request::Configure { key: "help".into(), value: "idle".into() }).await?;
        println!(
            "This computer now takes work from your others while it is idle, as long as the window of Kinwire is open on it."
        );
    }
    for room in paired.unlinked_rooms {
        println!("Link a folder to #{room}: kinwire room add {room} <folder>");
    }

    Ok(())
}

pub async fn peer(home: &Home, command: PeerCmd) -> Result<()> {
    let (name, change, done) = match command {
        PeerCmd::Pause { computer } => (computer, PeerChange::Pause, "is paused"),
        PeerCmd::Resume { computer } => (computer, PeerChange::Resume, "is resumed"),
        PeerCmd::Remove { computer } => (computer, PeerChange::Remove, "is no longer paired"),
        PeerCmd::Rename { computer, name } => (computer, PeerChange::Rename(name), "is renamed"),
        PeerCmd::Rooms { computer, rooms } => (computer, PeerChange::Rooms(rooms), "has a new list of rooms"),
        PeerCmd::List => return peers(home).await,
    };
    tell(home, Request::ChangePeer { name: name.clone(), change }).await?;
    println!("{name} {done}.");

    Ok(())
}

pub async fn ping(home: &Home, computer: String, count: usize) -> Result<()> {
    let (path, mut times): ipc::Pings = ipc::call(home, &Request::Ping { name: computer, count }).await?;
    times.sort();
    let ms = |t: u64| t as f64 / 1000.0;
    println!(
        "{path}: fastest {:.2} ms, median {:.2} ms, slowest {:.2} ms over {} round trips",
        ms(times[0]),
        ms(times[times.len() / 2]),
        ms(times[times.len() - 1]),
        times.len()
    );

    Ok(())
}

pub async fn rooms(home: &Home) -> Result<()> {
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    if rooms.is_empty() {
        println!("  none yet; add one with: kinwire room add <name> <folder>");
    }
    for (name, path) in rooms {
        println!("  #{name}  {}", path.display());
    }
    Ok(())
}

pub async fn peers(home: &Home) -> Result<()> {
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

pub async fn locks(home: &Home) -> Result<()> {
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
pub async fn room_of(home: &Home, path: &std::path::Path) -> Result<Option<(String, PathBuf)>> {
    let path = std::path::absolute(path)?;
    let path = path.canonicalize().unwrap_or(path);
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    Ok(rooms.into_iter().filter(|(_, folder)| path.starts_with(folder)).max_by_key(|(_, folder)| folder.components().count()))
}

pub async fn issue_command(home: &Home, command: Option<IssuesCmd>) -> Result<()> {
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

pub async fn test_command(home: &Home, command: Option<TestsCmd>) -> Result<()> {
    let (_, all): (String, Vec<RunView>) = ipc::call(home, &Request::Runs { caller: None }).await?;
    let folder_of = async |id: Option<&String>| -> Result<Option<PathBuf>> {
        let room = all.iter().find(|v| id.is_none_or(|id| v.name == *id)).map(|v| v.run.room.clone());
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
            let room = match all.iter().find(|v| v.name == run) {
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
        Some(TestsCmd::Free { check, run }) => say("free", check, Vec::new(), run).await?,
        Some(TestsCmd::Remove { run }) => {
            ipc::call::<()>(home, &Request::RemoveRun { run: run.clone() }).await?;
            println!("{run} is removed.");
        }
    }
    Ok(())
}

pub async fn hooks(home: &Home, on: bool) -> Result<()> {
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    for line in credit::sync_hooks(&rooms, on) {
        println!("  {line}");
    }
    Ok(())
}

pub async fn coauthor(home: &Home, command: CoauthorCmd, status: &ipc::Status) -> Result<()> {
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

pub async fn shown(home: &Home, computer: &str) -> Result<Credit> {
    let credits: Vec<CreditView> = ipc::call(home, &Request::Credits).await?;
    match credits.into_iter().find(|c| c.computer == computer) {
        Some(c) => Ok(c.credit),
        None => bail!("{computer} has not said how to be named in commits; they run: kinwire coauthor me <GitHub username>"),
    }
}

/// `30m`, `2h` or `1d` in minutes.
pub fn length(text: &str) -> Result<u64> {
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

pub async fn init(home: &Home, device: String, person: String) -> Result<()> {
    tell(home, Request::Configure { key: "device".into(), value: device.clone() }).await?;
    tell(home, Request::Configure { key: "person".into(), value: person }).await?;
    println!("This computer is now called {device}. Next: kinwire room add <name> <folder>");

    Ok(())
}

pub async fn say(home: &Home, to: String, text: String, urgent: bool) -> Result<()> {
    let request = Request::Say { to: Some(to), text, reply_to: None, urgent };
    for r in ipc::call::<ipc::Receipts>(home, &request).await? {
        println!("{}: {}", r.to, r.result);
    }

    Ok(())
}

pub async fn log(home: &Home, limit: u32) -> Result<()> {
    let letters: ipc::Letters = ipc::call(home, &Request::Log { limit }).await?;
    for l in letters {
        println!("[{}] to {}\n{}\n", mcp::fate(&l), l.to, mcp::show(&l));
    }

    Ok(())
}

pub async fn network(home: &Home, mode: String) -> Result<()> {
    tell(home, Request::Configure { key: "network".into(), value: mode.clone() }).await?;
    ipc::stop(home).await?;
    ipc::ensure_running(home).await?;
    println!("Network is now {mode}.");

    Ok(())
}

pub async fn hand_out(home: &Home, to: String, with: Option<String>, text: String) -> Result<()> {
    let folder = std::env::current_dir()?;
    let rooms: ipc::Rooms = ipc::call(home, &Request::Rooms).await?;
    let here = rooms.into_iter().filter(|(_, path)| folder.starts_with(path)).max_by_key(|(_, path)| path.components().count());
    let room = here.map(|(name, _)| name);
    let job: kinwire::jobs::JobView =
        ipc::call(home, &Request::HandWork { caller: None, to, with: with.unwrap_or_default(), text, room }).await?;
    match job.to.is_empty() {
        true => println!("No computer is idle right now. The first one that is gets the task."),
        false if job.stays() => println!("{} gets the task. Its session begins in the Kinwire window here.", job.with),
        false => println!("{} gets the task.", job.to),
    }
    Ok(())
}

pub async fn jobs(home: &Home) -> Result<()> {
    let d: kinwire::node::Overview = ipc::call(home, &Request::Overview).await?;
    if d.jobs.is_empty() {
        println!("No tasks are handed out. Begin one with: kinwire hand-out <computer> <task>");
    }
    for j in &d.jobs {
        let to = if j.to.is_empty() { "any computer" } else { &j.to };
        let what: String = j.text.lines().next().unwrap_or_default().chars().take(70).collect();
        println!("{} from {} to {to}, {}: {what}", j.id, j.by, j.state);
        if !j.note.is_empty() {
            println!("    {}", j.note);
        }
    }
    Ok(())
}
