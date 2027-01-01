//! Several computers of one person under one name.

mod common;
use common::*;

#[tokio::test(flavor = "multi_thread")]
async fn one_code_adds_several_computers_and_work_goes_to_one_of_them() {
    let (a, b, c) = tokio::join!(Computer::new("laptop", "Ann"), Computer::new("desk", "Ann"), Computer::new("rack", "Ann"));
    let d = Computer::new("late", "Ann").await;
    for computer in [&a, &b, &c] {
        computer.room("game");
    }
    for name in ["Not a name", "any", "here", "laptop"] {
        assert!(a.node.save_cluster(name, &[]).is_err(), "{name}");
    }
    assert!(a.node.save_cluster("home", &["desk".into()]).unwrap_err().to_string().contains("no other computer"));
    assert!(a.node.invite_to_cluster("home", 2, 5).await.is_err(), "it has to be there first");
    a.node.save_cluster("home", &[]).unwrap();
    assert!(a.node.invite_to_cluster("home", 0, 5).await.is_err());

    // For two of them, and not for a third.
    let code = a.node.invite_to_cluster("home", 2, 5).await.unwrap().encode().unwrap();
    assert!(b.node.join(&code).await.unwrap().mine);
    assert!(c.node.join(&code).await.unwrap().mine);
    assert!(d.node.join(&code).await.is_err());
    let mut ann = a.open("game");
    until("in it", || a.node.clusters().unwrap()[0].computers == ["desk", "rack"]).await;

    // Each of them still decides for itself.
    let hand = || a.node.hand_work(Some(&ann.caller), "home", "", "Run the tests", None);
    until("connected", || a.node.helpers().unwrap().iter().filter(|h| h.online && h.helps == "off").count() == 2).await;
    assert!(hand().unwrap_err().to_string().contains("does not take work"));
    for computer in [&b, &c] {
        computer.node.configure("help", "asked").unwrap();
        // Its window is open.
        computer.node.take_jobs().unwrap();
    }
    until("ready", || a.node.helpers().unwrap().iter().filter(|h| h.open && h.helps == "asked").count() == 2).await;
    let (first, second) = (hand().unwrap().to, hand().unwrap().to);
    assert!(first != second && [&first, &second].iter().all(|n| ["desk", "rack"].contains(&n.as_str())), "{first} {second}");
    assert_eq!(a.node.who(&ann.caller).unwrap().clusters[0].name, "home");
    assert!(ann.silent().await);

    // It is the same computer under another name, and one that is no longer paired is gone.
    a.node.change_peer("desk", kinwire::net::PeerChange::Rename("tower".into())).unwrap();
    assert_eq!(a.node.clusters().unwrap()[0].computers, ["tower", "rack"]);
    a.node.change_peer("rack", kinwire::net::PeerChange::Remove).unwrap();
    assert_eq!(a.node.clusters().unwrap()[0].computers, ["tower"]);
    a.node.remove_cluster("home").unwrap();
    assert!(a.node.clusters().unwrap().is_empty() && a.node.remove_cluster("home").is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_elses_computer_is_in_a_cluster() {
    let (a, _b) = friends().await;
    let other = a.node.peers().unwrap()[0].name.clone();
    assert!(a.node.save_cluster("home", &[other]).unwrap_err().to_string().contains("only your own"));
}
