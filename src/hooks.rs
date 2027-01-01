//! What Claude Code's hooks call. None of it may get in the way of a session.

use anyhow::Result;
use kinwire::claude;
use kinwire::credit;
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::locks::Taken;
use kinwire::mcp;
use kinwire::node::{Caller, Opening};
use kinwire::providers;
use kinwire::usage::Line;
use kinwire::wire::{Credit, Turn, now};
use serde::Deserialize;
use serde_json::json;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

/// A newer plugin may know hooks that this program does not, so an unknown one is no error.
pub async fn run(home: &Home, event: &str, file: Option<PathBuf>) -> Result<()> {
    // Some agents also run the plugins of Claude Code. Where Kinwire is a part of them itself, each event would count twice, and
    // the session would be taken for one of Claude Code.
    if event != "commit"
        && let Some((provider, _)) = providers::started_by().filter(|(p, _)| p.hooked())
    {
        let here = providers::parse(&providers::login_here(provider)).ok();
        let own = here.into_iter().chain(providers::parse(provider.id)).any(|l| kinwire::connect::is_there(&l));
        return if own { Ok(()) } else { crate::others::run(home, event, provider.id).await };
    }
    match (event, file) {
        ("commit", Some(file)) => {
            // A commit must never fail because of kinwire.
            if let Err(error) = name_coauthors(home, &file).await {
                eprintln!("kinwire: no co-authors were added: {error:#}");
            }
            Ok(())
        }
        ("edit", _) => before_edit(home).await,
        ("prompt" | "turn", _) => seen(home).await,
        ("asks" | "tool" | "idle", _) => turned(home, event).await,
        ("start" | "end", _) => hook(home, event).await,
        _ => Ok(()),
    }
}

/// The session a command was started from, if there is one.
fn from_session() -> Option<Caller> {
    if let Some((_, pid)) = providers::started_by().filter(|(p, _)| p.hooked()) {
        return Some(Caller { session: format!("pid-{pid}"), pid: Some(pid), ..Caller::default() });
    }
    Some(Caller {
        session: std::env::var("CLAUDE_CODE_SESSION_ID").ok()?,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        ..Caller::default()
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
        ..Caller::default()
    };
    if ipc::running(home).await {
        let turn = if input.prompt.is_some() { Turn::Works } else { Turn::Idle };
        ipc::call::<()>(home, &Request::Turn { caller: caller.clone(), turn }).await?;
        if let Some(path) = input.transcript_path.clone() {
            // Only so that the person can read it in the overview.
            let _ = ipc::call::<()>(home, &Request::WrittenIn { caller: caller.clone(), path }).await;
        }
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
        ..Caller::default()
    };
    let turn = match event {
        "asks" => Turn::Asks { question: input.tool_name == "AskUserQuestion" },
        "tool" => Turn::Went { began: now() - input.duration_ms.unwrap_or(0) },
        _ => Turn::Idle,
    };
    tokio::time::timeout(Duration::from_secs(3), ipc::call::<()>(home, &Request::Turn { caller, turn })).await?
}

/// Stands in for the status line of Claude Code, which is the only thing that is told how much of the plan is used.
pub async fn status_line(home: &Home) -> Result<()> {
    let mut text = Vec::new();
    std::io::stdin().take(1024 * 1024).read_to_end(&mut text)?;
    let line: Line = serde_json::from_slice(&text).unwrap_or_default();
    let shown = async {
        let Some(command) = claude::line_before(&home.status_line(&claude::account_here())) else {
            println!("{}", line.text());
            return anyhow::Ok(());
        };
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", &command])
            .stdin(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        if let Some(mut input) = child.stdin.take() {
            // It may not read all of it.
            let _ = tokio::io::AsyncWriteExt::write_all(&mut input, &text).await;
        }
        child.wait().await?;
        Ok(())
    };
    let told = async {
        if !line.session_id.is_empty() && ipc::running(home).await {
            let caller = Caller { session: line.session_id.clone(), ..Caller::default() };
            let login = claude::account_here();
            let request = Request::StatusLine { caller, login, line: Box::new(line.clone()) };
            let _ = tokio::time::timeout(Duration::from_secs(1), ipc::call::<()>(home, &request)).await;
        }
    };
    tokio::join!(shown, told).0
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
        ..Caller::default()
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
    #[serde(default)]
    source: String,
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
    if home.stopped().exists() && !ipc::running(home).await {
        println!("Kinwire: your user has stopped it, so its tools do not work in this session until they run `kinwire start`.");
        return Ok(());
    }
    up_to_date(home).await?;
    let here = providers::login_here(&providers::ALL[0]);
    let caller = Caller {
        session: input.session_id,
        pid: std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok()),
        cwd: input.cwd,
        socket: std::env::var_os("CLAUDE_CODE_MESSAGING_SOCKET").map(PathBuf::from),
        program: providers::program_of(&here),
    };
    let folder = caller.cwd.clone();
    let me: ipc::Registered = ipc::call(home, &Request::Register(caller)).await?;
    let open: Opening = ipc::call(home, &Request::AccountFor { folder, model: String::new() }).await.unwrap_or_default();
    let new = !matches!(input.source.as_str(), "clear" | "compact");
    let warning = new.then(|| account_warning(&open, &here)).flatten();
    let text = welcome(&me);
    match warning {
        // Only the person sees the warning.
        Some(warning) => println!(
            "{}",
            json!({ "systemMessage": warning, "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": text } })
        ),
        None if !text.is_empty() => println!("{text}"),
        None => {}
    }
    Ok(())
}

/// Whether the first version comes after the other one. One that cannot be read counts as old.
fn is_newer(version: &str, than: &str) -> bool {
    let parts =
        |v: &str| v.split(['-', '+']).next().unwrap_or_default().split('.').map(str::parse).collect::<Result<Vec<u32>, _>>();
    match (parts(version), parts(than)) {
        (Ok(a), Ok(b)) => a > b,
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

/// Starts the background program, or puts this version in the place of an older one. Several can be installed, such as the one
/// in the window and the one that a plugin uses, and they must not take turns.
pub async fn up_to_date(home: &Home) -> Result<()> {
    if ipc::running(home).await {
        let status: ipc::Status = ipc::call(home, &Request::Status).await?;
        if is_newer(env!("CARGO_PKG_VERSION"), &status.version) {
            ipc::stop(home).await?;
        }
    }
    ipc::ensure_running(home).await
}

/// What a session is told about itself when it starts. Nothing where it is in no room.
pub fn welcome(me: &ipc::Registered) -> String {
    let Some(room) = &me.room else { return String::new() };
    let locks = match me.locks.as_str() {
        "auto" => " A file you edit is locked for the others for a while, and their locks stop your edits.",
        "manual" => " Files another agent locked cannot be edited; use `lock` before a larger change.",
        _ => "",
    };
    format!(
        "Kinwire: this session is {}@{} in room #{room}, shared with agents on other computers. \
         Use the kinwire tools `who`, `send`, `lock` and `unlock` when working with them. \
         Before you work on an issue, `claim` it.{}{locks}",
        me.name,
        me.device,
        mcp::standing(me.level)
    )
}

/// Only the person sees this. A session already on the account `kinwire open` would open now is left alone.
pub fn account_warning(open: &Opening, here: &str) -> Option<String> {
    if here == open.login {
        return None;
    }
    let place = open.room.as_deref().map(|room| format!("#{room}: ")).unwrap_or_default();
    if open.over && here == open.preferred {
        let account = providers::said(&open.preferred);
        return Some(format!(
            "{place}{account} is at its limit, and this session still uses it. To change that, close it and run: kinwire open"
        ));
    }
    if open.named && here != open.preferred {
        let room = open.room.as_deref()?;
        let account = providers::said(&open.preferred);
        return Some(format!(
            "#{room} is set to use {account}, but this session uses {}. To change that, close it and run: kinwire open",
            providers::said(here)
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn only_an_older_program_is_replaced() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.10.0") && is_newer("0.10.1", "0.10.0"));
        assert!(!is_newer("0.10.0", "0.10.0") && !is_newer("0.9.0", "0.10.0") && !is_newer("x", "0.1.0"));
        assert!(is_newer("0.10.0", "what"));
    }
}
