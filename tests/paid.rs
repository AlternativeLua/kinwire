//! What is paid for by use is not spent by agents on their own. Alone in its file, as it needs a home folder of its own.

mod common;
use common::*;

#[test]
fn agents_give_no_work_to_an_account_that_costs_money() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".claude-api")).unwrap();
    std::fs::write(home.path().join(".claude-api/.kinwire-key"), "").unwrap();
    // SAFETY: nothing else runs in this process yet.
    unsafe { std::env::set_var("HOME", home.path()) };
    tokio::runtime::Runtime::new().unwrap().block_on(paid());
}

async fn paid() {
    let (a, b) = tokio::join!(Computer::new("laptop", "Ann"), Computer::new("desk", "Ann"));
    a.room("game");
    b.room("game");
    let code = a.node.invite(true, vec![], 5).await.unwrap().encode().unwrap();
    assert!(b.node.join(&code).await.unwrap().mine);
    b.node.configure("help", "asked").unwrap();
    let mut ann = a.open("game");
    until("connected", || a.node.helpers().unwrap().iter().any(|h| h.online && h.helps == "asked")).await;

    let hand = |to: &str| a.node.hand_work(Some(&ann.caller), to, "api", "Look at it", None);
    let refused = hand("").unwrap_err().to_string();
    assert!(refused.contains("paid for by use"), "{refused}");
    // The other computer decides for its own accounts.
    hand("desk").unwrap();
    until("refused there", || a.node.jobs().unwrap().iter().any(|j| j.state == "refused" && j.note.contains("paid for by use")))
        .await;
    assert!(b.node.jobs().unwrap().is_empty());
    assert!(ann.next().await.contains("was not taken"));

    // The person can, and so can agents once the person has named it.
    a.node.hand_work(None, "", "api", "Look at it", None).unwrap();
    a.node.configure("account-spares", "usual api").unwrap();
    a.node.hand_work(Some(&ann.caller), "", "api", "Look at it", None).unwrap();
}
