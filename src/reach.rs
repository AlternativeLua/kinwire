//! The command `kinwire`, for those who only have the app. Agents call it by its name, so it has to be found on their PATH.

use crate::ipc::is_newer;
use anyhow::{Context, Result, bail};
use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How the command stands for an app.
#[derive(Debug, Clone, PartialEq)]
pub enum Stands {
    Fine,
    /// The app runs from where it was downloaded to, so nothing can point to it yet.
    Away,
    Missing,
    /// Another one of an earlier version is found instead.
    Older(PathBuf, String),
}

/// Whether this program is the one inside an app for a Mac.
pub fn in_bundle(exe: &Path) -> bool {
    exe.parent().is_some_and(|folder| folder.ends_with("Contents/MacOS"))
}

fn version_of(program: &Path) -> Option<String> {
    let out = Command::new(program).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8(out.stdout).ok()?.split_whitespace().nth(1)?.to_string())
}

/// What is found on this PATH. Starts another program if there is one, to ask for its version.
pub fn look(exe: &Path, path: &OsStr) -> Stands {
    if exe.starts_with("/Volumes") || exe.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Stands::Away;
    }
    let real = |p: &Path| p.canonicalize().ok();
    let own = exe.parent();
    let all = std::env::split_paths(path).filter(|folder| Some(folder.as_path()) != own).map(|folder| folder.join("kinwire"));
    let Some(found) = all.into_iter().find(|p| p.is_file()) else { return Stands::Missing };
    if real(&found) == real(exe) {
        return Stands::Fine;
    }
    match version_of(&found) {
        Some(version) if !is_newer(env!("CARGO_PKG_VERSION"), &version) => Stands::Fine,
        version => Stands::Older(found, version.unwrap_or_else(|| "unknown".into())),
    }
}

/// Folders for programs that belong to the person, in the order they are tried.
const OWN: [&str; 3] = [".local/bin", "bin", ".cargo/bin"];

/// Puts a link to the app where the command belongs, and says where that is. What was there before stays beside it.
pub fn add(exe: &Path, stands: &Stands, path: &OsStr, home: &Path, shell: &str) -> Result<String> {
    let link = match stands {
        Stands::Fine => return Ok("The command kinwire is there already".into()),
        Stands::Away => bail!("move Kinwire to the Applications folder first, and open it there"),
        Stands::Older(found, _) => found.clone(),
        Stands::Missing => {
            let on_path: Vec<PathBuf> = std::env::split_paths(path).collect();
            let known = OWN.iter().map(|f| home.join(f)).find(|f| f.is_dir() && on_path.contains(f));
            let folder = known.unwrap_or_else(|| home.join(OWN[0]));
            std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
            folder.join("kinwire")
        }
    };
    if link.symlink_metadata().is_ok() {
        let old = link.with_extension("old");
        std::fs::rename(&link, &old).with_context(|| format!("cannot replace {}", link.display()))?;
    }
    std::os::unix::fs::symlink(exe, &link).with_context(|| format!("cannot write {}", link.display()))?;
    let folder = link.parent().unwrap_or(home);
    if std::env::split_paths(path).any(|f| f == folder) {
        return Ok(format!("The command kinwire is ready, in {}", folder.display()));
    }
    Ok(match on_path_from_now_on(home, shell)? {
        Some(file) => format!("The command kinwire is ready in new terminals, as {} names its folder now", file.display()),
        None => format!("The command kinwire is in {}. Add that folder to your PATH", folder.display()),
    })
}

/// Names the first of those folders in what the shell of the person reads when it starts.
fn on_path_from_now_on(home: &Path, shell: &str) -> Result<Option<PathBuf>> {
    let (file, line) = match shell.rsplit('/').next().unwrap_or_default() {
        "zsh" => (home.join(".zshrc"), "export PATH=\"$HOME/.local/bin:$PATH\""),
        "bash" if cfg!(target_os = "macos") => (home.join(".bash_profile"), "export PATH=\"$HOME/.local/bin:$PATH\""),
        "bash" => (home.join(".bashrc"), "export PATH=\"$HOME/.local/bin:$PATH\""),
        "fish" => (home.join(".config/fish/conf.d/kinwire.fish"), "fish_add_path -g ~/.local/bin"),
        _ => return Ok(None),
    };
    let known = std::fs::read_to_string(&file).unwrap_or_default();
    if !known.lines().any(|l| l.trim() == line) {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&file)?;
        let gap = if known.is_empty() || known.ends_with('\n') { "" } else { "\n" };
        writeln!(out, "{gap}# Added by Kinwire, so that its command is found\n{line}")?;
    }
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn program(path: &Path, version: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\necho kinwire {version}\n")).unwrap();
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn an_app_brings_its_command() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let exe = home.join("Applications/Kinwire.app/Contents/MacOS/kinwire");
        program(&exe, env!("CARGO_PKG_VERSION"));
        assert!(in_bundle(&exe) && !in_bundle(&home.join("bin/kinwire")));
        // The app itself does not count, as only it knows that folder.
        let own = std::env::join_paths([exe.parent().unwrap(), Path::new("/usr/bin")]).unwrap();
        assert_eq!(look(&exe, &own), Stands::Missing);
        let said = add(&exe, &Stands::Missing, &own, &home, "/bin/zsh").unwrap();
        assert!(said.contains("new terminals"), "{said}");
        let link = home.join(".local/bin/kinwire");
        assert_eq!(link.canonicalize().unwrap(), exe);
        let zshrc = || std::fs::read_to_string(home.join(".zshrc")).unwrap();
        assert!(zshrc().contains(".local/bin"));
        let path = std::env::join_paths([link.parent().unwrap()]).unwrap();
        assert_eq!(look(&exe, &path), Stands::Fine);

        // Once more changes nothing twice.
        std::fs::remove_file(&link).unwrap();
        add(&exe, &Stands::Missing, &own, &home, "/bin/zsh").unwrap();
        assert_eq!(zshrc().matches("Added by Kinwire").count(), 1);
    }

    #[test]
    fn an_older_one_is_replaced_and_kept_and_a_newer_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let exe = home.join("Kinwire.app/Contents/MacOS/kinwire");
        program(&exe, env!("CARGO_PKG_VERSION"));
        let other = home.join(".cargo/bin/kinwire");
        program(&other, "0.1.0");
        let path = std::env::join_paths([other.parent().unwrap()]).unwrap();
        let stands = look(&exe, &path);
        assert_eq!(stands, Stands::Older(other.clone(), "0.1.0".into()));
        add(&exe, &stands, &path, &home, "/bin/zsh").unwrap();
        assert_eq!((other.canonicalize().unwrap(), look(&exe, &path)), (exe.clone(), Stands::Fine));
        assert!(other.with_extension("old").is_file() && !home.join(".zshrc").exists());
        std::fs::remove_file(&other).unwrap();
        program(&other, "99.0.0");
        assert_eq!(look(&exe, &path), Stands::Fine);
        assert_eq!(look(Path::new("/Volumes/Kinwire/Kinwire.app/Contents/MacOS/kinwire"), &path), Stands::Away);
    }
}
