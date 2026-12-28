mod common;
use common::*;
use kinwire::credit;
use kinwire::net::PeerChange;
use kinwire::wire::Credit;
use std::path::Path;
use std::process::Command;

fn git(folder: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn repository(folder: &Path) {
    git(folder, &["init", "-q", "-b", "main"]);
    git(folder, &["config", "user.name", "Ann"]);
    git(folder, &["config", "user.email", "ann@example.org"]);
}

fn ben() -> Credit {
    Credit { name: "Ben".into(), email: "7+ben@users.noreply.github.com".into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_agreed_people_who_helped_are_named() {
    let (a, b) = friends().await;
    let (mut ann, ben_window) = (a.open("game"), b.open("game"));
    until("connected", || !b.sees(&ben_window).is_empty()).await;
    let top = a.folder("game");
    let named = |window: Option<&Window>| a.node.credit_for(&top, window.map(|w| &w.caller)).unwrap();
    b.node.set_credit(Some(&ben())).unwrap();
    until("ann hears how ben is named", || a.node.credits().unwrap().len() == 1).await;
    a.node.configure("coauthor", "helped").unwrap();

    b.say(&ben_window, "#game", "hello everyone").await.unwrap();
    ann.next().await;
    a.node.allow_credit("arch", &ben(), true).unwrap();
    assert!(named(Some(&ann)).is_empty(), "a greeting to all is not help");
    b.say(&ben_window, "game@mac", "the bug is in line 7").await.unwrap();
    ann.next().await;
    until("ben is named", || named(Some(&ann)) == [ben()]).await;
    assert_eq!(named(None), [ben()]);
    let other = a.open("game");
    assert!(named(Some(&other)).is_empty(), "he helped another session");
    a.node.configure("coauthor", "everyone").unwrap();
    assert_eq!(named(Some(&other)), [ben()]);
    assert!(a.node.credit_for(&a.folder("private"), None).unwrap().is_empty());

    a.node.allow_credit("arch", &ben(), false).unwrap();
    assert!(named(Some(&ann)).is_empty());
    a.node.allow_credit("arch", &ben(), true).unwrap();
    b.node.set_credit(Some(&Credit { name: "Linus".into(), ..ben() })).unwrap();
    until("the new name arrives", || a.node.credits().unwrap()[0].credit.name == "Linus").await;
    assert!(a.node.allow_credit("arch", &ben(), true).unwrap_err().to_string().contains("changed just now"));
    assert!(named(Some(&ann)).is_empty(), "a changed name needs a new yes");
    b.node.set_credit(None).unwrap();
    until("ben takes it back", || a.node.credits().unwrap().is_empty()).await;
    assert!(a.node.allow_credit("arch", &ben(), true).unwrap_err().to_string().contains("has not said"));
    a.node.change_peer("arch", PeerChange::Remove).unwrap();
    assert!(a.node.configure("coauthor", "maybe").is_err());
}

#[test]
fn names_go_into_real_messages_and_nowhere_else() {
    let dir = tempfile::tempdir().unwrap();
    repository(dir.path());
    let file = dir.path().join("MSG");
    let add = |text: &str| {
        std::fs::write(&file, text).unwrap();
        credit::add_to_message(dir.path(), &file, &[ben(), Credit { name: "Ann".into(), email: "Ann@example.org".into() }]).unwrap();
        std::fs::read_to_string(&file).unwrap()
    };
    let line = "Co-authored-by: Ben <7+ben@users.noreply.github.com>";
    assert_eq!(add("Fix it\n"), format!("Fix it\n\n{line}\n"));
    assert_eq!(add(&format!("Fix it\n\n{line}\n")), format!("Fix it\n\n{line}\n"));
    let claude = "Fix\n\nBody\n---\nmore\n\nCo-Authored-By: Claude <noreply@anthropic.com>\n";
    assert_eq!(add(claude), format!("{claude}{line}\n"));
    let empty = "\n# Please enter the commit message\n#\n# ------------------------ >8 ------------------------\ndiff --git a/x b/x\n+x\n";
    assert_eq!(add(empty), empty);
    let verbose = add(&format!("Fix{empty}"));
    assert!(verbose.starts_with(&format!("Fix\n\n{line}\n")) && verbose.contains("+x"), "{verbose}");
}

#[test]
fn settled_authors_stay_and_a_number_sign_is_no_comment() {
    let dir = tempfile::tempdir().unwrap();
    repository(dir.path());
    let program = env!("CARGO_BIN_EXE_kinwire");
    assert!(Path::new(program).exists());
    let file = dir.path().join("MSG");
    let add = |text: &str| {
        std::fs::write(&file, text).unwrap();
        credit::add_to_message(dir.path(), &file, &[ben()]).unwrap();
        std::fs::read_to_string(&file).unwrap()
    };
    git(dir.path(), &["commit", "-q", "--allow-empty", "-m", "Same words"]);
    assert_eq!(add("Same words\n"), "Same words\n", "an amended commit keeps its authors");
    assert!(add("Other words\n").contains("Ben"));
    assert_eq!(add("# only a comment\n"), "# only a comment\n");
}

#[test]
fn hooks_of_others_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        repository(&path);
        path
    };
    let (plain, own, managed) = (make("plain"), make("own"), make("managed"));
    let loose = dir.path().join("loose");
    std::fs::create_dir(&loose).unwrap();
    std::fs::create_dir_all(own.join(".git/hooks")).unwrap();
    std::fs::write(own.join(".git/hooks/commit-msg"), "#!/bin/sh\necho mine\n").unwrap();
    git(&managed, &["config", "core.hooksPath", ".husky"]);
    let rooms: Vec<_> = [&plain, &own, &managed, &loose].iter().enumerate().map(|(n, p)| (format!("r{n}"), p.to_path_buf())).collect();
    let lines = credit::sync_hooks(&rooms, true);
    assert!(lines[0].contains("can now name") && lines[1].contains("has its own") && lines[2].contains("has its own"), "{lines:?}");
    assert!(lines[3].contains("not a git repository"));
    assert!(credit::sync_hooks(&rooms[..1], true).is_empty());
    assert!(std::fs::read_to_string(plain.join(".git/hooks/commit-msg")).unwrap().contains("Added by kinwire"));
    let hook = plain.join(".git/hooks/commit-msg");
    let ours = std::fs::read_to_string(&hook).unwrap();
    let edited = ours.replace("exit 0", "./check.sh \"$1\" || exit 1\nexit 0");
    std::fs::write(&hook, &edited).unwrap();
    credit::sync_hooks(&rooms[..1], true);
    assert!(credit::sync_hooks(&rooms[..1], false)[0].contains("your own commit-msg hook"));
    assert_eq!(std::fs::read_to_string(&hook).unwrap(), edited, "a check the user added is gone");
    std::fs::write(&hook, ours.replace("'/", "'/moved/")).unwrap();
    credit::sync_hooks(&rooms, false);
    assert!(!plain.join(".git/hooks/commit-msg").exists());
    assert_eq!(std::fs::read_to_string(own.join(".git/hooks/commit-msg")).unwrap(), "#!/bin/sh\necho mine\n");
    assert!(!managed.join(".husky").exists());
}

#[test]
fn replayed_commits_are_not_new() {
    let dir = tempfile::tempdir().unwrap();
    repository(dir.path());
    let top = credit::new_commit_in(dir.path()).unwrap();
    assert_eq!(top.canonicalize().unwrap(), dir.path().canonicalize().unwrap());
    for state in ["rebase-merge", "sequencer", "MERGE_HEAD"] {
        std::fs::create_dir(dir.path().join(".git").join(state)).unwrap();
        assert!(credit::new_commit_in(dir.path()).is_none());
        std::fs::remove_dir(dir.path().join(".git").join(state)).unwrap();
    }
}
