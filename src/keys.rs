//! API keys, which are paid for by use instead of with a plan. Each belongs to an account of its own, so that no session changes
//! from one way to pay to the other by accident. The key itself is in the keychain of the system, and never in a file of Kinwire,
//! in an argument of a program or in the log.

use crate::guard;
use crate::providers::{Login, Provider};
use anyhow::{Context, Result, bail, ensure};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// In the folder of an account, to know that it has a key without asking the keychain.
const MARK: &str = ".kinwire-key";

/// Where the key of this agent goes when it starts, for those that take it so. Codex keeps its key itself.
fn variable(provider: &Provider) -> Option<&'static str> {
    match provider.id {
        "claude" => Some("ANTHROPIC_API_KEY"),
        "grok" => Some("XAI_API_KEY"),
        _ => None,
    }
}

/// Whether sessions of this agent can be paid for by use.
pub fn takes(provider: &Provider) -> bool {
    matches!(provider.id, "claude" | "codex" | "grok")
}

/// Who gives out the keys, and where.
pub fn maker(provider: &Provider) -> (&'static str, &'static str) {
    match provider.id {
        "codex" => ("OpenAI", "https://platform.openai.com/api-keys"),
        "grok" => ("xAI", "https://console.x.ai"),
        _ => ("Anthropic", "https://platform.claude.com/settings/keys"),
    }
}

/// Whether this account is paid for by use.
pub fn is_keyed(login: &Login) -> bool {
    !login.account.is_empty() && takes(login.provider) && login.folder().is_ok_and(|f| f.join(MARK).is_file())
}

/// What is typed in can be anything, and it becomes a part of a command for the keychain.
fn clean(provider: &Provider, key: &str) -> Result<String> {
    let key = key.trim();
    let (maker, start) = match provider.id {
        "claude" => ("Anthropic", "sk-ant-"),
        "codex" => ("OpenAI", "sk-"),
        _ => ("xAI", "xai-"),
    };
    ensure!(!key.is_empty(), "Paste the key first");
    ensure!(key.starts_with(start), "A key of {maker} begins with {start}");
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    ensure!((20..=400).contains(&key.len()) && key.chars().all(fine), "That is not a whole key. Copy it again");
    Ok(key.into())
}

/// Hands this to a program by its input, where nobody else on the computer can read it.
fn tell(command: &mut Command, text: &str) -> Result<std::process::Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    let pipes = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = pipes.spawn().with_context(|| format!("{name} is needed for this"))?;
    child.stdin.take().context("it takes no input")?.write_all(text.as_bytes())?;
    Ok(child.wait_with_output()?)
}

/// The keychain of a Mac. `of` is another one than the usual, for tests.
#[cfg(target_os = "macos")]
mod chain {
    use super::*;

    const SERVICE: &str = "Kinwire";

    fn security(args: &[&str], of: Option<&Path>) -> Result<std::process::Output> {
        let mut command = Command::new("/usr/bin/security");
        command.args(args).args(of).stdin(Stdio::null());
        command.output().context("the keychain did not answer")
    }

    pub fn put(name: &str, key: &str, of: Option<&Path>) -> Result<()> {
        let of_it = of.map(|p| format!(" \"{}\"", p.display())).unwrap_or_default();
        let line = format!("add-generic-password -U -s \"{SERVICE}\" -a \"{name}\" -w \"{key}\"{of_it}\n");
        tell(Command::new("/usr/bin/security").arg("-i"), &line)?;
        // Its own answer says nothing about what happened to the line.
        ensure!(get(name, of).is_ok_and(|known| known == key), "the keychain did not take it");
        Ok(())
    }

    pub fn get(name: &str, of: Option<&Path>) -> Result<String> {
        let out = security(&["find-generic-password", "-s", SERVICE, "-a", name, "-w"], of)?;
        ensure!(out.status.success(), "it is not in the keychain");
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn remove(name: &str, of: Option<&Path>) -> Result<()> {
        // One that is gone already is as good.
        security(&["delete-generic-password", "-s", SERVICE, "-a", name], of)?;
        ensure!(get(name, of).is_err(), "the keychain did not let go of it");
        Ok(())
    }
}

/// The keyring of a Linux desktop.
#[cfg(not(target_os = "macos"))]
mod chain {
    use super::*;

    const MISSING: &str = "the program secret-tool is needed to keep a key, for example from the package libsecret-tools";

    pub fn put(name: &str, key: &str, _: Option<&Path>) -> Result<()> {
        let mut command = Command::new("secret-tool");
        command.args(["store", "--label", &format!("Kinwire: {name}"), "service", "kinwire", "account", name]);
        let out = tell(&mut command, key).context(MISSING)?;
        ensure!(out.status.success(), "the keyring did not take it: {}", String::from_utf8_lossy(&out.stderr).trim());
        Ok(())
    }

    pub fn get(name: &str, _: Option<&Path>) -> Result<String> {
        let args = ["lookup", "service", "kinwire", "account", name];
        let out = Command::new("secret-tool").args(args).stdin(Stdio::null()).output().context(MISSING)?;
        let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
        ensure!(out.status.success() && !key.is_empty(), "it is not in the keyring");
        Ok(key)
    }

    pub fn remove(name: &str, _: Option<&Path>) -> Result<()> {
        Command::new("secret-tool").args(["clear", "service", "kinwire", "account", name]).status().context(MISSING)?;
        Ok(())
    }
}

fn name_of(login: &Login) -> String {
    format!("{}/{}", login.provider.id, login.account)
}

/// Makes an account that is paid for by use, or gives the one there is another key.
pub fn add(login: &Login, key: &str) -> Result<()> {
    let provider = login.provider;
    ensure!(takes(provider), "{} takes no key here", provider.name);
    ensure!(guard::is_slug(&login.account), "An account name can use a-z, 0-9, - and _, up to 32 characters");
    let key = clean(provider, key)?;
    let folder = login.folder()?;
    // An account with a plan stays one.
    ensure!(!folder.exists() || is_keyed(login), "There is already an account “{}”. Choose another name", login.account);
    let new = !folder.exists();
    let made = (|| {
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).recursive(true).create(&folder)?;
        match variable(provider) {
            Some(_) => chain::put(&name_of(login), &key, None)?,
            None => {
                let (mut agent, _) = (Command::new(provider.path().with_context(|| provider.missing())?), ());
                let out = tell(agent.args(["login", "--with-api-key"]).env("CODEX_HOME", &folder), &key)?;
                if !out.status.success() {
                    bail!("{} did not take the key: {}", provider.name, String::from_utf8_lossy(&out.stderr).trim());
                }
            }
        }
        std::fs::write(folder.join(MARK), "This account is paid for by use. Kinwire knows it by this file.\n")?;
        anyhow::Ok(())
    })();
    if made.is_err() && new {
        // Only what was just made, which has nothing of anybody in it.
        let _ = std::fs::remove_dir(&folder);
    }
    made
}

/// Forgets the key. What was said in its sessions stays.
pub fn remove(login: &Login) -> Result<()> {
    ensure!(is_keyed(login), "this account has no key");
    let folder = login.folder()?;
    match variable(login.provider) {
        Some(_) => chain::remove(&name_of(login), None)?,
        None => {
            let mut agent = Command::new(login.provider.path().with_context(|| login.provider.missing())?);
            let out = agent.arg("logout").env("CODEX_HOME", &folder).stdin(Stdio::null()).output()?;
            ensure!(out.status.success(), "{} did not forget it", login.provider.name);
        }
    }
    std::fs::remove_file(folder.join(MARK))?;
    Ok(())
}

/// Gives the key to the program that is about to start, if its account has one.
pub fn hand_over(login: &Login, agent: &mut Command) -> Result<()> {
    let Some(variable) = variable(login.provider).filter(|_| is_keyed(login)) else { return Ok(()) };
    let key = chain::get(&name_of(login), None).with_context(|| format!("The API key of {} could not be read", login.name()))?;
    // These would count more than the key, and somebody else would pay.
    for other in ["ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
        agent.env_remove(other);
    }
    agent.env(variable, key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers;

    #[test]
    fn only_a_whole_key_is_taken() {
        let provider = |id| providers::find(id).unwrap();
        let key = "sk-ant-api03-abcDEF_123-456";
        assert_eq!(clean(provider("claude"), &format!(" {key}\n")).unwrap(), key);
        for bad in
            ["", "sk-ant-", "sk-proj-abcdefghijklmnopqrstuv", "sk-ant-api03-abc\" -A \"def456", "sk-ant-api03-abc def-456-789"]
        {
            assert!(clean(provider("claude"), bad).is_err(), "{bad}");
        }
        assert!(clean(provider("codex"), "sk-proj-abcdefghijklmnopqrstuv").is_ok());
        // What is wrong is said without the key.
        let error = clean(provider("grok"), "sk-ant-api03-secret-secret").unwrap_err().to_string();
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn the_usual_account_never_gets_one() {
        let login = Login { provider: providers::find("claude").unwrap(), account: String::new() };
        assert!(!is_keyed(&login) && add(&login, "sk-ant-api03-abcDEF_123-456").is_err());
        assert!(!takes(providers::find("ollama").unwrap()) && !takes(providers::find("antigravity").unwrap()));
    }

    /// In a keychain of its own, which is never one of those that the system looks into.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_keychain_keeps_a_key_and_lets_go_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.keychain-db");
        let run = |args: &[&str]| Command::new("/usr/bin/security").args(args).arg(&file).output().unwrap();
        assert!(run(&["create-keychain", "-p", "x"]).status.success());
        assert!(run(&["unlock-keychain", "-p", "x"]).status.success());
        let of = Some(file.as_path());
        for key in ["sk-ant-first-0123456789", "sk-ant-second-0123456789"] {
            chain::put("claude/api", key, of).unwrap();
            assert_eq!(chain::get("claude/api", of).unwrap(), key);
        }
        assert!(chain::get("claude/other", of).is_err());
        chain::remove("claude/api", of).unwrap();
        assert!(chain::get("claude/api", of).is_err());
        run(&["delete-keychain"]);
    }
}
