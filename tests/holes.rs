mod common;
use common::*;
use iroh::SecretKey;
use kinwire::home::Home;
use kinwire::ipc;
use kinwire::store::Store;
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
async fn messages_count_whether_or_not_they_are_replies() {
    let (a, b, mut ann, mut ben) = connected().await;
    let hop =
        |c: &Computer| -> u32 { count(c).query_row("SELECT hop FROM mail ORDER BY seq DESC LIMIT 1", [], |r| r.get(0)).unwrap() };
    for round in 0..3 {
        a.say(&ann, "game@arch", "ping").await.unwrap();
        ben.next().await;
        assert_eq!((hop(&a), hop(&b)), (round * 2, round * 2));
        b.say(&ben, "game@mac", "pong").await.unwrap();
        ann.next().await;
        assert_eq!((hop(&a), hop(&b)), (round * 2 + 1, round * 2 + 1));
    }
    // Going through the room in between does not start it over.
    b.say(&ben, "#game", "all").await.unwrap();
    ann.next().await;
    a.say(&ann, "#game", "all again").await.unwrap();
    ben.next().await;
    assert_eq!(hop(&b), 6);
    // Near the end, nothing goes on without a person.
    count(&a).execute("UPDATE mail SET hop = 40 WHERE hop > 0", []).unwrap();
    count(&b).execute("UPDATE mail SET hop = 40 WHERE hop > 0", []).unwrap();
    let error = a.say(&ann, "game@arch", "on and on").await.unwrap_err();
    assert!(error.contains("without a person"), "{error}");
    assert!(b.say(&ben, "game@mac", "on and on").await.is_err());

    // Their user steps in on one side, and that is enough for both.
    a.node.person_wrote(&ann.caller).unwrap();
    assert!(a.say(&ann, "game@arch", "on we go").await.unwrap()[0].0);
    let body = ben.next().await;
    assert_eq!((hop(&a), hop(&b)), (0, 0));
    let receipts = b.node.send(&ben.caller, None, "fine".into(), Some(message_id(&body)), false).await.unwrap();
    assert!(receipts[0].ok);
    ann.next().await;
    assert_eq!((hop(&a), hop(&b)), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_computer_that_does_not_count_is_counted_here() {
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
            hop: 0,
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
        assert_eq!(hop, round * 2 + 1);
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

    // Only what the person types starts the count of messages anew.
    let typed = || -> u32 {
        let db = rusqlite::Connection::open(home.database()).unwrap();
        db.query_row("SELECT COUNT(*) FROM person_wrote", [], |r| r.get(0)).unwrap()
    };
    for (prompt, count) in [
        ("<cross-session-message>hi</cross-session-message>", 0),
        ("\n<task-notification>x</task-notification>", 0),
        ("<div> does not line up", 1),
        ("what is [kinwire message m-1]?", 1),
    ] {
        let input = serde_json::json!({ "session_id": "s-1", "cwd": project, "prompt": prompt }).to_string();
        assert!(kinwire(home.path(), &["hook", "prompt"], &input).status.success());
        assert_eq!(typed(), count, "{prompt}");
    }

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
