//! Where conversations are kept: a file for each in Kinwire's own folder, which only this person can read.

use super::git::git;
use super::{Options, Thread};
use crate::gui::rooms::Kept;
use crate::home::{Home, private};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

/// What was chosen last, for the next one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Last {
    pub folder: Option<PathBuf>,
    pub options: Options,
    pub worktree: bool,
    /// What is folded in the sidebar.
    pub folded: std::collections::BTreeSet<String>,
    /// Whether the mode is one that the person chose.
    pub chose_mode: bool,
}

#[derive(Debug, Clone)]
pub struct Store(PathBuf);

impl Store {
    pub fn new(home: &Home) -> Self {
        Self::at(home.path().join("threads"))
    }

    pub fn at(folder: PathBuf) -> Self {
        Self(folder)
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.0)?;
        // Whole or not at all, also when the computer stops in the middle.
        let (fresh, file) = (self.0.join(format!(".{name}.new")), self.0.join(name));
        let mut out = private().create(true).truncate(true).write(true).open(&fresh)?;
        out.write_all(&serde_json::to_vec(value)?)?;
        out.sync_all()?;
        fs::rename(&fresh, &file).with_context(|| format!("cannot write {}", file.display()))
    }

    pub fn save(&self, thread: &Thread) -> Result<()> {
        ensure!(crate::wire::valid_id(&thread.id), "the conversation has no name");
        self.write(&format!("{}.json", thread.id), thread)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        ensure!(crate::wire::valid_id(id), "that is no conversation");
        fs::remove_file(self.0.join(format!("{id}.json"))).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e.into()),
        })
    }

    /// The newest first. One that cannot be read is left where it is.
    pub fn all(&self) -> Vec<Thread> {
        let files = fs::read_dir(&self.0).into_iter().flatten().flatten().map(|e| e.path());
        let read = |path: PathBuf| serde_json::from_slice::<Thread>(&fs::read(path).ok()?).ok();
        let mut all: Vec<Thread> = files
            .filter(|p| {
                p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("t-") && n.to_string_lossy().ends_with(".json"))
            })
            .filter_map(read)
            .collect();
        all.sort_by_key(|t| std::cmp::Reverse(t.used));
        all
    }

    /// Keeps a picture that was pasted, and says where.
    pub fn keep_picture(&self, bytes: &[u8], ending: &str) -> Result<PathBuf> {
        let folder = self.0.join("pictures");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        let path = folder.join(format!("{}.{ending}", crate::wire::new_id("p")));
        private().create_new(true).write(true).open(&path)?.write_all(bytes)?;
        Ok(path)
    }

    /// Whether this is one of those, which nobody else needs.
    pub fn is_ours(&self, path: &Path) -> bool {
        path.starts_with(self.0.join("pictures"))
    }

    pub fn last(&self) -> Last {
        fs::read(self.0.join("last.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// What was chosen for single rooms, by their names.
    pub fn rooms(&self) -> HashMap<String, Kept> {
        fs::read(self.0.join("rooms.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_rooms(&self, rooms: &HashMap<String, Kept>) -> Result<()> {
        self.write("rooms.json", rooms)
    }

    pub fn presets(&self) -> Vec<crate::gui::presets::Preset> {
        fs::read(self.0.join("presets.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_presets(&self, all: &[crate::gui::presets::Preset]) -> Result<()> {
        self.write("presets.json", &all)
    }

    pub fn servers(&self) -> Vec<crate::servers::Server> {
        let all: Vec<_> =
            fs::read(self.0.join("servers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        all.into_iter().filter(|s: &crate::servers::Server| s.check().is_ok()).collect()
    }

    pub fn set_servers(&self, all: &[crate::servers::Server]) -> Result<()> {
        self.write("servers.json", &all)
    }

    pub fn automations(&self) -> Vec<crate::gui::plan::Automation> {
        fs::read(self.0.join("automations.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_automations(&self, all: &[crate::gui::plan::Automation]) -> Result<()> {
        self.write("automations.json", &all)
    }

    /// Held for as long as it is kept. Nothing while another window has it.
    pub fn lock_automations(&self) -> Option<fs::File> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.0).ok()?;
        let file = private().create(true).truncate(false).write(true).open(self.0.join("automations.lock")).ok()?;
        file.try_lock().is_ok().then_some(file)
    }

    pub fn set_last(&self, last: &Last) -> Result<()> {
        self.write("last.json", last)
    }
}

/// The branch this folder is on, or nothing where there is no git.
pub fn branch(folder: &Path) -> Option<String> {
    let name = git(folder, &["branch", "--show-current"]).ok()?;
    if name.is_empty() { git(folder, &["rev-parse", "--short", "HEAD"]).ok() } else { Some(name) }
}

/// A place of its own for a conversation, with a new branch from where the project is now. It lies inside the project, so it
/// stays in the same room, and where Claude Code keeps its own as well.
pub fn worktree(folder: &Path, name: &str) -> Result<super::Worktree> {
    let top = PathBuf::from(git(folder, &["rev-parse", "--show-toplevel"])?);
    let path = top.join(".claude/worktrees").join(name);
    let branch = format!("kinwire/{name}");
    let exclude = PathBuf::from(git(folder, &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"])?);
    let known = fs::read_to_string(&exclude).unwrap_or_default();
    if !known.lines().any(|l| l.trim() == ".claude/worktrees/") {
        fs::create_dir_all(exclude.parent().context("git has no folder here")?)?;
        let gap = if known.is_empty() || known.ends_with('\n') { "" } else { "\n" };
        fs::write(&exclude, format!("{known}{gap}.claude/worktrees/\n"))?;
    }
    let place = path.to_str().context("the folder has a name that git does not take")?;
    git(folder, &["worktree", "add", "-b", &branch, place])?;
    // The project can be a part of the repository.
    let inside = folder.canonicalize()?.strip_prefix(top.canonicalize()?).map(Path::to_path_buf).unwrap_or_default();
    Ok(super::Worktree { path: path.join(inside), branch })
}

/// Takes it away again if nothing in it would be lost. The branch stays.
pub fn remove_worktree(tree: &super::Worktree) -> Result<()> {
    let top = git(&tree.path, &["rev-parse", "--show-toplevel"])?;
    let main = git(&tree.path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    git(Path::new(&main), &["worktree", "remove", &top]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Thread};
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn conversations_stay_and_only_for_this_person() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("threads"));
        assert!(store.all().is_empty());
        let mut thread = Thread { id: "t-abc".into(), title: "One".into(), used: 1, ..Thread::default() };
        thread.items.push(Item::Said { text: "Hello".into() });
        store.save(&thread).unwrap();
        store.save(&Thread { id: "t-def".into(), used: 2, ..Thread::default() }).unwrap();
        store.set_last(&Last { worktree: true, ..Last::default() }).unwrap();
        fs::write(dir.path().join("threads/t-bad.json"), "{").unwrap();
        let all = store.all();
        assert_eq!((all.len(), all[0].id.as_str(), &all[1]), (2, "t-def", &thread));
        assert!(store.last().worktree);
        let mode = |name: &str| fs::metadata(dir.path().join(name)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("threads"), mode("threads/t-abc.json")), (0o700, 0o600));
        store.delete("t-abc").unwrap();
        assert!(store.all().len() == 1 && store.delete("../x").is_err());
    }

    #[test]
    fn a_worktree_has_its_own_branch_and_is_not_removed_with_work_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| git(dir.path(), args).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["-c", "user.name=a", "-c", "user.email=a@b", "commit", "-q", "--allow-empty", "-m", "first"]);
        assert_eq!(branch(dir.path()).as_deref(), Some("main"));
        let tree = worktree(dir.path(), "fix-lobby").unwrap();
        assert_eq!(branch(&tree.path).as_deref(), Some("kinwire/fix-lobby"));
        assert!(tree.path.starts_with(dir.path().canonicalize().unwrap()));
        // The project itself does not see it as something new.
        assert_eq!(run(&["status", "--porcelain"]), "");
        fs::write(tree.path.join("new.txt"), "work").unwrap();
        assert!(remove_worktree(&tree).is_err() && tree.path.exists());
        fs::remove_file(tree.path.join("new.txt")).unwrap();
        remove_worktree(&tree).unwrap();
        assert!(!tree.path.exists() && branch(Path::new("/")).is_none());
    }
}
