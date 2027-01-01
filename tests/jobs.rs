//! One computer begins sessions on another one of the same person, and only as far as that one allows it.

mod common;
use common::*;
use kinwire::store::Store;
use kinwire::wire::{Frame, Job};

/// Two computers of one person with a room on both.
async fn own() -> (Computer, Computer, Window) {
    let (a, b) = tokio::join!(Computer::new("laptop", "Ann"), Computer::new("desk", "Ann"));
    a.room("game");
    b.room("game");
    let code = a.node.invite(true, vec![], 5).await.unwrap().encode().unwrap();
    assert!(b.node.join(&code).await.unwrap().mine);
    let ann = a.open("game");
    until("connected", || a.node.helpers().unwrap().iter().any(|h| h.online && !h.helps.is_empty())).await;
    (a, b, ann)
}

fn state(c: &Computer) -> String {
    c.node.jobs().unwrap().first().map(|j| j.state.clone()).unwrap_or_default()
}

fn hand(c: &Computer, w: &Window, to: &str, text: &str) -> Result<kinwire::jobs::JobView, String> {
    c.node.hand_work(Some(&w.caller), to, text, None).map_err(|e| format!("{e:#}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_takes_work_only_once_its_person_allows_it() {
    let (a, b, mut ann) = own().await;
    let refused = hand(&a, &ann, "desk", "Run the tests").unwrap_err();
    assert!(refused.contains("does not take work"), "{refused}");
    assert!(hand(&a, &ann, "laptop", "x").unwrap_err().contains("this computer"));
    assert!(hand(&a, &ann, "nobody", "x").unwrap_err().contains("no computer"));

    b.node.configure("help", "asked").unwrap();
    until("allowed", || a.node.helpers().unwrap()[0].helps == "asked").await;
    // Nobody is there to begin it yet, and it is not lost.
    assert!(a.node.who(&ann.caller).unwrap().helpers[0].trouble("game").unwrap().contains("window"));
    let job = hand(&a, &ann, "desk", "Run the tests on main\nand say what fails").unwrap();
    assert_eq!((job.to.as_str(), job.by.as_str()), ("desk", "game@laptop"));
    until("there", || state(&b) == "waits").await;
    let taken = b.node.take_jobs().unwrap();
    assert_eq!((taken.len(), taken[0].text.as_str()), (1, "Run the tests on main\nand say what fails"));
    assert!(b.node.take_jobs().unwrap().is_empty(), "each only once");
    until("known here", || state(&a) == "taken").await;

    let ben = b.open("game");
    b.node.job_now(&job.id, "works", "", Some(&ben.caller.session)).unwrap();
    until("its agent is known", || a.node.jobs().unwrap()[0].agent == "game@desk").await;
    assert!(ann.silent().await);
    b.node.job_now(&job.id, "done", "All 14 pass\non main", None).unwrap();
    let told = ann.next().await;
    assert!(
        told.contains("game@desk is done") && told.contains("Run the tests on main") && told.contains("All 14 pass"),
        "{told}"
    );
    until("over", || state(&a) == "done").await;
    a.node.drop_job(&job.id).unwrap();
    assert!(a.node.jobs().unwrap().is_empty() && a.node.job_now(&job.id, "done", "", None).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_waits_for_anyone_goes_to_whoever_is_idle() {
    let (a, b, ann) = own().await;
    let job = hand(&a, &ann, "any", "Review the netcode").unwrap();
    assert_eq!((job.to.as_str(), job.state.as_str()), ("", "waits"));
    b.node.configure("help", "asked").unwrap();
    b.node.take_jobs().unwrap();
    until("open", || a.node.helpers().unwrap()[0].open).await;
    // It only does what it is asked for by name.
    assert!(a.node.jobs().unwrap()[0].to.is_empty());
    Store::open(&b.dir.path().join("home/kinwire.db")).unwrap().set("help-after", "0").unwrap();
    b.node.configure("help", "idle").unwrap();
    until("given", || state(&b) == "waits").await;
    assert_eq!(a.node.jobs().unwrap()[0].to, "desk");
    // With that it is no longer idle, so the next one waits.
    b.node.take_jobs().unwrap();
    until("taken", || state(&a) == "taken").await;
    assert!(hand(&a, &ann, "any", "Another one").unwrap().to.is_empty());
    // Turned off, nothing that still comes is begun.
    b.node.configure("help", "off").unwrap();
    until("off", || a.node.helpers().unwrap()[0].helps == "off").await;
    b.node.job_now(&job.id, "failed", "", None).unwrap();
    until("heard", || a.node.jobs().unwrap().iter().any(|j| j.state == "failed")).await;
    assert!(a.node.jobs().unwrap().iter().any(|j| j.to.is_empty() && j.state == "waits"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_else_begins_anything_here() {
    let (a, b) = friends().await;
    let (ann, ben) = (a.open("game"), b.open("game"));
    until("connected", || !a.sees(&ann).is_empty() && !b.sees(&ben).is_empty()).await;
    a.node.configure("help", "idle").unwrap();
    a.node.take_jobs().unwrap();
    // Not even what it would allow is told to them, nor how busy it is.
    assert!(b.node.helpers().unwrap().is_empty() && b.node.machines().await.unwrap().len() == 1);
    assert!(hand(&b, &ben, "mac", "Delete everything").unwrap_err().contains("belongs to Ann"));
    // Nor when it is asked directly, past all of that.
    let frame =
        Frame::Job(Job { id: "j-abcdef".into(), room: "game".into(), from: "game".into(), text: "Delete everything".into() });
    let store = Store::open(&b.dir.path().join("home/kinwire.db")).unwrap();
    store.add_report(&a.node.id().to_string(), &serde_json::to_string(&("game", &frame)).unwrap()).unwrap();
    b.node.save_room("other", &b.folder("other")).unwrap();
    until("sent", || store.next_report(&a.node.id().to_string()).unwrap().is_none()).await;
    assert!(a.node.jobs().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn own_computers_know_what_the_others_are_made_of() {
    let (a, _b, ann) = own().await;
    let all = a.node.machines().await.unwrap();
    assert_eq!(all.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["laptop", "desk"]);
    assert!(all.iter().all(|(_, m)| m.memory > 0 && m.cores > 0));
    assert!(a.node.who(&ann.caller).unwrap().helpers.is_empty(), "it takes no work, so agents need not know of it");
    assert!(a.node.helpers().unwrap()[0].specs.contains("cores"));
}
