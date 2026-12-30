//! Claude Code's own settings on this computer. Only what a person switches in Kinwire is ever written.

use crate::home::Home;
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const REMOTE: &str = "remoteControlAtStartup";
const LINE: &str = "statusLine";
const OURS: &str = "kinwire statusline";

/// What showing the limits of the plan means, said before anyone agrees to it.
pub const LIMITS_MEAN: &str = "Only the status line of Claude Code is told how much of your plan is used. So Kinwire becomes the \
    status line of Claude Code on this computer. One you have already goes on being shown, and comes back when you turn this off. \
    Turn it off before you remove Kinwire.";

/// What turning Remote Control on means, said before anyone agrees to it.
pub const REMOTE_MEANS: &str = "Every new Claude Code session on this computer then connects to Remote Control, also outside of Kinwire. \
    You can follow and steer it from claude.ai/code and the Claude app, and so can anyone signed in to your Claude account. \
    Sessions that are open already stay as they are; type /remote-control there.";

/// The name of a login, from the folder it is kept in: `~/.claude-work` is `work`. The usual one has none.
pub fn account_of(folder: Option<&Path>) -> String {
    let Some(name) = folder.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()) else { return String::new() };
    if name == ".claude" {
        return String::new();
    }
    name.strip_prefix(".claude-").map(String::from).unwrap_or(name)
}

/// The account that this program was started with, as Claude Code passes it on to what it runs.
pub fn account_here() -> String {
    account_of(std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).as_deref().map(Path::new))
}

/// Claude Code keeps every login in a folder of its own, by the name its documentation proposes.
pub fn account_folder(name: &str) -> Result<PathBuf> {
    ensure!(crate::guard::is_slug(name), "an account name can use a-z, 0-9, - and _, up to 32 characters");
    Ok(std::env::home_dir().context("no home directory")?.join(format!(".claude-{name}")))
}

/// The accounts there are folders for.
pub fn accounts() -> Vec<String> {
    let Some(home) = std::env::home_dir() else { return Vec::new() };
    let folders = fs::read_dir(home).into_iter().flatten().flatten().filter(|e| e.path().is_dir());
    let names = folders.filter_map(|e| e.file_name().to_str()?.strip_prefix(".claude-").map(String::from));
    let mut names: Vec<String> = names.filter(|n| crate::guard::is_slug(n)).collect();
    names.sort();
    names
}

/// The folder of the usual login.
pub fn usual_folder() -> Result<PathBuf> {
    Ok(std::env::home_dir().context("no home directory")?.join(".claude"))
}

/// The folder of a login: empty for the usual one, otherwise the slug.
pub fn login_folder(login: &str) -> Result<PathBuf> {
    if login.is_empty() { usual_folder() } else { account_folder(login) }
}

/// Whether that login has a folder on this computer.
pub fn login_here(login: &str) -> bool {
    login_folder(login).ok().is_some_and(|folder| folder.is_dir())
}

/// The usual login and every named one that has a folder here.
pub fn logins() -> Vec<String> {
    let mut names = Vec::new();
    if login_here("") {
        names.push(String::new());
    }
    // The name of another agent means that agent, not an account of Claude.
    names.extend(accounts().into_iter().filter(|n| crate::providers::find(n).is_none()));
    names
}

/// Whether Kinwire's plugin is installed for the login in this folder.
pub fn has_plugin(folder: &Path) -> bool {
    let list = read(&folder.join("plugins/installed_plugins.json")).unwrap_or_default();
    list.get("plugins").and_then(Value::as_object).is_some_and(|p| p.keys().any(|k| k.starts_with("kinwire@")))
}

pub fn settings_file() -> Result<PathBuf> {
    let folder = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir().context("no home directory")?.join(".claude"),
    };
    Ok(folder.join("settings.json"))
}

pub(crate) fn read(file: &Path) -> Result<Map<String, Value>> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    serde_json::from_str(&text).with_context(|| format!("{} is not valid, so it was left alone", file.display()))
}

/// Whether new sessions connect to Remote Control by themselves. `None` where that is left to Claude Code.
pub fn remote(file: &Path) -> Result<Option<bool>> {
    Ok(read(file)?.get(REMOTE).and_then(Value::as_bool))
}

/// Changes this one setting and keeps everything else, in its order.
pub fn set_remote(file: &Path, on: bool) -> Result<()> {
    change(file, REMOTE, Some(on.into()))
}

fn change(file: &Path, key: &str, value: Option<Value>) -> Result<()> {
    let mut all = read(file)?;
    if all.get(key) == value.as_ref() {
        return Ok(());
    }
    match value.clone() {
        Some(value) => drop(all.insert(key.into(), value)),
        None => drop(all.shift_remove(key)),
    }
    // A link stays a link: what it points to is replaced.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    write(&file, &all)?;
    ensure!(read(&file)?.get(key) == value.as_ref(), "the setting did not stay; see {}", file.display());
    Ok(())
}

pub(crate) fn write(file: &Path, all: &Map<String, Value>) -> Result<()> {
    let folder = file.parent().context("that file is in no folder")?;
    fs::create_dir_all(folder)?;
    let mode = fs::metadata(file).map_or(0o600, |m| m.permissions().mode() & 0o777);
    let fresh = folder.join(format!(".settings.json.kinwire-{}", std::process::id()));
    let written = (|| {
        let mut out = fs::OpenOptions::new().create_new(true).write(true).mode(mode).open(&fresh)?;
        out.write_all((serde_json::to_string_pretty(all)? + "\n").as_bytes())?;
        out.sync_all()?;
        fs::rename(&fresh, file)?;
        anyhow::Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    written.with_context(|| format!("cannot change {}", file.display()))
}

fn command(line: Option<&Value>) -> Option<&str> {
    line?.get("command")?.as_str()
}

/// Whether Claude Code tells Kinwire about the limits of the plan.
pub fn limits(file: &Path) -> Result<bool> {
    Ok(command(read(file)?.get(LINE)) == Some(OURS))
}

/// Puts Kinwire in the place of the status line, or takes it out again. The one from before is kept in `before`, goes on being
/// shown, and comes back in the end.
pub fn set_limits(file: &Path, before: &Path, on: bool) -> Result<()> {
    let line = read(file)?.get(LINE).cloned();
    let ours = command(line.as_ref()) == Some(OURS);
    match (on, ours) {
        (true, false) => {
            let mut kept = Map::new();
            kept.extend(line.clone().map(|line| (LINE.to_string(), line)));
            write(before, &kept)?;
            let mut new = line.and_then(|l| l.as_object().cloned()).unwrap_or_default();
            new.insert("type".into(), "command".into());
            new.insert("command".into(), OURS.into());
            change(file, LINE, Some(new.into()))
        }
        (false, true) => {
            change(file, LINE, read(before)?.remove(LINE))?;
            let _ = fs::remove_file(before);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// For all accounts at once. One that has never been opened follows when it is.
pub fn set_limits_everywhere(home: &Home, on: bool) -> Result<()> {
    set_limits(&settings_file()?, &home.status_line(&account_here()), on)?;
    for account in accounts() {
        let file = account_folder(&account)?.join("settings.json");
        if !on || file.exists() {
            set_limits(&file, &home.status_line(&account), on)?;
        }
    }
    Ok(())
}

/// The command of the status line from before.
pub fn line_before(before: &Path) -> Option<String> {
    command(read(before).ok()?.get(LINE)).filter(|c| *c != OURS).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_one_setting_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("claude/settings.json");
        assert_eq!(remote(&file).unwrap(), None);
        set_remote(&file, true).unwrap();
        assert_eq!(remote(&file).unwrap(), Some(true));

        fs::write(&file, "{\"z\": 1, \"hooks\": {\"b\": [], \"a\": 2.50}, \"model\": \"x\"}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        set_remote(&link, false).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let at = |what: &str| text.find(what).unwrap();
        assert!(at("\"z\"") < at("\"hooks\"") && at("\"b\"") < at("\"a\"") && at("\"model\"") < at(REMOTE), "{text}");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);

        fs::write(&file, "{ // mine\n}").unwrap();
        assert!(set_remote(&file, true).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ // mine\n}");
    }
    #[test]
    fn a_status_line_from_before_is_kept_and_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let (file, before) = (dir.path().join("settings.json"), dir.path().join("home/statusline.json"));
        let theirs = "{\n  \"statusLine\": {\n    \"type\": \"command\",\n    \"command\": \"my line\",\n    \"padding\": 2\n  },\n  \"z\": 1\n}\n";
        for text in [theirs, "{\n  \"z\": 1\n}\n"] {
            fs::write(&file, text).unwrap();
            assert!(!limits(&file).unwrap());
            for _ in 0..2 {
                set_limits(&file, &before, true).unwrap();
                assert!(limits(&file).unwrap());
                assert_eq!(line_before(&before).as_deref(), (text == theirs).then_some("my line"));
            }
            assert_eq!(fs::read_to_string(&file).unwrap().contains("\"padding\": 2"), text == theirs);
            set_limits(&file, &before, false).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
        // One that the person chose since then is not touched.
        set_limits(&file, &before, true).unwrap();
        fs::write(&file, theirs).unwrap();
        set_limits(&file, &before, false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), theirs);
    }
}
