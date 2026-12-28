#![allow(dead_code)]
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, RelayMode, SecretKey};
use kinwire::home::Home;
use kinwire::node::{Caller, Node};
use kinwire::store::Store;
use kinwire::wire::new_id;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};

pub struct Computer {
    pub dir: TempDir,
    pub node: Node,
}

pub struct Window {
    pub caller: Caller,
    pub inbox: mpsc::UnboundedReceiver<String>,
}

impl Computer {
    pub async fn new(device: &str, person: &str) -> Self {
        let dir = tempfile::Builder::new().prefix("kw").tempdir_in("/tmp").unwrap();
        let home = Home::at(dir.path().join("home")).unwrap();
        let store = Store::open(&home.database()).unwrap();
        for (key, value) in [("network", "direct"), ("device", device), ("person", person)] {
            store.set(key, value).unwrap();
        }
        drop(store);
        let node = Node::start(&home).await.unwrap();
        Self { dir, node }
    }

    pub async fn restart(&mut self) {
        self.node.stop().await;
        self.node = Node::start(&Home::at(self.dir.path().join("home")).unwrap()).await.unwrap();
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn room(&self, name: &str) {
        self.node.save_room(name, &self.folder(name)).unwrap();
    }

    pub fn open(&self, folder: &str) -> Window {
        let id = new_id("s");
        let socket = self.dir.path().join(format!("{}.sock", &id[2..8]));
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, inbox) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut line = String::new();
                BufReader::new(stream).read_line(&mut line).await.unwrap();
                let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                let _ = tx.send(value["message"]["content"].as_str().unwrap().to_string());
            }
        });
        let caller = Caller { session: id, pid: None, cwd: self.folder(folder), socket: Some(socket) };
        self.node.register(caller.clone()).unwrap();
        Window { caller, inbox }
    }

    pub fn sees(&self, window: &Window) -> Vec<String> {
        self.node.who(&window.caller).unwrap().agents.into_iter().map(|a| a.address).collect()
    }

    pub async fn say(&self, window: &Window, to: &str, text: &str) -> Result<Vec<(bool, String)>, String> {
        let sent = self.node.send(&window.caller, Some(to.into()), text.into(), None, false).await;
        sent.map(|r| r.into_iter().map(|r| (r.ok, r.result)).collect()).map_err(|e| format!("{e:#}"))
    }
}

impl Window {
    pub async fn next(&mut self) -> String {
        timeout(Duration::from_secs(20), self.inbox.recv()).await.expect("no message came").unwrap()
    }

    pub async fn silent(&mut self) -> bool {
        timeout(Duration::from_millis(700), self.inbox.recv()).await.is_err()
    }
}

pub async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

pub fn message_id(body: &str) -> String {
    body.split("[kinwire message ").nth(1).unwrap().split([',', ' ', ']']).next().unwrap().to_string()
}

pub async fn friends() -> (Computer, Computer) {
    let (a, b) = tokio::join!(Computer::new("mac", "Ann"), Computer::new("arch", "Ben"));
    a.room("game");
    b.room("game");
    let code = a.node.invite(false, vec!["game".into()], 5).await.unwrap().encode().unwrap();
    let paired = b.node.join(&code).await.unwrap();
    assert_eq!((paired.name.as_str(), paired.person.as_str(), paired.mine), ("mac", "Ann", false));
    (a, b)
}

pub async fn raw(alpn: &[u8], key: &SecretKey, to: iroh::EndpointAddr) -> Option<(Endpoint, Connection)> {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key.clone())
        .bind()
        .await
        .unwrap();
    let conn = timeout(Duration::from_secs(5), endpoint.connect(to, alpn)).await.ok()?.ok()?;
    Some((endpoint, conn))
}

pub async fn ask(conn: &Connection, bytes: &[u8]) -> Option<Vec<u8>> {
    let (mut send, mut recv) = conn.open_bi().await.ok()?;
    send.write_all(bytes).await.ok()?;
    send.finish().ok()?;
    timeout(Duration::from_secs(5), recv.read_to_end(65536)).await.ok()?.ok()
}

/// Answers what kinwire itself asks, as a real computer does. It gives up on one that stays silent for five seconds.
pub fn stay_polite(conn: &Connection) {
    let conn = conn.clone();
    tokio::spawn(async move {
        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            let _ = recv.read_to_end(1 << 20).await;
            let _ = send.write_all(br#"{"answer":"ok"}"#).await;
            let _ = send.finish();
        }
    });
}
