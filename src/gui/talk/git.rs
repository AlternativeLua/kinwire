//! What git knows about a project, and what a person does with it here: committing, pushing and asking for a review.

use super::Change;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// More of a file is not shown, as nobody reads it here.
const MOST: u64 = 512 * 1024;

fn run(mut command: Command) -> Result<String> {
    // Whatever it asks for would be asked of nobody.
    command.env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1").stdin(Stdio::null());
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.output().with_context(|| format!("{name} is needed for this"))?;
    if !out.status.success() {
        let words = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).into_owned();
        bail!("{}", words.trim().trim_start_matches("fatal: "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn git(folder: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(folder).args(["-c", "core.quotepath=off"]).args(args);
    Ok(run(command)?.trim_end().to_string())
}

/// Everything in the project that is not committed, also what git does not know yet. Paths count from the top of it.
pub fn uncommitted(folder: &Path) -> Result<Vec<Change>> {
    let top = PathBuf::from(git(folder, &["rev-parse", "--show-toplevel"])?);
    // Before the first commit there is nothing to compare with.
    let first = git(&top, &["rev-parse", "--verify", "-q", "HEAD"]).is_err();
    let mut all = match first {
        true => Vec::new(),
        false => parse(&git(&top, &["diff", "HEAD", "--no-color", "--no-ext-diff", "--no-renames"])?),
    };
    let which: &[&str] =
        if first { &["ls-files", "-co", "--exclude-standard", "-z"] } else { &["ls-files", "-o", "--exclude-standard", "-z"] };
    for path in git(&top, which)?.split('\0').filter(|p| !p.is_empty()) {
        let file = top.join(path);
        let small = file.metadata().is_ok_and(|m| m.is_file() && m.len() <= MOST);
        let text = small.then(|| std::fs::read(&file).ok()).flatten().and_then(|bytes| String::from_utf8(bytes).ok());
        all.push(text.map_or_else(|| Change { path: path.into(), hunks: Vec::new() }, |text| Change::whole(path, &text, '+')));
    }
    Ok(all)
}

/// The files of what `git diff` writes.
fn parse(text: &str) -> Vec<Change> {
    let mut all = Vec::new();
    for part in text.split("\ndiff --git ").map(|p| p.strip_prefix("diff --git ").unwrap_or(p)).filter(|p| !p.is_empty()) {
        // Up to the first change. A line in the text can look like one of these.
        let head = part.split("\n@@ ").next().unwrap_or_default();
        let named = |start: &str| head.lines().find_map(|l| l.strip_prefix(start)).map(|p| p.trim_end_matches('\t').to_string());
        // A picture has neither, and only its first line.
        let first = || head.lines().next().and_then(|l| Some(l.split_once(" b/")?.1.to_string()));
        if let Some(path) = named("+++ b/").or_else(|| named("--- a/")).or_else(first) {
            all.push(Change::unified(&path, part));
        }
    }
    all
}

/// Files of the project by name, for whoever writes about one.
pub fn files(folder: &Path) -> Vec<String> {
    let list = git(folder, &["ls-files", "-co", "--exclude-standard", "-z"]).unwrap_or_default();
    list.split('\0').filter(|p| !p.is_empty()).take(50_000).map(String::from).collect()
}

/// The top of the project, for paths that count from there.
pub fn top(folder: &Path) -> Option<PathBuf> {
    git(folder, &["rev-parse", "--show-toplevel"]).ok().map(PathBuf::from)
}

/// What the person wants done.
#[derive(Debug, Clone, Default)]
pub struct Commit {
    pub folder: PathBuf,
    /// From the top of the project. Everything else stays as it is.
    pub files: Vec<String>,
    pub message: String,
    /// The commit is there from before, and only the rest is still to do.
    pub made: bool,
    pub push: bool,
    /// Also asks for a review of it, on GitHub.
    pub review: bool,
    /// Where programs are, if that is not known here.
    pub path: Option<String>,
}

/// How far it came, and where the review is.
#[derive(Debug, Default)]
pub struct Done {
    pub words: String,
    pub link: Option<String>,
    /// Why the rest did not work, while the commit is made.
    pub problem: Option<String>,
}

pub fn commit(what: &Commit) -> Result<Done> {
    ensure!(what.made || !what.files.is_empty(), "Choose at least one file");
    ensure!(!what.message.trim().is_empty(), "Say what this commit does");
    let top = PathBuf::from(git(&what.folder, &["rev-parse", "--show-toplevel"])?);
    let command = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command.current_dir(&top).args(args);
        if let Some(path) = &what.path {
            command.env("PATH", path);
        }
        command
    };
    // As they are named, and never as a pattern.
    let on = |args: &[&str]| {
        let mut command = command("git", &["--literal-pathspecs"]);
        command.args(args).arg("--").args(&what.files);
        command
    };
    if !what.made {
        run(on(&["add", "-A"]))?;
        run(on(&["commit", "-q", "-m", what.message.trim()]))?;
    }
    let name = git(&top, &["rev-parse", "--short", "HEAD"])?;
    let mut done = Done { words: format!("Committed as {name}"), ..Done::default() };
    if what.push || what.review {
        done.problem = share(what, &top, command, &mut done).err().map(|error| format!("{error:#}"));
    }
    Ok(done)
}

/// Pushes the branch, and asks for a review if that is wanted.
fn share(what: &Commit, top: &Path, command: impl Fn(&str, &[&str]) -> Command, done: &mut Done) -> Result<()> {
    let branch = git(top, &["branch", "--show-current"])?;
    ensure!(!branch.is_empty(), "{}, but not pushed: this is on no branch", done.words);
    run(command("git", &["push", "-u", "origin", &branch])).with_context(|| format!("{}, but not pushed", done.words))?;
    done.words = format!("{} and pushed", done.words);
    if what.review {
        let (title, body) = what.message.trim().split_once('\n').unwrap_or((what.message.trim(), ""));
        let args = ["pr", "create", "--head", &branch, "--title", title, "--body", body.trim()];
        let said = run(command("gh", &args)).with_context(|| format!("{}, but without a pull request", done.words))?;
        done.link = said.lines().rev().map(str::trim).find(|l| l.starts_with("https://")).map(String::from);
        done.words = format!("{}. The pull request is open", done.words);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("work");
        fs::create_dir(&folder).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "a"], &["config", "user.email", "a@b"]] {
            git(&folder, args).unwrap();
        }
        (dir, folder)
    }

    #[test]
    fn everything_that_is_not_committed_is_shown() {
        let (_dir, folder) = project();
        fs::write(folder.join("a.txt"), "one\ntwo\n").unwrap();
        assert_eq!(uncommitted(&folder).unwrap()[0].count(), (2, 0));
        let files = vec!["a.txt".into()];
        commit(&Commit { folder: folder.clone(), files, message: "First".into(), ..Commit::default() }).unwrap();
        assert!(uncommitted(&folder).unwrap().is_empty());
        // A line that looks like the head of another file, a name with a space, and a picture.
        fs::write(folder.join("a.txt"), "one\n++ b/x\n-- a/y\n").unwrap();
        fs::write(folder.join("ä b.txt"), "new\n").unwrap();
        fs::write(folder.join("p.png"), [0xff, 0xd8, 0]).unwrap();
        let all = uncommitted(&folder).unwrap();
        let seen: Vec<_> = all.iter().map(|c| (c.path.as_str(), c.count())).collect();
        assert_eq!(seen, [("a.txt", (2, 1)), ("p.png", (0, 0)), ("ä b.txt", (1, 0))]);
        fs::remove_file(folder.join("a.txt")).unwrap();
        assert_eq!(uncommitted(&folder).unwrap()[0].count(), (0, 2));
    }

    #[test]
    fn only_what_was_chosen_is_committed_and_then_pushed() {
        let (dir, folder) = project();
        git(dir.path(), &["init", "-q", "--bare", "far.git"]).unwrap();
        git(&folder, &["remote", "add", "origin", dir.path().join("far.git").to_str().unwrap()]).unwrap();
        for name in ["a.txt", "b.txt", "*"] {
            fs::write(folder.join(name), "x\n").unwrap();
        }
        let what =
            Commit { folder: folder.clone(), files: vec!["*".into()], message: "One".into(), push: true, ..Commit::default() };
        let done = commit(&what).unwrap();
        assert!(done.words.ends_with("and pushed"), "{}", done.words);
        // The star is a file here, and not all of them.
        let left: Vec<_> = uncommitted(&folder).unwrap().into_iter().map(|c| c.path).collect();
        assert_eq!(left, ["a.txt", "b.txt"]);
        assert_eq!(git(&dir.path().join("far.git"), &["log", "--format=%s", "main"]).unwrap(), "One");
        // What went well is said, also when the rest did not.
        git(&folder, &["remote", "set-url", "origin", "/no/such/place"]).unwrap();
        let done = commit(&Commit { files: vec!["a.txt".into()], ..what.clone() }).unwrap();
        let problem = done.problem.unwrap();
        assert!(problem.starts_with("Committed as") && problem.contains("but not pushed"), "{problem}");
        // Trying again only pushes.
        git(&folder, &["remote", "set-url", "origin", dir.path().join("far.git").to_str().unwrap()]).unwrap();
        let done = commit(&Commit { made: true, ..what.clone() }).unwrap();
        assert!(done.problem.is_none() && done.words.ends_with("and pushed"));
        assert_eq!(git(&dir.path().join("far.git"), &["rev-list", "--count", "main"]).unwrap(), "2");
        assert!(commit(&Commit { files: vec![], ..what }).is_err());
        assert_eq!(files(&folder).len(), 3);
    }
}
