mod common;
use common::*;
use iroh::SecretKey;
use kinwire::home::Home;
use kinwire::ipc;
use kinwire::node::{Caller, Opening};
use kinwire::store::Store;
use kinwire::usage::{Limits, Line};
use kinwire::wire::{Answer, Envelope, Frame, Invite, MAIN, PAIR, PairRequest, new_id, random};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;

async fn connected() -> (Computer, Computer, Window, Window) {
    let (a, b) = friends().await;
    let (ann, ben) = (a.open("game"), b.open("game"));
    until("connected", || !a.sees(&ann).is_empty() && !b.sees(&ben).is_empty()).await;
    (a, b, ann, ben)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_waits_until_the_session_can_take_it() {
    let a = Computer::new("mac", "Ann").await;
    a.room("game");
    let (one, two) = (a.open("game"), a.open("game"));
    let file = one.caller.cwd.join("x.rs");
    a.node.before_edit(&one.caller, file.to_str().unwrap()).await.unwrap();
    assert_eq!(a.node.before_edit(&two.caller, file.to_str().unwrap()).await.unwrap().blocked.len(), 1);

    // The socket is there, but nobody listens on it, as when Claude Code is busy starting over.
    let socket = two.caller.socket.clone().unwrap();
    let dead = a.dir.path().join("dead.sock");
    drop(std::os::unix::net::UnixListener::bind(&dead).unwrap());
    std::fs::rename(&dead, &socket).unwrap();
    a.node.unlock_files(&one.caller, None).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let fresh = a.dir.path().join("fresh.sock");
    let listener = UnixListener::bind(&fresh).unwrap();
    std::fs::rename(&fresh, &socket).unwrap();
    let (stream, _) =
        tokio::time::timeout(Duration::from_secs(15), listener.accept()).await.expect("the notice was lost").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).await.unwrap();
    assert!(line.contains("Free now: x.rs"), "{line}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_right_after_a_restart_still_meets_the_others_locks() {
    let (a, mut b, ann, ben) = connected().await;
    let file = |w: &Window| w.caller.cwd.join("x.rs").to_str().unwrap().to_string();
    assert_eq!(a.node.before_edit(&ann.caller, &file(&ann)).await.unwrap().locked, ["x.rs"]);
    for _ in 0..3 {
        b.restart().await;
        let taken = b.node.before_edit(&ben.caller, &file(&ben)).await.unwrap();
        assert!(taken.locked.is_empty() && taken.blocked.len() == 1, "{taken:?}");
    }
}

fn count(computer: &Computer) -> rusqlite::Connection {
    rusqlite::Connection::open(computer.dir.path().join("home/kinwire.db")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_can_go_on_for_as_long_as_they_like() {
    let (a, b, mut ann, mut ben) = connected().await;
    // As left behind by a version that stopped after 40 messages.
    for round in 0..3 {
        a.say(&ann, "game@arch", "ping").await.unwrap();
        ben.next().await;
        b.say(&ben, "game@mac", "pong").await.unwrap();
        ann.next().await;
        for c in [&a, &b] {
            count(c).execute("UPDATE mail SET hop = ?1", [40 + round]).unwrap();
        }
    }
    b.say(&ben, "#game", "all").await.unwrap();
    ann.next().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_computer_is_never_told_to_stop() {
    let a = Computer::new("mac", "Ann").await;
    a.room("game");
    let mut ann = a.open("game");
    let key = SecretKey::from_bytes(&random());
    let invite = a.node.invite(false, vec!["game".into()], 5).await.unwrap();
    let (_end, conn) = raw(PAIR, &key, invite.addr.clone()).await.unwrap();
    let request = PairRequest {
        secret: invite.secret,
        device: "eve".into(),
        person: "Eve".into(),
        addr: iroh::EndpointAddr::new(key.public()),
    };
    ask(&conn, &postcard::to_stdvec(&request).unwrap()).await.unwrap();
    let (_e, conn) = raw(MAIN, &key, invite.addr.clone()).await.unwrap();
    stay_polite(&conn);
    for round in 0..4u32 {
        let letter = Envelope {
            id: new_id("m"),
            thread: new_id("t"),
            reply_to: None,
            hop: 39 + round,
            from: "eve".into(),
            to: Some("game".into()),
            room: Some("game".into()),
            text: "again".into(),
            sent_at: 0,
            human: false,
            urgent: false,
            fresh: false,
        };
        let answer = ask(&conn, &serde_json::to_vec(&Frame::Message(letter)).unwrap()).await.unwrap();
        assert_eq!(serde_json::from_slice::<Answer>(&answer).unwrap(), Answer::Delivered);
        ann.next().await;
        a.say(&ann, "eve@eve", "once more").await.unwrap();
        let hop: u32 = count(&a).query_row("SELECT hop FROM mail ORDER BY seq DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(hop, 0);
    }
}

#[test]
fn a_code_cannot_bring_along_what_a_terminal_would_obey() {
    let invite = Invite {
        addr: iroh::EndpointAddr::new(SecretKey::from_bytes(&[1; 32]).public()),
        secret: [0; 16],
        device: "ev\x1b[2Jil".into(),
        person: "Ann\r\n(your user)".into(),
        mine: false,
        rooms: vec!["game".into()],
        expires: i64::MAX,
    };
    let read = Invite::decode(&invite.encode().unwrap()).unwrap();
    assert!(!format!("{}{}", read.device, read.person).contains(char::is_control));
    for room in ["game\x1b[2J\x1b[H", "game with Ann? [y/N] y\nShare #x", ""] {
        let bad = Invite { rooms: vec!["game".into(), room.into()], ..invite.clone() };
        assert!(Invite::decode(&bad.encode().unwrap()).is_err());
    }
}

fn kinwire(home: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kinwire"))
        .args(args)
        .env("KINWIRE_HOME", home)
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn locks_hold_when_the_program_is_gone_unless_the_person_stopped_it() {
    let dir = tempfile::Builder::new().prefix("kw").tempdir_in("/tmp").unwrap();
    let home = Home::at(dir.path().join("home")).unwrap();
    let project = dir.path().join("game");
    std::fs::create_dir_all(&project).unwrap();
    let store = Store::open(&home.database()).unwrap();
    store.set("network", "direct").unwrap();
    store.save_room("game", &project.canonicalize().unwrap()).unwrap();
    drop(store);
    let edit = serde_json::json!({ "session_id": "s-1", "cwd": project, "tool_input": { "file_path": project.join("x.rs") } })
        .to_string();

    assert!(kinwire(home.path(), &["hook", "edit"], &edit).status.success());
    assert!(ipc::running(&home).await, "an edit starts it");
    let stop = kinwire(home.path(), &["stop"], "");
    assert!(!stop.status.success() && String::from_utf8_lossy(&stop.stderr).contains("only a person can do this"));
    assert!(ipc::running(&home).await);

    // What Claude Code's hooks say becomes the status, and nothing of what the tool was about gets into it.
    for (event, more, state, waits_for) in [
        ("asks", r#""tool_name":"Bash","tool_input":{"command":"cat ~/private"}"#, "waits", Some("its user to allow something")),
        (
            "tool",
            r#""tool_name":"Bash","tool_input":{"command":"cat ~/private"},"tool_response":{},"duration_ms":0"#,
            "works",
            None,
        ),
        ("asks", r#""tool_name":"AskUserQuestion","tool_input":{"questions":[]}"#, "waits", Some("an answer from its user")),
        ("idle", r#""message":"Claude is waiting for your input","notification_type":"idle_prompt""#, "idle", None),
        ("new-in-a-later-plugin", r#""x":1"#, "idle", None),
    ] {
        tokio::time::sleep(Duration::from_millis(3)).await;
        let input = format!(
            r#"{{"session_id":"s-1","transcript_path":"/x.jsonl","cwd":{:?},"permission_mode":"default",{more}}}"#,
            project
        );
        let out = kinwire(home.path(), &["hook", event], &input);
        assert!(out.status.success() && out.stdout.is_empty(), "{event}: {out:?}");
        let all: kinwire::node::Overview = ipc::call(&home, &ipc::Request::Overview).await.unwrap();
        let status = &all.agents[0].agent.status;
        assert_eq!((status.state.as_str(), status.waits_for.as_deref()), (state, waits_for), "{event}");
        assert!(!serde_json::to_string(&all).unwrap().contains("private\""));
    }

    // Ended some other way, it comes back with the next edit.
    ipc::stop(&home).await.unwrap();
    assert!(!ipc::running(&home).await);
    kinwire(home.path(), &["hook", "edit"], &edit);
    assert!(ipc::running(&home).await);

    // Stopped by the person, it stays off until they or a new session start it.
    ipc::stop(&home).await.unwrap();
    std::fs::write(home.stopped(), "").unwrap();
    assert!(kinwire(home.path(), &["hook", "edit"], &edit).status.success());
    assert!(!ipc::running(&home).await);
    // Nor can an agent put it on again.
    for args in [["start", ""], ["restart", ""], ["status", ""]] {
        let out = kinwire(home.path(), &args[..1], "");
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("your user has stopped kinwire"),
            "{out:?}"
        );
    }
    assert!(!ipc::running(&home).await && home.stopped().exists());
    std::fs::remove_file(home.stopped()).unwrap();
    assert!(kinwire(home.path(), &["start"], "").status.success() && ipc::running(&home).await);
    ipc::stop(&home).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_another_account_than_chosen_is_pointed_out() {
    let dir = tempfile::Builder::new().prefix("kw").tempdir_in("/tmp").unwrap();
    let home = Home::at(dir.path().join("home")).unwrap();
    let project = dir.path().join("game");
    std::fs::create_dir_all(project.join("src")).unwrap();
    let store = Store::open(&home.database()).unwrap();
    store.set("network", "direct").unwrap();
    store.save_room("game", &project.canonicalize().unwrap()).unwrap();
    drop(store);
    let start = |login: Option<&str>, source: &str| {
        let input = serde_json::json!({ "session_id": "s-1", "cwd": project.join("src"), "source": source }).to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kinwire"));
        command.args(["hook", "start"]).env("KINWIRE_HOME", home.path()).env_remove("CLAUDE_CONFIG_DIR");
        command.envs(login.map(|l| ("CLAUDE_CONFIG_DIR", dir.path().join(l))));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    assert!(start(None, "startup").starts_with("Kinwire: this session is"));
    let set = ipc::Request::ConfigureRoom { room: "game".into(), key: "account".into(), value: Some("work".into()) };
    ipc::call::<()>(&home, &set).await.unwrap();
    let said: serde_json::Value = serde_json::from_str(&start(None, "startup")).unwrap();
    assert!(said["systemMessage"].as_str().unwrap().contains("“work”"), "{said}");
    let context = said["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(context.starts_with("Kinwire: this session is") && !context.contains("account"), "{context}");
    assert!(start(None, "compact").starts_with("Kinwire: this"), "said once");
    assert!(start(Some(".claude-work"), "startup").starts_with("Kinwire: this"));
    assert!(start(Some(".claude-home"), "startup").contains("systemMessage"));
    let bad = ipc::Request::ConfigureRoom { room: "game".into(), key: "account".into(), value: Some("../x".into()) };
    assert!(ipc::call::<()>(&home, &bad).await.is_err());
    ipc::stop(&home).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_opens_a_spare_and_the_hook_does_not_false_warn() {
    let dir = tempfile::Builder::new().prefix("kw").tempdir_in("/tmp").unwrap();
    let user = dir.path().join("user");
    std::fs::create_dir_all(user.join(".claude")).unwrap();
    std::fs::create_dir_all(user.join(".claude-work")).unwrap();
    let home = Home::at(dir.path().join("home")).unwrap();
    let project = dir.path().join("game");
    std::fs::create_dir_all(project.join("src")).unwrap();
    let store = Store::open(&home.database()).unwrap();
    store.set("network", "direct").unwrap();
    store.save_room("game", &project.canonicalize().unwrap()).unwrap();
    drop(store);
    let start = |login: Option<&str>| {
        let input = serde_json::json!({ "session_id": "s-1", "cwd": project.join("src"), "source": "startup" }).to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kinwire"));
        command.args(["hook", "start"]).env("KINWIRE_HOME", home.path()).env("HOME", &user).env_remove("CLAUDE_CONFIG_DIR");
        command.envs(login.map(|l| ("CLAUDE_CONFIG_DIR", user.join(l))));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    assert!(start(None).starts_with("Kinwire: this session is"));
    let folder = project.join("src");
    let opening = || async {
        ipc::call::<Opening>(&home, &ipc::Request::AccountFor { folder: folder.clone(), model: String::new() }).await.unwrap()
    };
    ipc::call::<()>(
        &home,
        &ipc::Request::ConfigureRoom { room: "game".into(), key: "account".into(), value: Some("work".into()) },
    )
    .await
    .unwrap();
    let told = |login: &str, used: f64, resets_at: i64| {
        let caller = Caller { session: "s-1".into(), pid: None, cwd: folder.clone(), ..Caller::default() };
        let line = Line {
            session_id: "s-1".into(),
            rate_limits: Some(Limits {
                five_hour: Some(kinwire::wire::Window { used_percentage: used, resets_at }),
                seven_day: None,
                ..Limits::default()
            }),
            ..Line::default()
        };
        ipc::Request::StatusLine { caller, login: login.into(), line: Box::new(line) }
    };
    ipc::call::<()>(&home, &told("work", 100.0, 0)).await.unwrap();
    ipc::call::<()>(&home, &told("", 10.0, 0)).await.unwrap();
    assert_eq!(opening().await.login, "work", "off stays on the preferred account");

    ipc::call::<()>(&home, &ipc::Request::Configure { key: "account-switch".into(), value: "hit".into() }).await.unwrap();
    let switched = opening().await;
    assert_eq!((switched.login.as_str(), switched.why.as_deref(), switched.preferred.as_str()), ("", Some("hit"), "work"));
    let on_spare = start(None);
    assert!(on_spare.starts_with("Kinwire: this session is"), "{on_spare}");
    assert!(!on_spare.contains("systemMessage"), "{on_spare}");
    let still_full: serde_json::Value = serde_json::from_str(&start(Some(".claude-work"))).unwrap();
    assert!(still_full["systemMessage"].as_str().unwrap().contains("kinwire open"), "{still_full}");
    let context = still_full["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(context.starts_with("Kinwire: this session is") && !context.contains("account"), "{context}");

    ipc::call::<()>(&home, &ipc::Request::Configure { key: "account-switch".into(), value: "off".into() }).await.unwrap();
    ipc::call::<()>(
        &home,
        &ipc::Request::ConfigureRoom { room: "game".into(), key: "account-switch".into(), value: Some("near".into()) },
    )
    .await
    .unwrap();
    ipc::call::<()>(&home, &told("work", 90.0, 0)).await.unwrap();
    assert_eq!(opening().await.login, "", "the room can turn switching on");
    ipc::call::<()>(&home, &ipc::Request::Configure { key: "account-switch".into(), value: "hit".into() }).await.unwrap();
    ipc::call::<()>(
        &home,
        &ipc::Request::ConfigureRoom { room: "game".into(), key: "account-switch".into(), value: Some("off".into()) },
    )
    .await
    .unwrap();
    ipc::call::<()>(&home, &told("work", 100.0, 0)).await.unwrap();
    assert_eq!(opening().await.login, "work", "the room can leave switching off");

    ipc::call::<()>(&home, &ipc::Request::ConfigureRoom { room: "game".into(), key: "account-switch".into(), value: None })
        .await
        .unwrap();
    let past = (kinwire::wire::now() / 1000) - 10;
    ipc::call::<()>(&home, &told("work", 100.0, past)).await.unwrap();
    assert_eq!(opening().await.login, "work", "a window past its reset is unused");
    ipc::stop(&home).await.unwrap();
}
