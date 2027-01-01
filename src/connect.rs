//! Adds Kinwire to agents that have no plugin of it: its hooks and its tools, and nothing else of their settings.

use crate::claude::{read, write};
use crate::providers::{Kind, Login, Provider};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What is said before anyone agrees to it.
pub fn means(provider: &Provider) -> String {
    let more =
        if provider.id == "codex" { " Codex then asks you to review the hooks before it runs them: type /hooks." } else { "" };
    format!("{} needs Kinwire’s tools and hooks to take part. They are added to its own settings.{more}", provider.name)
}

/// Our event, theirs, and which tools it is for.
fn events(provider: &Provider) -> &'static [(&'static str, &'static str, Option<&'static str>)] {
    match provider.id {
        "codex" => &[
            ("start", "SessionStart", None),
            ("prompt", "UserPromptSubmit", None),
            ("edit", "PreToolUse", Some("^(apply_patch|Edit|Write)$")),
            ("asks", "PermissionRequest", None),
            ("tool", "PostToolUse", None),
            ("turn", "Stop", None),
            ("end", "SessionEnd", None),
        ],
        "grok" => &[
            ("start", "SessionStart", None),
            ("prompt", "UserPromptSubmit", None),
            ("edit", "PreToolUse", Some("Edit|Write|MultiEdit|NotebookEdit")),
            ("tool", "PostToolUse", None),
            ("turn", "Stop", None),
            ("end", "SessionEnd", None),
        ],
        "antigravity" => &[
            ("start", "SessionStart", None),
            ("prompt", "PreInvocation", None),
            ("edit", "PreToolUse", Some("write_file|edit_file")),
            ("tool", "PostToolUse", Some("*")),
            ("turn", "Stop", None),
        ],
        _ => &[],
    }
}

fn program() -> Result<String> {
    let own = std::env::current_exe().context("cannot tell where kinwire is")?;
    // One that was only built to try it is gone after a while, and the one that is installed stays.
    let built = own.parent().is_some_and(|f| f.ends_with("target/debug") || f.ends_with("target/release"));
    let installed = std::env::home_dir().map(|home| home.join(".cargo/bin/kinwire")).filter(|p| built && p.is_file());
    let path = installed.unwrap_or(own);
    Ok(path.to_str().context("the path of kinwire has unusual characters")?.to_string())
}

/// For a shell, whatever is in the path.
fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

fn mark(provider: &Provider) -> String {
    format!("--from {}", provider.id)
}

fn hooks(provider: &Provider, program: &str) -> Map<String, Value> {
    let mut all = Map::new();
    for (ours, theirs, tools) in events(provider) {
        let command = format!("{} hook {ours} {}", quoted(program), mark(provider));
        let handler = json!({ "type": "command", "command": command, "timeout": 10 });
        let entry = match (provider.kind == Kind::Single && tools.is_none(), tools) {
            (true, _) => handler,
            (_, Some(tools)) => json!({ "matcher": tools, "hooks": [handler] }),
            (_, None) => json!({ "hooks": [handler] }),
        };
        all.insert((*theirs).into(), json!([entry]));
    }
    all
}

fn hook_file(login: &Login) -> Result<PathBuf> {
    let folder = login.folder()?;
    Ok(if login.provider.id == "grok" { folder.join("hooks/kinwire.json") } else { folder.join("hooks.json") })
}

fn is_ours(entry: &Value, provider: &Provider) -> bool {
    let list = entry.get("hooks").and_then(Value::as_array);
    let ours = |h: &Value| {
        let command = h.get("command").and_then(Value::as_str).unwrap_or_default();
        command.contains(" hook ") && command.ends_with(&mark(provider))
    };
    list.is_some_and(|l| !l.is_empty() && l.iter().all(ours))
}

/// The file with our hooks in it, or without them. Everything else stays as it is, in its order.
fn merged(mut all: Map<String, Value>, provider: &Provider, ours: Option<Map<String, Value>>) -> Result<Map<String, Value>> {
    if provider.kind == Kind::Single {
        match ours {
            Some(ours) => drop(all.insert("kinwire".into(), ours.into())),
            None => drop(all.shift_remove("kinwire")),
        }
        return Ok(all);
    }
    let hooks = all.entry("hooks").or_insert_with(|| json!({})).as_object_mut().context("its hooks are not a list by event")?;
    for list in hooks.values_mut().filter_map(Value::as_array_mut) {
        list.retain(|entry| !is_ours(entry, provider));
    }
    for (event, entries) in ours.unwrap_or_default() {
        let list = hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().context("its hooks are not lists")?;
        list.extend(entries.as_array().cloned().unwrap_or_default());
    }
    hooks.retain(|_, list| list.as_array().is_none_or(|l| !l.is_empty()));
    Ok(all)
}

/// Whether Kinwire is a part of it at all, in whichever version.
pub fn is_there(login: &Login) -> bool {
    let provider = login.provider;
    if !provider.hooked() {
        return login.folder().is_ok_and(|f| crate::claude::has_plugin(&f));
    }
    let Ok(all) = hook_file(login).and_then(|file| read(&file)) else { return false };
    let lists = all.get("hooks").and_then(Value::as_object).into_iter().flat_map(Map::values);
    all.contains_key("kinwire") || lists.filter_map(Value::as_array).flatten().any(|entry| is_ours(entry, provider))
}

/// Whether the hooks are there, and call this very program.
pub fn connected(login: &Login) -> bool {
    let check = || {
        let before = read(&hook_file(login)?)?;
        let after = merged(before.clone(), login.provider, Some(hooks(login.provider, &program()?)))?;
        anyhow::Ok(before == after)
    };
    check().unwrap_or(false)
}

fn tools(login: &Login, args: &[&str]) -> Result<std::process::Output> {
    let path = login.provider.path().with_context(|| login.provider.missing())?;
    let mut command = Command::new(path);
    if let Kind::Folder { var, .. } = login.provider.kind {
        command.env(var, login.folder()?);
    }
    command.args(args).stdin(Stdio::null()).output().with_context(|| format!("cannot start {}", login.provider.program))
}

fn antigravity_tools(folder: &Path, program: Option<&str>) -> Result<()> {
    let file = folder.join("mcp_config.json");
    let mut all = read(&file)?;
    let servers = all.entry("mcpServers").or_insert_with(|| json!({})).as_object_mut().context("its servers are not a list")?;
    match program {
        Some(program) => drop(servers.insert("kinwire".into(), json!({ "command": program, "args": ["mcp"] }))),
        None if servers.shift_remove("kinwire").is_none() => return Ok(()),
        None => {}
    }
    write(&file, &all)
}

pub fn connect(login: &Login) -> Result<()> {
    let provider = login.provider;
    ensure!(provider.hooked(), "{} works with the Kinwire plugin of Claude Code", provider.name);
    let (program, file) = (program()?, hook_file(login)?);
    // Read first: a file that cannot be understood is left alone, and then nothing at all is changed.
    let new = merged(read(&file)?, provider, Some(hooks(provider, &program)))?;
    let folder = login.folder()?;
    if !folder.is_dir() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
    }
    if provider.kind == Kind::Single {
        antigravity_tools(&folder, Some(&program))?;
    } else {
        // There may be one from an earlier version, at another path.
        let _ = tools(login, &["mcp", "remove", "kinwire"]);
        let out = tools(login, &["mcp", "add", "kinwire", "--", &program, "mcp"])?;
        if !out.status.success() {
            bail!("{} did not take Kinwire’s tools: {}", provider.name, String::from_utf8_lossy(&out.stderr).trim());
        }
    }
    write(&file, &new)
}

pub fn disconnect(login: &Login) -> Result<()> {
    let provider = login.provider;
    ensure!(provider.hooked(), "{} works with the plugin of Claude Code; remove that there", provider.name);
    let file = hook_file(login)?;
    if provider.id == "grok" {
        if file.exists() {
            std::fs::remove_file(&file)?;
        }
    } else if file.exists() {
        write(&file, &merged(read(&file)?, provider, None)?)?;
    }
    match provider.kind {
        Kind::Single => antigravity_tools(&login.folder()?, None),
        _ => {
            let out = tools(login, &["mcp", "remove", "kinwire"])?;
            ensure!(
                out.status.success(),
                "the hooks are gone, but not the tools: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::find;

    #[test]
    fn hooks_of_the_person_stay_and_ours_come_and_go() {
        let codex = find("codex").unwrap();
        let theirs = r#"{"description":"mine","hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}],"PreToolUse":[{"matcher":"^Bash$","hooks":[{"type":"command","command":"check hook"}]}]}}"#;
        let before: Map<String, Value> = serde_json::from_str(theirs).unwrap();
        let with = merged(before.clone(), codex, Some(hooks(codex, "/old/kinwire"))).unwrap();
        let again = merged(with.clone(), codex, Some(hooks(codex, "/it's/kinwire"))).unwrap();
        assert_ne!(with, again);
        assert_eq!(again["hooks"]["Stop"].as_array().unwrap().len(), 2, "an earlier path is replaced");
        assert_eq!(again["hooks"]["Stop"][1]["hooks"][0]["command"], r"'/it'\''s/kinwire' hook turn --from codex");
        assert_eq!(merged(again, codex, None).unwrap(), before);
        assert!(merged(serde_json::from_str(r#"{"hooks":[]}"#).unwrap(), codex, None).is_err());
    }

    #[test]
    fn antigravity_gets_a_group_of_its_own() {
        let agy = find("antigravity").unwrap();
        let before: Map<String, Value> = serde_json::from_str(r#"{"mine":{"Stop":[{"command":"x"}]}}"#).unwrap();
        let with = merged(before.clone(), agy, Some(hooks(agy, "/k"))).unwrap();
        assert_eq!(with["kinwire"]["Stop"][0]["command"], "'/k' hook turn --from antigravity");
        assert_eq!(with["kinwire"]["PreToolUse"][0]["matcher"], "write_file|edit_file");
        assert_eq!(merged(with, agy, None).unwrap(), before);
    }
}
