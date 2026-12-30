//! Pairs two real machines and sends messages both ways. Used by the `Two machines` workflow.
//! `two_machines host <file for the code>` on one, `two_machines guest <file with the code>` on the other.

use anyhow::{Context, Result, ensure};
use kinwire::home::Home;
use kinwire::node::{Caller, Node};
use std::time::{Duration, Instant};
use tokio::time::sleep;

const COUNT: usize = 20;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (role, file) = (args.next().context("host or guest?")?, args.next().context("which file?")?);
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("game");
    std::fs::create_dir(&folder)?;
    let node = Node::start(&Home::at(dir.path().join("home"))?).await?;
    node.configure("device", &role)?;
    node.configure("person", &role)?;
    node.save_room("game", &folder)?;
    let me = Caller { session: format!("s-{role}"), pid: None, cwd: folder, ..Caller::default() };
    node.register(me.clone())?;

    let other = if role == "host" { "guest" } else { "host" };
    if role == "host" {
        std::fs::write(&file, node.invite(false, vec!["game".into()], 60).await?.encode()?)?;
    } else {
        node.join(std::fs::read_to_string(&file)?.trim()).await?;
    }
    let start = Instant::now();
    while node.who(&me)?.agents.is_empty() {
        ensure!(start.elapsed() < Duration::from_secs(2400), "the other machine never came");
        sleep(Duration::from_millis(200)).await;
    }
    sleep(Duration::from_secs(5)).await;
    let mut times = Vec::new();
    for n in 0..COUNT {
        let sent = Instant::now();
        let receipts = node.send(&me, Some("#game".into()), format!("message {n} from {role}"), None, false).await?;
        ensure!(receipts.iter().all(|r| r.ok && r.result == "delivered"), "{receipts:?}");
        times.push(sent.elapsed());
        sleep(Duration::from_millis(3100)).await;
    }
    let start = Instant::now();
    loop {
        let got = node.inbox(&me, 50, false)?;
        if got.len() >= COUNT {
            ensure!(got.iter().enumerate().all(|(n, l)| l.text == format!("message {n} from {other}")), "wrong order or text");
            break;
        }
        ensure!(start.elapsed() < Duration::from_secs(60), "only {} of {COUNT} arrived", got.len());
        sleep(Duration::from_millis(200)).await;
    }
    times.sort();
    let (path, _) = node.ping(other, 5).await?;
    println!("{role}: sent {COUNT}, received {COUNT} in order, {path}");
    println!("{role}: delivery and receipt median {:?}, slowest {:?}", times[COUNT / 2], times[COUNT - 1]);
    sleep(Duration::from_secs(8)).await;
    node.stop().await;
    Ok(())
}
