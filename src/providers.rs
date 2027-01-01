//! The coding agents Kinwire works with, and the accounts each of them has on this computer.
//!
//! A login is written as one word: nothing for the usual Claude account, `work` for another one, and `codex`, `codex/work` or
//! `ollama/qwen3:8b` for everything else.

use crate::claude;
use crate::guard;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, PartialEq)]
pub enum Kind {
    Claude,
    /// Keeps each account in a folder of its own, which this variable names.
    Folder {
        var: &'static str,
        folder: &'static str,
    },
    /// Has one account at a time, for the whole computer.
    Single,
    /// Runs models on this computer. Claude Code is the agent, and asks them instead of Anthropic.
    Local {
        address: &'static str,
        start: &'static str,
    },
}

#[derive(Debug, PartialEq)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// One cell wide in every terminal font, so that names stay in line.
    pub icon: &'static str,
    pub program: &'static str,
    pub site: &'static str,
    pub kind: Kind,
}

pub static ALL: [Provider; 8] = [
    Provider {
        id: "claude",
        name: "Claude Code",
        icon: "✻",
        program: "claude",
        site: "https://code.claude.com",
        kind: Kind::Claude,
    },
    Provider {
        id: "codex",
        name: "Codex",
        icon: "⬡",
        program: "codex",
        site: "https://developers.openai.com/codex",
        kind: Kind::Folder { var: "CODEX_HOME", folder: ".codex" },
    },
    Provider {
        id: "grok",
        name: "Grok Build",
        icon: "⊘",
        program: "grok",
        site: "https://x.ai/cli",
        kind: Kind::Folder { var: "GROK_HOME", folder: ".grok" },
    },
    Provider {
        id: "antigravity",
        name: "Antigravity",
        icon: "▲",
        program: "agy",
        site: "https://antigravity.google/docs/install",
        kind: Kind::Single,
    },
    Provider {
        id: "ollama",
        name: "Ollama",
        icon: "◉",
        program: "claude",
        site: "https://ollama.com",
        kind: Kind::Local { address: "http://127.0.0.1:11434", start: "ollama serve" },
    },
    Provider {
        id: "lmstudio",
        name: "LM Studio",
        icon: "≡",
        program: "claude",
        site: "https://lmstudio.ai",
        kind: Kind::Local { address: "http://127.0.0.1:1234", start: "lms server start" },
    },
    Provider {
        id: "llamacpp",
        name: "llama.cpp",
        icon: "λ",
        program: "claude",
        site: "https://github.com/ggml-org/llama.cpp",
        kind: Kind::Local { address: "http://127.0.0.1:9931", start: "llama-server -m <model.gguf>" },
    },
    // Runs one model on several computers together, each with a part of it.
    Provider {
        id: "exo",
        name: "exo",
        icon: "⊞",
        program: "claude",
        site: "https://github.com/exo-explore/exo",
        kind: Kind::Local { address: "http://127.0.0.1:52415", start: "uv run exo" },
    },
];

/// Says which login a session has where its folder does not, as with models on this computer.
pub const LOGIN: &str = "KINWIRE_LOGIN";

pub fn find(id: &str) -> Option<&'static Provider> {
    ALL.iter().find(|p| p.id == id)
}

pub fn icon(id: &str) -> &'static str {
    find(id).map_or("", |p| p.icon)
}

impl Provider {
    pub fn is_claude(&self) -> bool {
        self.kind == Kind::Claude
    }

    pub fn is_local(&self) -> bool {
        matches!(self.kind, Kind::Local { .. })
    }

    /// Has hooks of its own, and no way to be woken while it is idle.
    pub fn hooked(&self) -> bool {
        matches!(self.kind, Kind::Folder { .. } | Kind::Single)
    }

    pub fn has_accounts(&self) -> bool {
        matches!(self.kind, Kind::Claude | Kind::Folder { .. })
    }

    /// Where its program is. The background program may have been started without the person's own PATH.
    pub fn path(&self) -> Option<PathBuf> {
        let home = std::env::home_dir().unwrap_or_default();
        let own = [".local/bin", ".grok/bin", ".cargo/bin", ".npm-global/bin", ".bun/bin"].map(|f| home.join(f));
        let usual = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).chain(own).chain(usual).map(|f| f.join(self.program)).find(|p| p.is_file())
    }

    /// Whether only its app is here. The app of an agent does not bring the command, which is what Kinwire works with.
    pub fn only_app(&self) -> bool {
        let app = match self.id {
            "codex" => "Codex.app",
            "grok" => "Grok Build.app",
            "antigravity" => "Antigravity.app",
            _ => return false,
        };
        let home = std::env::home_dir().unwrap_or_default();
        let folders = ["/Applications".into(), home.join("Applications")];
        self.path().is_none() && folders.iter().any(|f: &PathBuf| f.join(app).is_dir())
    }

    /// What to say when its program is not here.
    pub fn missing(&self) -> String {
        let what = match self.only_app() {
            true => format!("The {} app is here, but not its command {}, which Kinwire works with.", self.name, self.program),
            false => format!("{} is not installed on this computer.", self.name),
        };
        match crate::setup::installer(self) {
            Some(_) => format!("{what} Kinwire sets it up with: kinwire connect {}", self.id),
            None => format!("{what} Get it at {}", self.site),
        }
    }

    /// The accounts there are folders for, without the usual one.
    fn named(&self) -> Vec<String> {
        let Kind::Folder { folder, .. } = self.kind else {
            return if self.is_claude() { claude::accounts() } else { Vec::new() };
        };
        let start = format!("{folder}-");
        let entries = std::env::home_dir().and_then(|home| std::fs::read_dir(home).ok()).into_iter().flatten().flatten();
        let mut names: Vec<String> = entries
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str()?.strip_prefix(&start).map(String::from))
            .filter(|n| guard::is_slug(n))
            .collect();
        names.sort();
        names
    }

    /// Every login that can be chosen here without typing it.
    pub fn logins(&'static self) -> Vec<Login> {
        let login = |account: String| Login { provider: self, account };
        match self.kind {
            Kind::Local { .. } => self.models().unwrap_or_default().into_iter().map(login).collect(),
            _ => std::iter::once(String::new()).chain(self.named()).map(login).filter(|l| parse(&l.key()).is_ok()).collect(),
        }
    }

    /// Where it answers on this computer.
    pub fn address(&self) -> Option<String> {
        let Kind::Local { address, .. } = self.kind else { return None };
        let set = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        Some(match self.id {
            "ollama" => set("OLLAMA_HOST").map_or(address.into(), |host| ollama_address(&host)),
            "llamacpp" => set("LLAMA_ARG_PORT").map_or(address.into(), |port| format!("http://127.0.0.1:{}", port.trim())),
            _ => address.into(),
        })
    }

    /// The models it has, or an error when it does not answer.
    pub fn models(&self) -> Result<Vec<String>> {
        // It lists everything one could download, and answers only for what it has started.
        if self.id == "exo" {
            return Ok(started_in(&self.ask("/state/instances", None, 2)?));
        }
        models_in(&self.ask("/v1/models", None, 2)?)
    }

    /// Asks the program that runs the models. With a text, that is sent.
    fn ask(&self, path: &str, text: Option<String>, seconds: u32) -> Result<Vec<u8>> {
        let address = self.address().context("it has no models of its own")?;
        // Tests of the screen must not depend on what runs on this computer.
        ensure!(!cfg!(test), "not asked in tests");
        let mut curl = Command::new("curl");
        curl.args(["--silent", "--fail", "--max-filesize", "1000000", "--noproxy", "*", "--max-time", &seconds.to_string()]);
        if let Some(text) = text {
            curl.args(["--data-raw", &text]);
        }
        let out =
            curl.arg(format!("{address}{path}")).stdin(Stdio::null()).output().context("curl is needed to ask for models")?;
        ensure!(out.status.success(), "{} does not answer at {address}", self.name);
        Ok(out.stdout)
    }

    /// Loads a model and says how many tokens it can look at. Only Ollama tells, and it cuts off what is more without a word.
    pub fn context(&self, model: &str) -> Option<u64> {
        if self.id != "ollama" {
            return None;
        }
        self.ask("/api/generate", Some(serde_json::json!({ "model": model }).to_string()), 180).ok()?;
        context_in(&self.ask("/api/ps", None, 5).ok()?, model)
    }
}

fn context_in(answer: &[u8], model: &str) -> Option<u64> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let same = |name: &str| name == model || name.strip_suffix(":latest") == Some(model);
    let loaded = answer.get("models")?.as_array()?.iter().find(|m| m.get("name").and_then(|n| n.as_str()).is_some_and(same))?;
    loaded.get("context_length")?.as_u64().filter(|n| *n > 0)
}

/// `OLLAMA_HOST` as Ollama itself reads it: with or without a scheme and port, and possibly an address only for listening.
fn ollama_address(host: &str) -> String {
    let host = host.trim().trim_end_matches('/');
    let (scheme, rest) = host.split_once("://").unwrap_or(("http", host));
    let (name, port) = match rest.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => (name, port),
        _ => (rest, if host.contains("://") { if scheme == "https" { "443" } else { "80" } } else { "11434" }),
    };
    let name = if matches!(name, "" | "0.0.0.0" | "[::]") { "127.0.0.1" } else { name };
    format!("{scheme}://{name}:{port}")
}

fn models_in(answer: &[u8]) -> Result<Vec<String>> {
    let answer: serde_json::Value = serde_json::from_slice(answer).context("it gave an answer that makes no sense")?;
    let list = answer.get("data").and_then(|d| d.as_array()).into_iter().flatten();
    let names = list.filter_map(|m| m.get("id")?.as_str()).filter(|n| is_model(n) && !n.contains("embed"));
    Ok(names.map(String::from).collect())
}

/// The models that exo runs now. Each stands in the parts that its computers have of it, at a depth that differs by how it is split.
fn started_in(answer: &[u8]) -> Vec<String> {
    fn look(value: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
        match value {
            serde_json::Value::Object(all) => {
                found.extend(all.get("modelId").and_then(|m| m.as_str()).filter(|m| is_model(m)).map(String::from));
                all.values().for_each(|v| look(v, found));
            }
            serde_json::Value::Array(all) => all.iter().for_each(|v| look(v, found)),
            _ => {}
        }
    }
    let mut found = std::collections::BTreeSet::new();
    look(&serde_json::from_slice(answer).unwrap_or_default(), &mut found);
    found.into_iter().collect()
}

/// How many computers exo runs on, and their memory together.
fn pooled(answer: &[u8]) -> Option<(usize, u64)> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let all = answer.as_object()?;
    Some((all.len(), all.values().filter_map(|n| n["ramTotal"]["inBytes"].as_u64()).sum()))
}

/// The computers that exo has joined, with their memory and the models it runs, or an error when it does not answer here.
pub fn pool() -> Result<((usize, u64), Vec<String>)> {
    let exo = find("exo").context("exo is not known")?;
    let nodes = pooled(&exo.ask("/state/nodeMemory", None, 2)?).context("exo gave an answer that makes no sense")?;
    Ok((nodes, exo.models()?))
}

fn is_model(name: &str) -> bool {
    let fine = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'@' | b'-');
    (1..=120).contains(&name.len()) && name.bytes().all(fine) && !name.starts_with('-')
}

/// One account of one agent, or one model on this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Login {
    pub provider: &'static Provider,
    /// Empty for the usual one. For models on this computer, the name of the model.
    pub account: String,
}

pub fn parse(text: &str) -> Result<Login> {
    let slug = "an account name can use a-z, 0-9, - and _, up to 32 characters";
    let (provider, account) = match text.split_once('/') {
        Some((id, account)) => {
            let known = || ALL.iter().map(|p| p.id).collect::<Vec<_>>().join(", ");
            (find(id).with_context(|| format!("there is no {id}; Kinwire knows {}", known()))?, account)
        }
        None => match find(text) {
            Some(provider) => (provider, ""),
            None => (&ALL[0], text),
        },
    };
    let account = if account == "usual" { "" } else { account };
    match provider.kind {
        _ if account.is_empty() => {}
        Kind::Claude => {
            ensure!(guard::is_slug(account), "{slug}");
            ensure!(find(account).is_none(), "{account} is the name of another agent, so a Claude account cannot be called that");
        }
        Kind::Folder { .. } => ensure!(guard::is_slug(account), "{slug}"),
        Kind::Single => bail!("{} has one account at a time; change it there with /logout", provider.name),
        Kind::Local { .. } => ensure!(is_model(account), "{account} is not the name of a model"),
    }
    Ok(Login { provider, account: account.into() })
}

impl Login {
    /// As it is stored, and the same for every way to write it.
    pub fn key(&self) -> String {
        match (self.provider.is_claude(), self.account.is_empty()) {
            (true, _) => self.account.clone(),
            (_, true) => self.provider.id.into(),
            _ => format!("{}/{}", self.provider.id, self.account),
        }
    }

    /// To name it, also where the usual Claude account is meant.
    pub fn handle(&self) -> String {
        let key = self.key();
        if key.is_empty() { self.provider.id.into() } else { key }
    }

    /// For a list, with the icon in front.
    pub fn label(&self) -> String {
        format!("{} {}", self.provider.icon, self.name())
    }

    pub fn name(&self) -> String {
        match self.account.is_empty() {
            true => self.provider.name.into(),
            false => format!("{}, {}", self.provider.name, self.account),
        }
    }

    /// In a sentence.
    pub fn said(&self) -> String {
        match (&self.provider.kind, self.account.is_empty()) {
            (Kind::Claude, true) => "the usual Claude account".into(),
            (Kind::Claude, _) => format!("the Claude account “{}”", self.account),
            (Kind::Local { .. }, false) => format!("{} on {}", self.account, self.provider.name),
            (_, true) => self.provider.name.into(),
            _ => format!("the {} account “{}”", self.provider.name, self.account),
        }
    }

    /// Where the agent keeps the settings of this login.
    pub fn folder(&self) -> Result<PathBuf> {
        let home = std::env::home_dir().context("no home directory")?;
        match self.provider.kind {
            Kind::Folder { folder, .. } if !self.account.is_empty() => Ok(home.join(format!("{folder}-{}", self.account))),
            Kind::Folder { var, folder } => {
                Ok(std::env::var_os(var).filter(|v| !v.is_empty()).map_or(home.join(folder), PathBuf::from))
            }
            Kind::Single => Ok(home.join(".gemini/config")),
            Kind::Claude => claude::login_folder(&self.account),
            Kind::Local { .. } => claude::usual_folder(),
        }
    }

    /// Whether it can take over without anyone setting it up first.
    pub fn ready(&self) -> bool {
        let set_up = match self.provider.kind {
            Kind::Local { .. } => !self.account.is_empty(),
            _ => self.folder().is_ok_and(|f| f.is_dir()),
        };
        set_up && self.provider.path().is_some()
    }
}

/// The name of a stored login, also where it can no longer be read.
pub fn label(key: &str) -> String {
    parse(key).map_or_else(|_| key.into(), |l| l.label())
}

pub fn said(key: &str) -> String {
    parse(key).map_or_else(|_| format!("“{key}”"), |l| l.said())
}

/// The login of the session that runs this, for agents that say so in their environment.
pub fn login_here(provider: &'static Provider) -> String {
    let account = match provider.kind {
        Kind::Claude => {
            let set = std::env::var(LOGIN).ok().filter(|_| std::env::var_os("ANTHROPIC_BASE_URL").is_some());
            return set.filter(|l| parse(l).is_ok_and(|l| l.provider.is_local())).unwrap_or_else(claude::account_here);
        }
        Kind::Folder { var, folder } => {
            let set = std::env::var_os(var).map(PathBuf::from);
            let name = set.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
            name.and_then(|n| n.strip_prefix(&format!("{folder}-")).map(String::from)).unwrap_or_default()
        }
        _ => String::new(),
    };
    Login { provider, account }.key()
}

/// The agent a login belongs to, as other computers are told.
pub fn program_of(key: &str) -> String {
    parse(key).map(|l| l.provider.id.to_string()).unwrap_or_default()
}

fn process(pid: i32) -> Option<(i32, String)> {
    let out = Command::new("ps").args(["-o", "ppid=,comm=", "-p", &pid.to_string()]).stdin(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (parent, name) = text.trim().split_once(char::is_whitespace)?;
    Some((parent.parse().ok()?, name.trim().to_string()))
}

/// Which agent a program with this name is. Codex names its own after the system, such as `codex-aarch64-apple-darwin`.
fn agent_named(command: &str) -> Option<&'static Provider> {
    let name = command.rsplit('/').next().unwrap_or_default().trim_start_matches('-');
    if command.contains("/claude/versions/") {
        return find("claude");
    }
    ALL.iter().filter(|p| !p.is_local()).find(|p| {
        let rest = name.strip_prefix(p.program);
        rest.is_some_and(|r| r.is_empty() || (p.id == "codex" && r.starts_with('-')))
    })
}

/// The agent in a terminal that started this program, directly or through a shell, and its process. A desktop app has many
/// sessions in one process, which cannot be told apart by it, so those are none.
pub fn started_by() -> Option<(&'static Provider, i32)> {
    let claude: Option<i32> = std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok());
    let mut pid = rustix::process::getppid()?.as_raw_nonzero().get();
    for _ in 0..12 {
        if pid <= 1 {
            return None;
        }
        if claude == Some(pid) {
            return Some((&ALL[0], pid));
        }
        let (parent, name) = process(pid)?;
        if let Some(provider) = agent_named(&name) {
            let out = Command::new("ps").args(["-o", "args=", "-p", &pid.to_string()]).stdin(Stdio::null()).output().ok()?;
            let serves = String::from_utf8_lossy(&out.stdout).split_whitespace().any(|a| a == "app-server");
            // One that the window of Kinwire runs has only a single session. A script can be in between.
            let mut above = Some(parent);
            let ours = (0..3).any(|_| {
                let next = above.and_then(process);
                above = next.as_ref().map(|(parent, _)| *parent);
                next.is_some_and(|(_, name)| name.rsplit('/').next() == Some("kinwire"))
            });
            let serves = serves && !ours;
            return (!serves).then_some((provider, pid));
        }
        pid = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn what_exo_runs_is_found_however_it_is_split() {
        let part = |model: &str| serde_json::json!({ "shardAssignments": { "modelId": model, "nodeToRunner": { "a": "r" } } });
        let all = serde_json::json!({
            "i-1": { "MlxRingInstance": part("mlx-community/Big-4bit") },
            "i-2": { "MlxJacclInstance": part("mlx-community/Big-4bit") },
            "i-3": { "MlxRingInstance": part("--evil name") },
        });
        assert_eq!(started_in(all.to_string().as_bytes()), ["mlx-community/Big-4bit"]);
        assert!(started_in(b"{}").is_empty() && started_in(b"nonsense").is_empty());
        let memory = |n: u64| serde_json::json!({ "ramTotal": { "inBytes": n }, "ramAvailable": { "inBytes": 1 } });
        let nodes = serde_json::json!({ "a": memory(100), "b": memory(28), "c": {} });
        assert_eq!(pooled(nodes.to_string().as_bytes()), Some((3, 128)));
    }

    #[test]
    fn a_login_has_one_way_to_be_stored() {
        for (text, key, name) in [
            ("", "", "Claude Code"),
            ("claude", "", "Claude Code"),
            ("work", "work", "Claude Code, work"),
            ("claude/work", "work", "Claude Code, work"),
            ("codex", "codex", "Codex"),
            ("codex/usual", "codex", "Codex"),
            ("codex/work", "codex/work", "Codex, work"),
            ("grok/work", "grok/work", "Grok Build, work"),
            ("antigravity", "antigravity", "Antigravity"),
            ("ollama/hf.co/a/B-GGUF:Q8_0", "ollama/hf.co/a/B-GGUF:Q8_0", "Ollama, hf.co/a/B-GGUF:Q8_0"),
        ] {
            let login = parse(text).unwrap();
            assert_eq!((login.key().as_str(), login.name().as_str()), (key, name));
            assert_eq!(parse(&login.key()).unwrap(), login);
        }
        for bad in ["../x", "codex/../x", "gpt/work", "antigravity/work", "claude/codex", "ollama/a b", "ollama/--x", "Work"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_agent_has_an_icon_of_its_own_and_of_one_cell() {
        let mut seen = std::collections::HashSet::new();
        for p in &ALL {
            assert_eq!(p.icon.width(), 1, "{}", p.id);
            assert!(seen.insert(p.icon) && guard::is_slug(p.id));
        }
    }

    #[test]
    fn programs_are_known_by_their_names() {
        let id = |name: &str| agent_named(name).map(|p| p.id);
        assert_eq!(id("/opt/homebrew/bin/codex"), Some("codex"));
        assert_eq!(id("codex-aarch64-apple-darwin"), Some("codex"));
        assert_eq!(id("/Users/a/.local/bin/agy"), Some("antigravity"));
        assert_eq!(id("/Users/a/.local/share/claude/versions/2.1.352"), Some("claude"));
        assert_eq!(id("grok"), Some("grok"));
        for other in ["-zsh", "node", "grokking", "/Applications/Antigravity.app/Contents/MacOS/Electron"] {
            assert_eq!(id(other), None);
        }
    }

    #[test]
    fn ollama_is_found_where_it_was_told_to_listen() {
        for (host, address) in [
            ("0.0.0.0", "http://127.0.0.1:11434"),
            ("0.0.0.0:9000", "http://127.0.0.1:9000"),
            ("gpu.lan:11434", "http://gpu.lan:11434"),
            ("https://ollama.example/", "https://ollama.example:443"),
            (":8000", "http://127.0.0.1:8000"),
        ] {
            assert_eq!(ollama_address(host), address);
        }
        let list = br#"{"data":[{"id":"qwen3:8b"},{"id":"nomic-embed-text"},{"id":"bad name"},{"id":"--x"}]}"#;
        assert_eq!(models_in(list).unwrap(), ["qwen3:8b"]);
        let loaded = br#"{"models":[{"name":"a:1b","context_length":9},{"name":"gemma4:latest","context_length":4096}]}"#;
        assert_eq!((context_in(loaded, "gemma4"), context_in(loaded, "qwen3:8b")), (Some(4096), None));
    }
}
