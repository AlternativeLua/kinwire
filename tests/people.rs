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
    assert!(a.node.announce(&ann.caller, None, None, Some("human".into())).unwrap_err().to_string().contains("the person here"));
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
    assert!(kinwire::mcp::fate(&a.sent(&ann, "text-one")).contains("held by quiet mode for 30 more min"));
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
    assert_eq!(b.node.forget(&Forget::One { seq }).unwrap(), 1);
    assert!(!holds(&b), "the text is still in a file");
    assert_eq!(b.node.log(50).unwrap().len(), 2);
    assert_eq!(b.node.forget(&Forget::With { computer: "mac".into() }).unwrap(), 1);
    let left = b.node.log(50).unwrap();
    assert!(left.len() == 1 && left[0].text == "still on its way", "{left:?}");
    assert!(b.node.forget(&Forget::With { computer: "nobody".into() }).is_err());
    b.node.set_quiet(None, None).unwrap();
    assert!(ben.next().await.contains("still on its way"));

    assert_eq!(a.node.forget(&Forget::OlderThan { days: 1 }).unwrap(), 0);
    assert_eq!(a.node.forget(&Forget::All).unwrap(), 3);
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
    let age = |c: &Computer, days: i64| store(c).execute("UPDATE mail SET sent_at = sent_at - ?1", [days * 24 * 3_600_000]).unwrap();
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
    assert_eq!(kinwire::mcp::fate(&letter), "there, held by quiet mode for 5 more min");
    letter.note = format!("quiet until {}", now() - 1000);
    assert!(kinwire::mcp::fate(&letter).contains("when quiet mode ended"));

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
