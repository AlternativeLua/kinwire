//! What an agent can reach besides the project: MCP servers, the connectors of a Claude account, and plugins. The agent keeps all
//! of that itself, so it is asked and told through its own commands.

use crate::providers::Login;
use crate::setup;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Where a server comes from, which decides what can be done with it here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum From {
    /// The person added it.
    Own,
    /// It belongs to the account on claude.ai.
    Connector,
    /// A plugin brings it along.
    Plugin,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stands {
    Connected,
    SignIn,
    Failed,
    /// It was not tried, for example as the folder is not trusted yet.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    /// As the agent calls it.
    pub id: String,
    pub name: String,
    /// The computer it is on, or the program that is started. Never all of it, as a key can be a part of that.
    pub place: String,
    pub from: From,
    pub stands: Stands,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    /// Who offers it.
    pub shop: String,
    pub about: String,
    pub on: bool,
    /// `user`, `project` or `local`.
    pub scope: String,
}

/// Which agents can be asked for their servers.
pub fn has_servers(login: &Login) -> bool {
    matches!(login.provider.id, "claude" | "codex")
}

pub fn has_plugins(login: &Login) -> bool {
    login.provider.is_claude()
}

/// Runs a command of the agent, and hands it this by its input.
fn ask(login: &Login, folder: &Path, path: Option<&str>, args: &[&str], input: Option<&str>) -> Result<String> {
    let mut command: Command = setup::command(login)?;
    command.args(args).current_dir(folder).env("NO_COLOR", "1").stdout(Stdio::piped()).stderr(Stdio::piped());
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command.spawn().with_context(|| format!("cannot start {}", login.provider.program))?;
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        pipe.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let all = [String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout)].concat();
        let line = all.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it did not work").to_string();
        bail!("{}", crate::guard::one_line(&line, 240));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `https://mcp.example.com/…` as `mcp.example.com`, and a command as its program.
fn place_of(what: &str) -> String {
    let what = what.trim();
    if let Some((_, rest)) = what.split_once("://") {
        let host = rest.split(['/', '?', '#', ' ']).next().unwrap_or_default();
        return host.rsplit('@').next().unwrap_or_default().to_string();
    }
    let program = what.split_whitespace().next().unwrap_or_default();
    program.rsplit('/').next().unwrap_or_default().to_string()
}

/// What `claude mcp list` writes, a line for each: `name: address (HTTP) - ✔ Connected`.
fn servers_in(text: &str) -> Vec<Server> {
    let line = |line: &str| {
        let (id, rest) = line.trim().split_once(": ")?;
        let (what, word) = rest.rsplit_once(" - ")?;
        let word = word.to_lowercase();
        let stands = match () {
            _ if word.contains("authentication") || word.contains("sign in") => Stands::SignIn,
            _ if word.contains("failed") || word.contains('✘') || word.contains('✗') => Stands::Failed,
            _ if word.contains("connected") => Stands::Connected,
            _ => Stands::Unknown,
        };
        let (from, name) = match (id.strip_prefix("claude.ai "), id.strip_prefix("plugin:")) {
            (Some(name), _) => (From::Connector, name.to_string()),
            (_, Some(name)) => (From::Plugin, name.split(':').next_back().unwrap_or(name).to_string()),
            _ => (From::Own, id.to_string()),
        };
        Some(Server { id: id.into(), name, place: place_of(what), from, stands })
    };
    text.lines().filter_map(line).collect()
}

/// What `codex mcp list --json` writes.
fn codex_servers_in(text: &str) -> Result<Vec<Server>> {
    let list: Vec<Value> = serde_json::from_str(text).context("Codex gave an answer that makes no sense")?;
    let one = |s: &Value| {
        let name = s["name"].as_str()?.to_string();
        let way = &s["transport"];
        let what = way["url"].as_str().or(way["command"].as_str()).unwrap_or_default();
        let stands = match (s["enabled"].as_bool(), s["auth_status"].as_str()) {
            (_, Some("not_logged_in")) => Stands::SignIn,
            _ => Stands::Unknown,
        };
        Some(Server { id: name.clone(), name, place: place_of(what), from: From::Own, stands })
    };
    Ok(list.iter().filter_map(one).collect())
}

/// Every server the agent knows in this folder. Claude Code tries each, which can take a while.
pub fn servers(login: &Login, folder: &Path, path: Option<&str>) -> Result<Vec<Server>> {
    match login.provider.id {
        "codex" => codex_servers_in(&ask(login, folder, path, &["mcp", "list", "--json"], None)?),
        _ => Ok(servers_in(&ask(login, folder, path, &["mcp", "list"], None)?)),
    }
}

/// The words of a command, where quotes keep some together as in a shell. Nothing else of a shell counts.
fn words(text: &str) -> Result<Vec<String>> {
    let (mut all, mut word, mut quote, mut some) = (Vec::new(), String::new(), None, false);
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => (quote, some) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if some || !word.is_empty() {
                    all.push(std::mem::take(&mut word));
                }
                some = false;
            }
            (None, c) => word.push(c),
        }
    }
    ensure!(quote.is_none(), "A quote is open at the end of the command");
    if some || !word.is_empty() {
        all.push(word);
    }
    Ok(all)
}

/// A server as it is written down: by its address, or by the command that starts it with `KEY=value` before it.
fn written(what: &str, token: &str) -> Result<Value> {
    let (what, token) = (what.trim(), token.trim());
    if what.starts_with("https://") || what.starts_with("http://") {
        ensure!(!what.contains(char::is_whitespace), "An address has no spaces in it");
        let home = ["localhost", "127.0.0.1", "[::1]"];
        let host = what.split("://").nth(1).unwrap_or_default().split(['/', '?', '#']).next().unwrap_or_default();
        // A name in front of it can look like another computer.
        let host = host.rsplit('@').next().unwrap_or_default();
        let here = home.iter().any(|h| host.strip_prefix(h).is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])));
        ensure!(what.starts_with("https://") || here, "Only https is safe, except for a server on this computer");
        let kind = if what.trim_end_matches('/').ends_with("/sse") { "sse" } else { "http" };
        let mut server = json!({ "type": kind, "url": what });
        if !token.is_empty() {
            ensure!(!token.contains(char::is_control), "The token has letters in it that cannot be sent");
            let token = token.strip_prefix("Bearer ").unwrap_or(token);
            server["headers"] = json!({ "Authorization": format!("Bearer {token}") });
        }
        return Ok(server);
    }
    let mut words = words(what)?.into_iter().peekable();
    let mut env = serde_json::Map::new();
    let is_name = |name: &str| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    while let Some((name, value)) = words.peek().and_then(|w| w.split_once('=')).filter(|(name, _)| is_name(name)) {
        env.insert(name.into(), value.into());
        words.next();
    }
    let program = words.next().context("Write its address, or the command that starts it")?;
    ensure!(token.is_empty(), "A token is only for a server with an address. Put it before the command, as in KEY=value");
    Ok(json!({ "type": "stdio", "command": program, "args": words.collect::<Vec<_>>(), "env": env }))
}

/// Adds a server for every project of this login.
pub fn add_server(login: &Login, path: Option<&str>, name: &str, what: &str, token: &str) -> Result<()> {
    let name = name.trim();
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    ensure!(!name.is_empty() && name.chars().all(fine) && !name.starts_with('-'), "A name can use letters, digits, - and _");
    let server = written(what, token)?;
    let home = std::env::home_dir().context("no home directory")?;
    if login.provider.id == "codex" {
        ensure!(token.trim().is_empty(), "For Codex, sign in to the server after adding it, and leave the token out");
        let get = |key: &str| server[key].as_str().unwrap_or_default().to_string();
        let mut args = vec!["mcp".to_string(), "add".into(), name.into()];
        if server["type"] == "stdio" {
            for (key, value) in server["env"].as_object().into_iter().flatten() {
                args.extend(["--env".into(), format!("{key}={}", value.as_str().unwrap_or_default())]);
            }
            args.extend(["--".into(), get("command")]);
            args.extend(server["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)));
        } else {
            args.extend(["--url".into(), get("url")]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        return ask(login, &home, path, &args, None).map(drop);
    }
    // By its input, as others on this computer can read the arguments of a program, and a key can be in there.
    ask(login, &home, path, &["mcp", "add-json", "--scope", "user", name, "-"], Some(&server.to_string())).map(drop)
}

pub fn remove_server(login: &Login, folder: &Path, path: Option<&str>, id: &str) -> Result<()> {
    ensure!(!id.starts_with('-'), "that is no name");
    ask(login, folder, path, &["mcp", "remove", id], None).map(drop)
}

fn plugin_of(value: &Value) -> Option<Plugin> {
    let id = value["id"].as_str().or(value["pluginId"].as_str())?.to_string();
    let (name, shop) = id.rsplit_once('@').map_or((id.as_str(), ""), |(name, shop)| (name, shop));
    Some(Plugin {
        name: name.into(),
        shop: shop.into(),
        about: value["description"].as_str().unwrap_or_default().lines().next().unwrap_or_default().into(),
        on: value["enabled"].as_bool().unwrap_or_default(),
        scope: value["scope"].as_str().unwrap_or("user").into(),
        id,
    })
}

/// Those for every project, and those of this one.
fn plugins_in(text: &str, folder: &Path) -> Result<Vec<Plugin>> {
    let list: Vec<Value> = serde_json::from_str(text).context("Claude Code gave an answer that makes no sense")?;
    let counts = |p: &&Value| p["projectPath"].as_str().is_none_or(|project| folder.starts_with(project));
    let mut all: Vec<Plugin> = list.iter().filter(counts).filter_map(plugin_of).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name).then(a.scope.cmp(&b.scope)));
    Ok(all)
}

pub fn plugins(login: &Login, folder: &Path, path: Option<&str>) -> Result<Vec<Plugin>> {
    plugins_in(&ask(login, folder, path, &["plugin", "list", "--json"], None)?, folder)
}

/// Every plugin that one of the known marketplaces offers and that is not here yet.
pub fn offered(login: &Login, path: Option<&str>) -> Result<Vec<Plugin>> {
    let home = std::env::home_dir().context("no home directory")?;
    let text = ask(login, &home, path, &["plugin", "list", "--available", "--json"], None)?;
    let all: Value = serde_json::from_str(&text).context("Claude Code gave an answer that makes no sense")?;
    Ok(all["available"].as_array().into_iter().flatten().filter_map(plugin_of).collect())
}

/// What is done with a plugin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Do {
    Install,
    Enable,
    Disable,
    Remove,
}

pub fn change(login: &Login, folder: &Path, path: Option<&str>, plugin: &Plugin, what: Do) -> Result<()> {
    ensure!(!plugin.id.starts_with('-'), "that is no plugin");
    let (verb, scope) = match what {
        Do::Install => ("install", "user"),
        Do::Enable => ("enable", plugin.scope.as_str()),
        Do::Disable => ("disable", plugin.scope.as_str()),
        Do::Remove => ("uninstall", plugin.scope.as_str()),
    };
    ask(login, folder, path, &["plugin", verb, "--scope", scope, &plugin.id], None).map(drop)
}

/// Adds a marketplace, which is a repository or an address.
pub fn add_shop(login: &Login, path: Option<&str>, source: &str) -> Result<()> {
    let source = source.trim();
    ensure!(!source.is_empty() && !source.starts_with('-') && !source.contains(char::is_whitespace), "Write it as owner/name");
    let home = std::env::home_dir().context("no home directory")?;
    ask(login, &home, path, &["plugin", "marketplace", "add", source], None).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_servers_is_understood() {
        let text = "Checking MCP server health…\n\nclaude.ai Google Drive: https://drivemcp.googleapis.com/mcp/v1 - ✔ Connected\n\
            plugin:kinwire:kinwire: kinwire mcp - - Not checked (folder not trusted; run `claude` here)\n\
            sentry: https://me:secret@mcp.sentry.dev/mcp?key=secret (HTTP) - ! Needs authentication\n\
            files: /opt/bin/npx -y server --token secret - ✘ Failed to connect\n";
        let all = servers_in(text);
        let seen: Vec<_> = all.iter().map(|s| (s.name.as_str(), s.place.as_str(), s.from, s.stands)).collect();
        assert_eq!(
            seen,
            [
                ("Google Drive", "drivemcp.googleapis.com", From::Connector, Stands::Connected),
                ("kinwire", "kinwire", From::Plugin, Stands::Unknown),
                ("sentry", "mcp.sentry.dev", From::Own, Stands::SignIn),
                ("files", "npx", From::Own, Stands::Failed),
            ]
        );
        assert!(!format!("{all:?}").contains("secret"));
        let codex = r#"[{"name":"docs","enabled":true,"transport":{"type":"streamable_http","url":"https://x.dev/mcp"},"auth_status":"not_logged_in"}]"#;
        let codex = codex_servers_in(codex).unwrap();
        assert_eq!((codex[0].place.as_str(), codex[0].stands), ("x.dev", Stands::SignIn));
    }

    #[test]
    fn a_server_is_an_address_or_a_command() {
        let get = |what: &str, token: &str| written(what, token);
        assert_eq!(get("https://x.dev/mcp", "").unwrap(), json!({ "type": "http", "url": "https://x.dev/mcp" }));
        assert_eq!(get("https://x.dev/sse", "Bearer abc").unwrap()["headers"]["Authorization"], "Bearer abc");
        let server = get("KEY=a=b npx -y \"my server\" --at x=1 ''", "").unwrap();
        assert_eq!(
            server,
            json!({ "type": "stdio", "command": "npx", "args": ["-y", "my server", "--at", "x=1", ""], "env": { "KEY": "a=b" } })
        );
        assert!(get("http://localhost:3000/mcp", "").is_ok() && get("http://127.0.0.1/mcp", "").is_ok());
        for bad in [
            "",
            "  ",
            "KEY=1",
            "http://x.dev/mcp",
            "http://localhost.evil.example/mcp",
            "http://localhost:80@evil.example/mcp",
            "npx 'open",
            "https://x.dev/a b",
        ] {
            assert!(get(bad, "").is_err(), "{bad}");
        }
        assert!(get("npx server", "token").is_err());
    }

    #[test]
    fn plugins_of_other_projects_are_left_out() {
        let text = r#"[{"id":"b@shop","scope":"user","enabled":true},{"id":"a@shop","scope":"project","enabled":false,"projectPath":"/w/a"},
            {"id":"c@shop","scope":"local","enabled":true,"projectPath":"/w/other"}]"#;
        let all = plugins_in(text, Path::new("/w/a/src")).unwrap();
        let seen: Vec<_> = all.iter().map(|p| (p.name.as_str(), p.shop.as_str(), p.on, p.scope.as_str())).collect();
        assert_eq!(seen, [("a", "shop", false, "project"), ("b", "shop", true, "user")]);
    }
}
