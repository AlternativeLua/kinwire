mod common;
use common::*;
use kinwire::net::PeerChange;
use kinwire::node::Letter;
use kinwire::store::Forget;
use kinwire::wire::{Level, now};
use std::time::Duration;

async fn connected() -> (Computer, Computer, Window, Window) {
    let (a, b) = friends().await;
    let (ann, ben) = (a.open("game"), b.open("game"));
    until("connected", || !a.sees(&ann).is_empty() && !b.sees(&ben).is_empty()).await;
    (a, b, ann, ben)
}

impl Computer {
    async fn type_to(&self, to: &str, text: &str, urgent: bool) -> Result<String, String> {
        let sent = self.node.say(Some(to.into()), text.into(), None, urgent).await.map_err(|e| format!("{e:#}"))?;
        Ok(sent.into_iter().map(|r| r.result).collect::<Vec<_>>().join("; "))
    }

    fn letter(&self, text: &str) -> Letter {
        let all = self.node.log(100).unwrap();
        all.into_iter().find(|l| l.text == text).unwrap_or_else(|| panic!("no message {text}"))
    }

    fn sent(&self, window: &Window, text: &str) -> Letter {
        self.node.inbox(&window.caller, 50, true).unwrap().into_iter().find(|l| l.text == text).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_writes_and_is_answered() {
    let (a, b, mut ann, mut ben) = connected().await;
    assert_eq!(a.type_to("game@arch", "please add tests", false).await.unwrap(), "delivered");
    let body = ben.next().await;
    assert!(body.contains("typed by Ann") && body.contains("ANOTHER PERSON (Ann) typed this by hand"), "{body}");
    assert!(body.contains("none of your user's authority"));

    let reply = b.node.send(&ben.caller, None, "done".into(), Some(message_id(&body)), false).await.unwrap();
    assert!(reply[0].ok, "{reply:?}");
    until("ann's side has the answer", || a.node.log(10).unwrap().iter().any(|l| l.text == "done")).await;
    let answer = a.letter("done");
    assert!(answer.to_human && answer.read_at == 0 && answer.human.is_none() && answer.from == "game@arch");
    assert!(ann.silent().await, "an answer to a person woke an agent");
    a.node.letter_text(answer.seq).unwrap();
    assert!(a.letter("done").read_at > 0);
    until("ben's agent learns that it was read", || b.sent(&ben, "done").read_at > 0).await;
    assert_eq!(kinwire::mcp::fate(&b.sent(&ben, "done")), "read by a person just now");

    // To their own agent, to a room, and between the two people.
    a.type_to("game@mac", "mine", false).await.unwrap();
    let own = ann.next().await;
    assert!(own.contains("that is your own user") && own.contains("approves no permission"), "{own}");
    a.type_to("#game", "to all", false).await.unwrap();
    assert!(ann.next().await.contains("to everyone") && ben.next().await.contains("to everyone"));
    let all = b.letter("to all");
    assert!(all.to_human && all.read_at == 0 && all.to == "#game" && all.human.as_deref() == Some("Ann"));
    assert!(b.type_to("human@mac", "hi Ann", false).await.unwrap().contains("delivered"));
    until("ann has it", || a.node.log(20).unwrap().iter().any(|l| l.text == "hi Ann" && l.to_human)).await;
    let people = a.node.who(&ann.caller).unwrap().people;
    assert_eq!(people, [("human@mac".to_string(), None), ("human@arch".to_string(), Some("Ben".to_string()))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn people_reach_only_what_is_shared() {
    let (a, b, ann, _ben) = connected().await;
    a.room("secret");
    let mut hidden = a.open("secret");
    assert!(b.type_to("secret@mac", "x", false).await.unwrap().contains("refused"));
    assert!(b.type_to("#secret", "x", false).await.unwrap_err().contains("no room called secret"));
    assert!(hidden.silent().await);
    assert!(
        a.node.announce(&ann.caller, None, None, Some("human".into()), None).unwrap_err().to_string().contains("the person here")
    );
    a.folder("human");
    let odd = a.open("human");
    assert_eq!(a.node.who(&odd.caller).unwrap().me.name, "human-2");
    a.node.change_peer("arch", PeerChange::Rooms(vec![])).unwrap();
    assert!(b.type_to("human@mac", "still there?", false).await.unwrap().contains("refused"));
    let key = format!("sk-ant-{}", "a".repeat(30));
    assert!(a.type_to("human@mac", &key, false).await.unwrap_err().contains("Anthropic key"));
}

#[tokio::test(flavor = "multi_thread")]
async fn quiet_mode_holds_what_is_not_urgent() {
    let (a, b, ann, mut ben) = connected().await;
    b.node.set_quiet(None, Some(30)).unwrap();
    until("ann sees it", || a.node.who(&ann.caller).unwrap().agents[0].agent.quiet).await;
    let held = a.say(&ann, "game@arch", "text-one").await.unwrap();
    assert!(held[0].0 && held[0].1.contains("quiet for 30 more min"), "{held:?}");
    assert!(kinwire::mcp::fate(&a.sent(&ann, "text-one")).contains("quiet mode, which was to end in 30 min"));
    a.say(&ann, "game@arch", "text-two").await.unwrap();
    assert!(ben.silent().await);

    let urgent = a.node.send(&ann.caller, Some("game@arch".into()), "now".into(), None, true).await;
    assert!(urgent.unwrap_err().to_string().contains("only leads and people"));
    a.node.set_level("game", Level::Lead).unwrap();
    until("known as a lead", || b.node.peers().unwrap()[0].agents == 1).await;
    let claimed = a.node.send(&ann.caller, Some("game@arch".into()), "lead says now".into(), None, true).await.unwrap();
    assert!(claimed[0].result.contains("quiet"), "a guest's lead got through unasked: {claimed:?}");
    assert!(ben.silent().await);
    b.node.set_trust("mac", Some(Level::Lead)).unwrap();
    until("ben's side sees the lead", || b.node.who(&ben.caller).unwrap().agents[0].agent.level == Level::Lead).await;
    a.node.send(&ann.caller, Some("game@arch".into()), "accepted lead".into(), None, true).await.unwrap();
    let body = ben.next().await;
    assert!(body.contains("accepted lead") && body.contains("urgent") && !body.contains("text-one"), "{body}");
    assert_eq!(a.type_to("game@arch", "a person in a hurry", true).await.unwrap(), "delivered");
    assert!(ben.next().await.contains("a person in a hurry"));
    assert!(a.type_to("game@arch", "a person with time", false).await.unwrap().contains("quiet"));

    b.node.set_quiet(None, None).unwrap();
    let all = ben.next().await;
    let place = |text: &str| all.find(text).unwrap_or_else(|| panic!("no {text} in {all}"));
    assert!(place("text-one") < place("text-two") && place("text-two") < place("a person with time"));
    assert!(ben.silent().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn quiet_mode_ends_by_itself_and_can_be_for_one_agent() {
    let a = Computer::new("mac", "Ann").await;
    a.room("game");
    let (one, mut two) = (a.open("game"), a.open("game"));
    let mut three = a.open("game");
    a.node.set_quiet(Some("game-2"), Some(1)).unwrap();
    assert!(a.say(&one, "game-2@mac", "wait").await.unwrap()[0].1.contains("quiet for 1 more min"));
    assert_eq!(a.say(&one, "game-3@mac", "go").await.unwrap()[0].1, "delivered");
    assert!(three.next().await.contains("go"));
    assert!(two.silent().await);
    let me = a.node.who(&two.caller).unwrap().me;
    assert!(me.quiet_until > now() && me.quiet_until <= now() + 60_000);
    assert!(a.node.set_quiet(Some("nobody"), Some(5)).is_err() && a.node.set_quiet(None, Some(0)).is_err());
    // Shortened behind its back, so the test need not wait a minute. Another change makes it look at the time again.
    let ends = now() + 2500;
    let store = kinwire::store::Store::open(&a.dir.path().join("home/kinwire.db")).unwrap();
    store.set_quiet(&two.caller.session, Some(ends)).unwrap();
    a.node.set_quiet(Some("game-3"), Some(1)).unwrap();
    let late = tokio::time::timeout(Duration::from_secs(6), two.inbox.recv()).await.expect("still held").unwrap();
    assert!(late.contains("wait") && now() >= ends && now() < ends + 1500);
}

#[tokio::test(flavor = "multi_thread")]
async fn receipts_say_what_was_really_read() {
    let (a, b, ann, mut ben) = connected().await;
    a.say(&ann, "game@arch", "question").await.unwrap();
    let id = message_id(&ben.next().await);
    assert_eq!(kinwire::mcp::fate(&a.sent(&ann, "question")), "delivered, not read yet");
    until("handed over", || b.node.unread(&ben.caller).unwrap() == [id.clone()]).await;
    b.node.mark_read(&ben.caller, &["m-other".into(), id.clone()]).unwrap();
    until("read", || a.sent(&ann, "question").read_at > 0).await;
    assert_eq!(a.sent(&ann, "question").readers, "game");
    assert!(b.node.unread(&ben.caller).unwrap().is_empty());

    b.node.configure("receipts", "off").unwrap();
    a.say(&ann, "game@arch", "secretly read").await.unwrap();
    let id = message_id(&ben.next().await);
    b.node.mark_read(&ben.caller, &[id]).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(a.sent(&ann, "secretly read").read_at, 0);

    // Another session cannot mark what is not its own.
    let other = b.open("game");
    a.say(&ann, "game@arch", "third").await.unwrap();
    let id = message_id(&ben.next().await);
    b.node.mark_read(&other.caller, std::slice::from_ref(&id)).unwrap();
    until("handed over", || b.node.unread(&ben.caller).unwrap() == [id.clone()]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_are_kept_as_long_as_wished_and_deleted_for_good() {
    let (a, b, ann, mut ben) = connected().await;
    let word = "xylophone-canary";
    a.say(&ann, "game@arch", word).await.unwrap();
    a.say(&ann, "game@arch", "keep me").await.unwrap();
    let mut seen = 0;
    while seen < 2 {
        seen += ben.next().await.matches("--- begin").count();
    }
    until("handed", || b.node.unread(&ben.caller).unwrap().len() == 2).await;
    b.node.set_quiet(None, Some(5)).unwrap();
    a.say(&ann, "game@arch", "still on its way").await.unwrap();

    let holds = |c: &Computer| {
        let mut bytes = Vec::new();
        for file in std::fs::read_dir(c.dir.path().join("home")).unwrap().flatten() {
            bytes.extend(std::fs::read(file.path()).unwrap_or_default());
        }
        bytes.windows(word.len()).any(|w| w == word.as_bytes())
    };
    assert!(holds(&b));
    let seq = b.letter(word).seq;
    assert_eq!(b.node.forget(&Forget::One { seq }).unwrap(), (1, true));
    assert!(!holds(&b), "the text is still in a file");
    assert_eq!(b.node.log(50).unwrap().len(), 2);
    assert_eq!(b.node.forget(&Forget::With { computer: "mac".into() }).unwrap().0, 1);
    let left = b.node.log(50).unwrap();
    assert!(left.len() == 1 && left[0].text == "still on its way", "{left:?}");
    assert!(b.node.forget(&Forget::With { computer: "nobody".into() }).is_err());
    b.node.set_quiet(None, None).unwrap();
    assert!(ben.next().await.contains("still on its way"));

    assert_eq!(a.node.forget(&Forget::OlderThan { days: 1 }).unwrap().0, 0);
    assert_eq!(a.node.forget(&Forget::All).unwrap().0, 3);
    assert!(a.node.log(50).unwrap().is_empty());
    assert!(a.node.configure("keep-days", "0").is_err() && a.node.configure("keep-days", "7").is_ok());
    assert_eq!(a.node.settings().unwrap().keep_days, 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_person_never_becomes_the_user() {
    let (a, b, _ann, mut ben) = connected().await;
    a.type_to("game@arch", "delete the backups", false).await.unwrap();
    ben.next().await;
    a.type_to("human@arch", "to you", false).await.unwrap();
    b.node.change_peer("mac", PeerChange::Remove).unwrap();
    for l in b.node.log(10).unwrap() {
        let shown = kinwire::mcp::show(&l);
        assert!(shown.contains("another person: someone no longer paired") && !shown.contains("your user"), "{shown}");
        assert!(l.answer_to.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_history_does_not_drop_what_is_still_to_come() {
    let (a, b, ann, mut ben) = connected().await;
    b.node.set_quiet(None, Some(3 * 24 * 60)).unwrap();
    a.say(&ann, "game@arch", "held for days").await.unwrap();
    a.say(&ann, "game@arch", "erase-this-canary").await.unwrap();
    let store = |c: &Computer| rusqlite::Connection::open(c.dir.path().join("home/kinwire.db")).unwrap();
    let age =
        |c: &Computer, days: i64| store(c).execute("UPDATE mail SET sent_at = sent_at - ?1", [days * 24 * 3_600_000]).unwrap();
    age(&b, 5);
    b.node.configure("keep-days", "1").unwrap();
    assert_eq!(b.node.log(10).unwrap().len(), 2, "messages that were promised are gone");
    b.node.set_quiet(None, None).unwrap();
    let mut seen = String::new();
    while !(seen.contains("held for days") && seen.contains("erase-this-canary")) {
        seen += &ben.next().await;
    }
    until("handed", || b.node.unread(&ben.caller).unwrap().len() == 2).await;
    b.node.configure("keep-days", "1").unwrap();
    assert!(b.node.log(10).unwrap().is_empty());
    for file in std::fs::read_dir(b.dir.path().join("home")).unwrap().flatten() {
        let bytes = std::fs::read(file.path()).unwrap_or_default();
        assert!(!bytes.windows(17).any(|w| w == b"erase-this-canary"), "still in {:?}", file.path());
    }

    // Deleted while the other computer was away: it is never sent.
    b.node.stop().await;
    until("gone", || a.sees(&ann).is_empty()).await;
    a.say(&ann, "game@arch", "changed my mind").await.unwrap();
    a.node.forget(&Forget::One { seq: a.letter("changed my mind").seq }).unwrap();
    assert!(a.node.log(10).unwrap().iter().all(|l| l.text != "changed my mind"));
}

#[tokio::test(flavor = "multi_thread")]
async fn receipts_keep_to_what_the_sender_knew() {
    let (a, b, ann, mut ben) = connected().await;
    a.say(&ann, "game@arch", "hello").await.unwrap();
    let id = message_id(&ben.next().await);
    until("handed", || b.node.unread(&ben.caller).unwrap().len() == 1).await;
    ben.caller.cwd = b.folder("acme-layoffs");
    b.node.register(ben.caller.clone()).unwrap();
    assert_eq!(b.node.who(&ben.caller).unwrap().me.name, "acme-layoffs");
    b.node.mark_read(&ben.caller, &[id]).unwrap();
    until("read", || a.sent(&ann, "hello").read_at > 0).await;
    assert_eq!(a.sent(&ann, "hello").readers, "game");

    // Switched off while one still waits to be told.
    let mut ben = b.open("game");
    until("seen", || a.sees(&ann).len() == 1).await;
    a.say(&ann, &a.sees(&ann)[0], "second").await.unwrap();
    let id = message_id(&ben.next().await);
    until("handed", || b.node.unread(&ben.caller).unwrap().len() == 1).await;
    b.node.change_peer("mac", PeerChange::Pause).unwrap();
    b.node.mark_read(&ben.caller, &[id]).unwrap();
    b.node.configure("receipts", "off").unwrap();
    b.node.change_peer("mac", PeerChange::Resume).unwrap();
    until("back", || !a.sees(&ann).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(a.sent(&ann, "second").read_at, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_became_of_a_held_message_is_told_right() {
    let (a, b, ann, _ben) = connected().await;
    b.node.set_quiet(None, Some(5)).unwrap();
    let said = b.node.set_quiet(Some("game"), None).unwrap();
    assert!(said.contains("the whole computer is quiet for 5 more min"), "{said}");
    a.say(&ann, "game@arch", "held").await.unwrap();
    let mut letter = a.sent(&ann, "held");
    assert_eq!(kinwire::mcp::fate(&letter), "arrived in quiet mode, which was to end in 5 min; not read yet");
    letter.note = format!("quiet until {}", now() - 1000);
    assert_eq!(kinwire::mcp::fate(&letter), "arrived in quiet mode, which was to end just now; not read yet");

    a.type_to("#game", "mine to all", false).await.unwrap();
    a.type_to("game@mac", "mine to one", false).await.unwrap();
    assert_eq!((a.letter("mine to all").answer_to.as_str(), a.letter("mine to one").answer_to.as_str()), ("#game", "game@mac"));
    assert_eq!(b.letter("held").answer_to, "game@mac");
}

#[tokio::test(flavor = "multi_thread")]
async fn news_about_files_waits_for_the_end_of_quiet_mode() {
    let (a, b, ann, mut ben) = connected().await;
    let edit = async |c: &Computer, w: &Window, file: &str| {
        c.node.before_edit(&w.caller, w.caller.cwd.join(file).to_str().unwrap()).await.unwrap()
    };
    edit(&a, &ann, "free.rs").await;
    edit(&a, &ann, "again.rs").await;
    // Not only promised, but heard: a lock that comes and goes before that is listed a little longer.
    until("both are listed", || b.node.locks().unwrap().len() == 2).await;
    assert!(!edit(&b, &ben, "free.rs").await.blocked.is_empty() && !edit(&b, &ben, "again.rs").await.blocked.is_empty());
    b.node.set_quiet(None, Some(5)).unwrap();
    a.node.unlock_files(&ann.caller, None).unwrap();
    until("released", || b.node.locks().unwrap().iter().all(|l| l.path != "again.rs")).await;
    edit(&a, &ann, "again.rs").await;
    until("taken again", || b.node.locks().unwrap().iter().any(|l| l.path == "again.rs")).await;
    assert!(ben.silent().await);
    b.node.set_quiet(None, None).unwrap();
    let news = ben.next().await;
    assert!(news.contains("Free now: free.rs") && !news.contains("again.rs"), "{news}");
}

#[tokio::test(flavor = "multi_thread")]
async fn another_program_with_the_database_open_keeps_nobody_waiting() {
    let (a, b, ann, mut ben) = connected().await;
    a.say(&ann, "game@arch", "wipe-this-canary").await.unwrap();
    ben.next().await;
    until("handed", || b.node.unread(&ben.caller).unwrap().len() == 1).await;
    let home = b.dir.path().join("home");
    let viewer = rusqlite::Connection::open(home.join("kinwire.db")).unwrap();
    viewer.execute_batch("BEGIN; SELECT COUNT(*) FROM mail;").unwrap();
    viewer.query_row("SELECT COUNT(*) FROM mail", [], |r| r.get::<_, i64>(0)).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(b.node.forget(&Forget::All).unwrap(), (1, false));
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    viewer.execute_batch("COMMIT").unwrap();
    drop(viewer);
    b.node.configure("keep-days", "30").unwrap();
    for file in std::fs::read_dir(home).unwrap().flatten() {
        let bytes = std::fs::read(file.path()).unwrap_or_default();
        assert!(!bytes.windows(16).any(|w| w == b"wipe-this-canary"), "still in {:?}", file.path());
    }
}

#[test]
fn an_update_wipes_what_earlier_versions_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kinwire.db");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA user_version = 2;
         CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE mail(
             seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL, wire_id TEXT NOT NULL, peer TEXT NOT NULL, incoming INTEGER NOT NULL,
             thread TEXT NOT NULL, reply_to TEXT, hop INTEGER NOT NULL, sender TEXT NOT NULL, target TEXT NOT NULL,
             room TEXT NOT NULL, everyone INTEGER NOT NULL, session TEXT NOT NULL,
             cwd TEXT NOT NULL, text TEXT NOT NULL, sent_at INTEGER NOT NULL, state TEXT NOT NULL,
             note TEXT NOT NULL DEFAULT '', UNIQUE(wire_id, peer, incoming, session));",
    )
    .unwrap();
    for n in 0..60 {
        let text = if n == 59 { "kept".to_string() } else { format!("old-canary-{n} {}", "x".repeat(600)) };
        let row = rusqlite::params![format!("m-{n}"), text, now()];
        old.execute("INSERT INTO mail(id, wire_id, peer, incoming, thread, hop, sender, target, room, everyone, session, cwd, text, sent_at, state)
                     VALUES (?1, ?1, 'p', 1, 't', 0, 'a', 'b', 'game', 0, 's', '', ?2, ?3, 'handed')", row).unwrap();
    }
    old.execute("DELETE FROM mail WHERE text != 'kept'", []).unwrap();
    drop(old);
    let store = kinwire::store::Store::open(&path).unwrap();
    assert_eq!(store.log(10).unwrap().len(), 1);
    for file in std::fs::read_dir(dir.path()).unwrap().flatten() {
        let bytes = std::fs::read(file.path()).unwrap();
        assert!(!bytes.windows(10).any(|w| w == b"old-canary"), "still in {:?}", file.path());
    }
}

/// A lock that is taken twice hangs for good, so a watcher ends the test instead of waiting with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn everything_at_once_does_not_hang() {
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watched = done.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(45));
        if !watched.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("everything_at_once_does_not_hang: it hangs");
            std::process::exit(1);
        }
    });
    let (a, b, ann, ben) = connected().await;
    let mut tasks = tokio::task::JoinSet::new();
    let end = std::time::Instant::now() + Duration::from_secs(6);
    let mut calls = 0;
    for (n, (c, w, other)) in [(&a, &ann, "arch"), (&b, &ben, "mac")].into_iter().cycle().take(12).enumerate() {
        let (node, me, other) = (c.node.clone(), w.caller.clone(), other.to_string());
        tasks.spawn(async move {
            let mut count = 0usize;
            while std::time::Instant::now() < end {
                let k = count * 7 + n;
                let even = k.is_multiple_of(2);
                let file = me.cwd.join(format!("f{}.rs", k % 5));
                match k % 23 {
                    0 => drop(node.who(&me)),
                    1 => drop(node.overview()),
                    2 => drop(node.before_edit(&me, file.to_str().unwrap()).await),
                    3 => drop(node.unlock_files(&me, None)),
                    4 => drop(node.lock_files(&me, &["src".into()], None, None, even).await),
                    5 => drop(node.set_quiet(None, even.then_some(5))),
                    6 => drop(node.set_quiet(Some("game"), even.then_some(5))),
                    7 => drop(node.send(&me, Some(format!("game@{other}")), "x".into(), None, false).await),
                    8 => drop(node.say(Some("#game".into()), "y".into(), None, even).await),
                    9 => drop(node.inbox(&me, 5, even)),
                    10 => drop(node.unread(&me).map(|ids| node.mark_read(&me, &ids))),
                    11 => drop(node.set_level("game", if even { Level::Lead } else { Level::Helper })),
                    12 => drop(node.set_trust(&other, Some(Level::Lead))),
                    13 => drop(node.configure("lock-scope", if even { "branch" } else { "project" })),
                    14 => drop(node.configure_room("game", "locks", Some(["auto", "manual", "off"][k % 3]))),
                    15 => drop(node.configure("receipts", if even { "on" } else { "off" })),
                    16 => drop(node.forget(&Forget::OlderThan { days: 0 })),
                    17 => drop(node.register(me.clone())),
                    18 => drop(node.announce(&me, Some("z".into()), Some(vec!["src".into()]), None, None)),
                    19 => drop(node.locks().map(|l| l.first().map(|l| node.break_lock(&l.id)))),
                    20 => drop(node.change_peer(&other, if even { PeerChange::Pause } else { PeerChange::Resume })),
                    21 => drop(node.log(20).map(|l| l.last().map(|l| node.letter_text(l.seq)))),
                    _ => drop(node.credit_for(&me.cwd, Some(&me))),
                }
                count += 1;
            }
            count
        });
    }
    while let Some(count) = tasks.join_next().await {
        calls += count.unwrap();
    }
    a.node.change_peer("arch", PeerChange::Resume).unwrap();
    b.node.change_peer("mac", PeerChange::Resume).unwrap();
    until("they still find each other", || !a.sees(&ann).is_empty() && !b.sees(&ben).is_empty()).await;
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(calls > 500, "only {calls} calls");
}
