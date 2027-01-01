//! Makes an agent ready in one go: gets its command, adds Kinwire to it and signs the person in. What is done already is left
//! out, so after a problem it can simply be started again.

use crate::providers::{Kind, Login, Provider};
use crate::{claude, connect};
use anyhow::{Context, Result, ensure};
use std::process::{Command, Stdio};

/// The installer its maker offers for the command, and the shell that is for.
pub fn installer(provider: &Provider) -> Option<(&'static str, &'static str)> {
    match provider.id {
        "claude" => Some(("https://claude.ai/install.sh", "bash")),
        "codex" => Some(("https://chatgpt.com/codex/install.sh", "sh")),
        "grok" => Some(("https://x.ai/cli/install.sh", "bash")),
        "antigravity" => Some(("https://antigravity.google/cli/install.sh", "bash")),
        _ => None,
    }
}

fn sign_in(provider: &Provider) -> &'static [&'static str] {
    match provider.id {
        "claude" => &["auth", "login"],
        "antigravity" => &["acp", "--login"],
        _ => &["login"],
    }
}

/// Whether Kinwire is a part of it.
pub fn takes_part(login: &Login) -> bool {
    match login.provider.kind {
        Kind::Claude => login.folder().is_ok_and(|f| claude::has_plugin(&f)),
        _ => connect::connected(login),
    }
}

/// What will happen, for the person to agree to.
pub fn steps(login: &Login) -> Vec<String> {
    let (provider, mut steps) = (login.provider, Vec::new());
    if let (None, Some((site, _))) = (provider.path(), installer(provider)) {
        steps.push(format!("Get the command {} with its maker’s installer, {site}", provider.program));
    }
    if !takes_part(login) {
        steps.push(match provider.kind {
            Kind::Claude => "Add the Kinwire plugin to it".into(),
            _ => "Add Kinwire’s tools and hooks to its settings".into(),
        });
    }
    steps.push("Sign you in, in your browser, if you are not yet".into());
    steps
}

/// Its program, for the account that is meant.
pub fn command(login: &Login) -> Result<Command> {
    let path = login.provider.path().with_context(|| login.provider.missing())?;
    let mut command = Command::new(path);
    if !login.account.is_empty() {
        match login.provider.kind {
            Kind::Folder { var, .. } => drop(command.env(var, login.folder()?)),
            Kind::Claude => drop(command.env("CLAUDE_CONFIG_DIR", login.folder()?)),
            _ => {}
        }
    }
    Ok(command)
}

/// Nothing if it does not tell.
fn signed_in(login: &Login) -> Option<bool> {
    let asks = |args: &[&str]| {
        let done = command(login).ok()?.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        Some(done.ok()?.success())
    };
    match login.provider.id {
        "claude" => asks(&["auth", "status"]),
        "codex" => asks(&["login", "status"]),
        "grok" => {
            let key = std::env::var_os("XAI_API_KEY").is_some_and(|k| !k.is_empty());
            let kept = login.folder().ok()?.join("auth.json");
            // An empty list is what is left after signing out.
            Some(key || std::fs::metadata(kept).is_ok_and(|m| m.len() > 2))
        }
        _ => None,
    }
}

fn get(provider: &Provider) -> Result<()> {
    let (site, shell) = installer(provider).with_context(|| provider.missing())?;
    println!("\nGetting {} from {site}", provider.program);
    // All of it first, so that a connection that breaks never runs half of it.
    let got = Command::new("curl").args(["-fsSL", "--proto", "=https", site]).stderr(Stdio::inherit()).output();
    let got = got.context("curl is needed to get it, and is not installed")?;
    let script = String::from_utf8(got.stdout).unwrap_or_default();
    ensure!(got.status.success() && script.starts_with("#!"), "the installer could not be loaded from {site}");
    let done = Command::new(shell).args(["-c", &script]).status().with_context(|| format!("cannot start {shell}"))?;
    ensure!(done.success(), "the installer of {} stopped with an error", provider.name);
    ensure!(provider.path().is_some(), "the installer ended, but there is still no command {}", provider.program);
    Ok(())
}

/// The plugin, for the account that is meant.
pub fn plugin(login: &Login) -> Result<()> {
    for args in [["marketplace", "add", "AlternativeLua/kinwire"], ["install", "kinwire@kinwire", "--scope=user"]] {
        let done = command(login)?.arg("plugin").args(args).status().context("cannot start claude")?;
        ensure!(done.success(), "the plugin was not installed");
    }
    Ok(())
}

/// Does what is missing, in an order in which each part is of use without the next.
pub fn run(login: &Login) -> Result<()> {
    let (provider, name) = (login.provider, login.name());
    if provider.path().is_none() {
        get(provider)?;
    }
    if !takes_part(login) {
        println!("\nAdding Kinwire to {name}");
        match provider.kind {
            Kind::Claude => plugin(login)?,
            _ => connect::connect(login)?,
        }
    }
    if signed_in(login) != Some(true) {
        println!("\nSigning in to {name}. Your browser opens for that.");
        let args = sign_in(provider);
        let done = command(login)?.args(args).status().with_context(|| format!("cannot start {}", provider.program))?;
        ensure!(done.success(), "{name} is connected, but you are not signed in. Try: {} {}", provider.program, args.join(" "));
    }
    println!("\n{name} is ready. It counts for new sessions.");
    if provider.id == "codex" {
        println!("Codex asks you to review Kinwire’s hooks once: open it in a terminal and type /hooks.");
    }
    Ok(())
}
