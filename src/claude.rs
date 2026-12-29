//! Claude Code's own settings on this computer. Only what a person switches in Kinwire is ever written.

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const REMOTE: &str = "remoteControlAtStartup";

/// What turning Remote Control on means, said before anyone agrees to it.
pub const REMOTE_MEANS: &str = "Every new Claude Code session on this computer then connects to Remote Control, also outside of Kinwire. \
    You can follow and steer it from claude.ai/code and the Claude app, and so can anyone signed in to your Claude account. \
    Sessions that are open already stay as they are; type /remote-control there.";

pub fn settings_file() -> Result<PathBuf> {
    let folder = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(folder) => PathBuf::from(folder),
        None => std::env::home_dir().context("no home directory")?.join(".claude"),
    };
    Ok(folder.join("settings.json"))
}

fn read(file: &Path) -> Result<Map<String, Value>> {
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
    let mut all = read(file)?;
    if all.get(REMOTE) == Some(&Value::Bool(on)) {
        return Ok(());
    }
    all.insert(REMOTE.into(), on.into());
    // A link stays a link: what it points to is replaced.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let folder = file.parent().context("that file is in no folder")?;
    fs::create_dir_all(folder)?;
    let mode = fs::metadata(&file).map_or(0o600, |m| m.permissions().mode() & 0o777);
    let fresh = folder.join(format!(".settings.json.kinwire-{}", std::process::id()));
    let written = (|| {
        let mut out = fs::OpenOptions::new().create_new(true).write(true).mode(mode).open(&fresh)?;
        out.write_all((serde_json::to_string_pretty(&all)? + "\n").as_bytes())?;
        out.sync_all()?;
        fs::rename(&fresh, &file)?;
        anyhow::Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&fresh);
    }
    written.with_context(|| format!("cannot change {}", file.display()))?;
    ensure!(remote(&file)? == Some(on), "the setting did not stay; see {}", file.display());
    Ok(())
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
}
