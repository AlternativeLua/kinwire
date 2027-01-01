//! What the hooks of agents other than Claude Code call. They say nearly the same things in slightly different words, and hear
//! about messages only here: nothing can wake them, so what waits is handed over when a turn begins or ends.

use crate::hooks::{account_warning, up_to_date, welcome};
use anyhow::{Context, Result};
use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::locks::Taken;
use kinwire::mcp;
use kinwire::node::{Caller, Opening};
use kinwire::providers::{self, Provider};
use kinwire::wire::{Turn, now};
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

/// An event, whatever the agent calls its parts.
#[derive(Debug, Default, PartialEq)]
struct Said {
    session: String,
    cwd: PathBuf,
    /// It comes from a helper that the session started.
    helper: bool,
    source: String,
    tool: String,
    input: Value,
    took: i64,
    /// The turn ended because the agent was done, not because something stopped it.
    done: bool,
}

fn heard(d: &Value) -> Said {
    let find = |keys: &[&str]| keys.iter().find_map(|k| d.pointer(k)).cloned().unwrap_or_default();
    let text = |keys: &[&str]| find(keys).as_str().unwrap_or_default().to_string();
    let (root, own) = (text(&["/rootConversationId"]), text(&["/conversationId"]));
    let ended = text(&["/terminationReason", "/reason"]);
    Said {
        helper: !text(&["/agent_id", "/subagentType"]).is_empty() || (!root.is_empty() && root != own),
        session: if root.is_empty() { text(&["/session_id", "/sessionId", "/conversationId"]) } else { root },
        cwd: text(&["/cwd", "/workspaceRoot"]).into(),
        source: text(&["/source"]),
        tool: text(&["/tool_name", "/toolName", "/toolCall/name"]),
        input: find(&["/tool_input", "/toolInput", "/toolCall/args"]),
        took: find(&["/duration_ms", "/durationMs"]).as_i64().unwrap_or(0),
        done: matches!(ended.as_str(), "" | "end_turn" | "NO_TOOL_CALL"),
    }
}

/// The files an edit is about to change.
fn files(said: &Said) -> Vec<PathBuf> {
    let text = |key: &str| said.input.get(key).and_then(Value::as_str);
    let keys = ["file_path", "path", "Path", "filePath", "target_file", "notebook_path"];
    let mut names: Vec<&str> = keys.iter().find_map(|k| text(k)).into_iter().collect();
    if names.is_empty() {
        // Codex names them inside the patch.
        let marks = ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "*** Move to: "];
        let patch = ["command", "patch", "input"].iter().find_map(|k| text(k)).or(said.input.as_str()).unwrap_or_default();
        names = patch.lines().filter_map(|l| marks.iter().find_map(|m| l.strip_prefix(m))).map(str::trim).collect();
    }
    let mut files: Vec<PathBuf> = names.into_iter().filter(|n| !n.is_empty()).map(|n| said.cwd.join(n)).collect();
    files.sort();
    files.dedup();
    files
}

/// Something for the agent to know, and something for its person.
fn context(provider: &Provider, event: &str, text: &str, person: Option<String>) -> Value {
    let mut out = json!({});
    if text.is_empty() && person.is_none() {
        return out;
    }
    if provider.id == "antigravity" {
        if !text.is_empty() {
            out["injectSteps"] = json!([{ "systemMessage": { "systemMessage": text } }]);
        }
        return out;
    }
    if !text.is_empty() {
        out["hookSpecificOutput"] = json!({ "hookEventName": event, "additionalContext": text });
    }
    if let Some(person) = person {
        out["systemMessage"] = person.into();
    }
    out
}

fn refuse(provider: &Provider, reason: &str) -> Value {
    match provider.id {
        "antigravity" => json!({ "decision": "deny", "reason": reason }),
        _ => json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason
        } }),
    }
}

/// The turn goes on with this.
fn go_on(provider: &Provider, text: &str) -> Value {
    json!({ "decision": if provider.id == "antigravity" { "continue" } else { "block" }, "reason": text })
}

/// Always answers with JSON, as Antigravity wants it, and never stands in the way: without an answer from Kinwire, work goes on.
pub async fn run(home: &Home, event: &str, id: &str) -> Result<()> {
    let answer = async {
        let provider = providers::find(id).filter(|p| p.hooked()).with_context(|| format!("there is no agent {id}"))?;
        let mut text = Vec::new();
        std::io::stdin().take(64 * 1024 * 1024).read_to_end(&mut text)?;
        let said = heard(&serde_json::from_slice(&text)?);
        // In a desktop app, sessions cannot be told apart.
        let Some((_, pid)) = providers::started_by().filter(|(p, _)| *p == provider) else { return Ok(json!({})) };
        anyhow::ensure!(!said.session.is_empty(), "the hook did not say which session it is");
        let caller =
            Caller { session: said.session.clone(), pid: Some(pid), cwd: said.cwd.clone(), socket: None, program: id.into() };
        answer(home, event, provider, said, caller).await
    };
    let out =
        tokio::time::timeout(Duration::from_secs(9), answer).await.unwrap_or_else(|_| Err(anyhow::anyhow!("it took too long")));
    println!(
        "{}",
        out.unwrap_or_else(|error| {
            eprintln!("kinwire: {error:#}");
            json!({})
        })
    );
    Ok(())
}

async fn collect(home: &Home, caller: &Caller) -> Result<String> {
    Ok(ipc::call::<Vec<String>>(home, &Request::Collect { caller: caller.clone() }).await?.join("\n\n"))
}

async fn answer(home: &Home, event: &str, provider: &'static Provider, said: Said, caller: Caller) -> Result<Value> {
    let nothing = Ok(json!({}));
    let running = ipc::running(home).await;
    let turn = |turn: Turn| Request::Turn { caller: caller.clone(), turn };
    match event {
        // A helper works for a session that is known already, and its end is not the end of that one.
        "start" | "end" | "turn" | "prompt" if said.helper => nothing,
        "start" | "edit" if !running && home.stopped().exists() => match event {
            "start" => {
                let text =
                    "Kinwire: your user has stopped it, so its tools do not work in this session until they run `kinwire start`.";
                Ok(context(provider, "SessionStart", text, None))
            }
            _ => nothing,
        },
        "start" => {
            up_to_date(home).await?;
            let me: ipc::Registered = ipc::call(home, &Request::Register(caller)).await?;
            let open: Opening =
                ipc::call(home, &Request::AccountFor { folder: said.cwd, model: String::new() }).await.unwrap_or_default();
            let new = !matches!(said.source.as_str(), "clear" | "compact");
            let warning = new.then(|| account_warning(&open, &providers::login_here(provider))).flatten();
            let mut text = welcome(&me);
            if !text.is_empty() {
                text.push_str(" Messages from the others reach you when a turn begins or ends.");
            }
            Ok(context(provider, "SessionStart", &text, warning))
        }
        "edit" => {
            ipc::ensure_running(home).await?;
            let mut before = Vec::new();
            for file in files(&said) {
                let file = file.to_str().context("the file has an unusual name")?.to_string();
                let request = Request::BeforeEdit { caller: caller.clone(), file };
                let taken: Taken = ipc::call(home, &request).await?;
                if !taken.blocked.is_empty() {
                    return Ok(refuse(provider, &mcp::turned_away(&taken.blocked)));
                }
                before.extend(mcp::had_before(&taken));
            }
            // Antigravity cannot be told anything along with an edit that goes through.
            let text = if provider.id == "antigravity" { String::new() } else { before.join("\n") };
            Ok(context(provider, "PreToolUse", &text, None))
        }
        _ if !running => nothing,
        "end" => ipc::call::<()>(home, &Request::Unregister { session: caller.session }).await.and(nothing),
        "prompt" => {
            ipc::call::<()>(home, &turn(Turn::Works)).await?;
            // Grok Build drops what this hook says, so there the messages wait for the end of the turn.
            let text = if provider.id == "grok" { String::new() } else { collect(home, &caller).await? };
            Ok(context(provider, "UserPromptSubmit", &text, None))
        }
        "turn" => {
            let text = if said.done { collect(home, &caller).await? } else { String::new() };
            if !text.is_empty() {
                return Ok(go_on(provider, &text));
            }
            ipc::call::<()>(home, &turn(Turn::Idle)).await.and(nothing)
        }
        "asks" => ipc::call::<()>(home, &turn(Turn::Asks { question: false })).await.and(nothing),
        "tool" => ipc::call::<()>(home, &turn(Turn::Went { began: now() - said.took })).await.and(nothing),
        _ => nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_is_understood() {
        let codex = heard(&json!({
            "session_id": "c-1", "cwd": "/w", "tool_name": "apply_patch",
            "tool_input": { "command": "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: src/b.rs\n@@\n-x\n+*** no\n*** Add File: /w/c.rs\n*** End Patch" }
        }));
        assert_eq!(codex.session, "c-1");
        assert_eq!(files(&codex), ["/w/c.rs", "/w/src/a.rs", "/w/src/b.rs"].map(PathBuf::from));

        let grok = json!({ "hookEventName": "pre_tool_use", "sessionId": "g-1", "cwd": "/w", "toolName": "search_replace", "toolInput": { "file_path": "x.rs" } });
        assert_eq!((heard(&grok).session.as_str(), files(&heard(&grok))), ("g-1", vec![PathBuf::from("/w/x.rs")]));
        assert!(heard(&json!({ "sessionId": "g-1", "reason": "end_turn" })).done);
        assert!(!heard(&json!({ "sessionId": "g-1", "reason": "shutdown" })).done);
        assert!(heard(&json!({ "sessionId": "g-2", "subagentType": "explore" })).helper);

        let agy = json!({ "conversationId": "a-1", "rootConversationId": "a-1", "cwd": "/w", "toolCall": { "name": "edit_file", "args": { "Path": "/w/y.rs" } } });
        assert_eq!((heard(&agy).helper, files(&heard(&agy))), (false, vec![PathBuf::from("/w/y.rs")]));
        let helper =
            heard(&json!({ "conversationId": "a-2", "rootConversationId": "a-1", "terminationReason": "USER_CANCELED" }));
        assert!(helper.helper && helper.session == "a-1" && !helper.done);
        assert!(files(&heard(&json!({ "session_id": "c", "tool_input": { "command": "ls" } }))).is_empty());
    }
}
