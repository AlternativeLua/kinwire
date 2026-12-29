use crate::guard;
use crate::node::{Caller, Node, lock};
use crate::store::Peer;
use crate::wire::{Credit, now};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

const MARK: &str = "# Added by kinwire: names the people whose agents helped. Turn off with: kinwire coauthor off";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreditView {
    pub computer: String,
    pub person: String,
    pub credit: Credit,
    pub allowed: bool,
}

pub fn valid(credit: &Credit) -> bool {
    static EMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$").unwrap());
    guard::person(&credit.name) == credit.name && credit.email.len() <= 120 && EMAIL.is_match(&credit.email)
}

impl Node {
    pub fn my_credit(&self) -> Result<Option<Credit>> {
        let store = lock(&self.0.store);
        Ok(store.setting("credit-name")?.zip(store.setting("credit-email")?).map(|(name, email)| Credit { name, email }))
    }

    pub fn set_credit(&self, credit: Option<&Credit>) -> Result<()> {
        {
            let store = lock(&self.0.store);
            match credit {
                Some(c) => {
                    ensure!(valid(c), "that name or email address cannot be used in a commit");
                    store.set("credit-name", &c.name)?;
                    store.set("credit-email", &c.email)?;
                }
                None => {
                    store.unset("credit-name")?;
                    store.unset("credit-email")?;
                }
            }
        }
        self.presence_changed();
        Ok(())
    }

    /// A changed name or address needs a new yes, or an agreed name could be swapped for someone else's.
    pub(crate) fn heard_credit(&self, peer: &Peer, credit: Option<Credit>) -> Result<()> {
        let credit = credit.filter(|c| !peer.mine && valid(c));
        let store = lock(&self.0.store);
        let known = store.credits()?.into_iter().find(|(id, ..)| *id == peer.id.to_string()).map(|(_, c, _)| c);
        if known != credit {
            store.save_credit(peer.id, credit.as_ref(), false)?;
        }
        Ok(())
    }

    pub fn credits(&self) -> Result<Vec<CreditView>> {
        let store = lock(&self.0.store);
        let peers = store.peers()?;
        let known = store.credits()?;
        Ok(peers
            .into_iter()
            .filter_map(|p| {
                let (_, credit, allowed) = known.iter().find(|(id, ..)| *id == p.id.to_string())?.clone();
                Some(CreditView { computer: p.name, person: p.person, credit, allowed })
            })
            .collect())
    }

    /// `credit` is what the person was shown, so that a yes cannot land on something else.
    pub fn allow_credit(&self, computer: &str, credit: &Credit, allowed: bool) -> Result<CreditView> {
        let view = self
            .credits()?
            .into_iter()
            .find(|c| c.computer == computer)
            .with_context(|| format!("{computer} has not said how to be named in commits; they run: kinwire coauthor me"))?;
        ensure!(
            view.credit == *credit,
            "the name or address changed just now to {} <{}>; look again",
            view.credit.name,
            view.credit.email
        );
        let store = lock(&self.0.store);
        let peer = store.peers()?.into_iter().find(|p| p.name == computer).context("that computer is gone")?;
        store.save_credit(peer.id, Some(&view.credit), allowed)?;
        Ok(CreditView { allowed, ..view })
    }

    /// Who to name in a commit made now in the repository at `top`.
    pub fn credit_for(&self, top: &Path, caller: Option<&Caller>) -> Result<Vec<Credit>> {
        let session = caller.and_then(|c| {
            let sessions = lock(&self.0.sessions);
            let found = sessions.iter().find(|s| s.id == c.session || (c.pid.is_some() && s.pid == c.pid));
            found.map(|s| s.id.clone())
        });
        let top = top.canonicalize()?;
        let store = lock(&self.0.store);
        let rooms: Vec<String> = store
            .rooms()?
            .into_iter()
            .filter(|(_, path)| top.starts_with(path) || path.starts_with(&top))
            .map(|(name, _)| name)
            .collect();
        let peers = store.peers()?;
        let hours = store.setting("coauthor-hours")?.and_then(|h| h.parse::<i64>().ok()).unwrap_or(4);
        let chosen: Vec<String> = match store.setting("coauthor")?.as_deref() {
            Some("helped") => store.helpers(session.as_deref(), &rooms, now() - hours * 3_600_000)?,
            Some("everyone") => peers.iter().map(|p| p.id.to_string()).collect(),
            _ => return Ok(Vec::new()),
        };
        let mut credits: Vec<Credit> = Vec::new();
        for (id, credit, allowed) in store.credits()? {
            let shares = |p: &&Peer| p.id.to_string() == id && !p.mine && rooms.iter().any(|r| p.may_use(Some(r)));
            let known = credits.iter().any(|c| c.email.eq_ignore_ascii_case(&credit.email));
            if allowed && !known && chosen.contains(&id) && peers.iter().find(shares).is_some() {
                credits.push(credit);
            }
        }
        Ok(credits)
    }
}

fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(folder).args(args).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

enum Place {
    NoRepository,
    /// Something else manages this repository's hooks, so kinwire keeps out of it.
    Managed,
    Hook(PathBuf),
}

fn hook_place(folder: &Path) -> Place {
    if git(folder, &["config", "--get", "core.hooksPath"]).is_some() {
        return Place::Managed;
    }
    match git(folder, &["rev-parse", "--git-path", "hooks"]) {
        Some(hooks) => Place::Hook(folder.join(hooks).join("commit-msg")),
        None => Place::NoRepository,
    }
}

/// Adds or removes kinwire's own hook in each room's repository, and never touches one it did not write.
pub fn sync_hooks(rooms: &[(String, PathBuf)], on: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for (room, folder) in rooms {
        match sync_hook(folder, on) {
            Ok(Some(text)) => lines.push(format!("#{room}: {text}")),
            Ok(None) => {}
            Err(error) => lines.push(format!("#{room}: {error:#}")),
        }
    }
    lines
}

fn script(program: &str) -> String {
    format!("#!/bin/sh\n{MARK}\n[ -x {program} ] && {program} hook commit \"$1\"\nexit 0\n")
}

/// Exactly what kinwire wrote, perhaps from another place. With one more line in it, it belongs to the user.
fn is_ours(text: &str) -> bool {
    let program = text.lines().nth(2).and_then(|l| l.strip_prefix("[ -x ")).and_then(|l| l.split_once(" ] && ")).map(|(p, _)| p);
    program.is_some_and(|p| script(p) == text)
}

fn sync_hook(folder: &Path, on: bool) -> Result<Option<String>> {
    let program = quoted(&std::env::current_exe()?);
    let by_hand = format!(
        "this repository has its own commit-msg hook. To credit people here, add this line to it: {program} hook commit \"$1\""
    );
    let hook = match hook_place(folder) {
        Place::NoRepository => return Ok(on.then(|| "not a git repository, so there are no commits to add names to".into())),
        Place::Managed => return Ok(on.then_some(by_hand)),
        Place::Hook(hook) => hook,
    };
    let current = std::fs::read_to_string(&hook).ok();
    let ours = current.as_deref().is_some_and(is_ours);
    let calls = current.as_ref().is_some_and(|text| text.contains("hook commit \"$1\""));
    if !on {
        if ours {
            std::fs::remove_file(&hook)?;
            return Ok(Some("removed the commit hook".into()));
        }
        // Without a setting that names people, the line does nothing, so it can stay until they remove it.
        return Ok(calls.then(|| {
            format!(
                "your own commit-msg hook also calls kinwire; that line does nothing now, and you can remove it from {}",
                hook.display()
            )
        }));
    }
    if !ours && calls {
        return Ok(None);
    }
    if !ours && std::fs::symlink_metadata(&hook).is_ok() {
        return Ok(Some(by_hand));
    }
    let script = script(&program);
    if current.as_deref() == Some(script.as_str()) {
        return Ok(None);
    }
    std::fs::create_dir_all(hook.parent().context("no hooks folder")?)?;
    let mut file = std::fs::OpenOptions::new().create(true).truncate(true).write(true).mode(0o755).open(&hook)?;
    file.write_all(script.as_bytes())?;
    file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    let top = git(folder, &["rev-parse", "--show-toplevel"]).unwrap_or_else(|| folder.display().to_string());
    Ok(Some(format!("commits in {top} can now name co-authors")))
}

/// The repository a commit is being made in, unless git is replaying or merging commits that exist already.
pub fn new_commit_in(folder: &Path) -> Option<PathBuf> {
    let state = PathBuf::from(git(folder, &["rev-parse", "--absolute-git-dir"])?);
    let busy = ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-merge", "rebase-apply", "sequencer"];
    if busy.iter().any(|name| state.join(name).exists()) {
        return None;
    }
    git(folder, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

pub fn add_to_message(folder: &Path, file: &Path, credits: &[Credit]) -> Result<()> {
    let text = std::fs::read_to_string(file)?;
    // Git says so when no editor was open. Then a line that starts with # is part of the message.
    let typed = std::env::var("GIT_EDITOR").is_ok_and(|editor| editor == ":");
    let written: String =
        text.lines().take_while(|l| !l.contains("------------------------ >8 ---")).map(|l| format!("{l}\n")).collect();
    let mut strip = Command::new("git")
        .arg("stripspace")
        .args((!typed).then_some("--strip-comments"))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    strip.stdin.take().context("no input")?.write_all(written.as_bytes())?;
    let written = String::from_utf8_lossy(&strip.wait_with_output()?.stdout).to_lowercase();
    // An empty message is how a person cancels a commit, so it has to stay empty.
    if written.trim().is_empty() {
        return Ok(());
    }
    // `Name <address> seconds zone`
    let ident = |who: &str| {
        let ident = git(folder, &["var", who]).unwrap_or_default().to_lowercase();
        let (person, time) = ident.rsplit_once("> ").unwrap_or_default();
        let address = person.rsplit_once('<').map(|(_, address)| address.to_string()).unwrap_or_default();
        (address, time.split(' ').next().unwrap_or_default().to_string())
    };
    let (author, time) = ident("GIT_AUTHOR_IDENT");
    let own = |key: &str| git(folder, &["config", "--get", key]).is_some_and(|address| address.to_lowercase() == author);
    let someone_else = author != ident("GIT_COMMITTER_IDENT").0 && !own("user.email") && !own("author.email");
    // An amended commit keeps its time. With the same words too, it is the same commit made again.
    let again = git(folder, &["log", "-1", "--format=%at %B"]).is_some_and(|last| {
        last.to_lowercase().split_once(' ').is_some_and(|(at, words)| at == time && words.trim() == written.trim())
    });
    if someone_else || again {
        return Ok(());
    }
    let mut command = Command::new("git");
    if typed && let Some(mark) = [";", "%", "|", "~", "^", "&"].into_iter().find(|m| !text.lines().any(|l| l.starts_with(m))) {
        command.args(["-c", &format!("core.commentChar={mark}")]);
    }
    command.current_dir(folder).args(["interpret-trailers", "--in-place", "--no-divider", "--if-exists", "addIfDifferent"]);
    let mut any = false;
    for credit in credits.iter().filter(|c| valid(c)) {
        let address = format!("<{}>", credit.email.to_lowercase());
        let named = written.lines().any(|l| l.starts_with("co-authored-by:") && l.contains(&address));
        if !named && author != credit.email.to_lowercase() {
            command.arg("--trailer").arg(format!("Co-authored-by: {} <{}>", credit.name, credit.email));
            any = true;
        }
    }
    if any && !command.arg(file).status()?.success() {
        bail!("git could not add the names");
    }
    Ok(())
}

/// GitHub links a commit to an account by email address. This one is made for that and keeps the real address private.
pub fn github_address(username: &str) -> Result<String> {
    let username = username.trim().trim_start_matches('@');
    ensure!(
        (1..=39).contains(&username.len()) && username.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "that is not a GitHub username"
    );
    let out = Command::new("curl")
        .args(["-sS", "--max-time", "10", "-H", "User-Agent: kinwire", "-w", "\n%{http_code}"])
        .arg(format!("https://api.github.com/users/{username}"))
        .output()
        .context("curl is needed to look up a GitHub account; or give the address yourself with --email")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", ""));
    match status {
        "200" => {}
        "404" => bail!("GitHub has no account called {username}"),
        "403" | "429" => bail!("GitHub takes no more questions from this network for now; try again in an hour, or use --email"),
        _ => bail!("could not reach GitHub: {}", String::from_utf8_lossy(&out.stderr).trim()),
    }
    #[derive(Deserialize)]
    struct Account {
        id: u64,
        login: String,
    }
    let account: Account = serde_json::from_str(body).context("GitHub gave an answer that makes no sense")?;
    Ok(format!("{}+{}@users.noreply.github.com", account.id, account.login))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_and_addresses_reach_a_commit() {
        let ok = |name: &str, email: &str| valid(&Credit { name: name.into(), email: email.into() });
        assert!(ok("Ben O'Neil", "123+ben@users.noreply.github.com"));
        assert!(!ok("Ben", "ben@x.org>\nCo-authored-by: Eve <eve@x.org"));
        assert!(!ok("Ben <a@b.co>", "ben@x.org") && !ok("Ben\nX", "ben@x.org") && !ok("Ben", "ben") && !ok("", "b@x.org"));
    }

    #[test]
    fn github_names_are_checked_before_asking() {
        assert!(github_address("a/../../x").is_err() && github_address("").is_err() && github_address("a b").is_err());
    }
}
