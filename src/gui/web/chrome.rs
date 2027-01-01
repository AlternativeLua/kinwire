//! The browser itself: a Chrome or one of its relatives that is on this computer, without a window of its own. It is talked to
//! through its input and output, so no other program can reach it, and it ends when Kinwire does.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

const WAIT: Duration = Duration::from_secs(30);

/// Something that happened in it, and in which page.
#[derive(Debug)]
pub struct Event {
    pub page: String,
    pub name: String,
    pub with: Value,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

pub struct Chrome {
    out: UnboundedSender<String>,
    waiting: Waiting,
    count: AtomicU64,
    gone: Arc<AtomicBool>,
}

/// The one that is used, if there is any.
pub fn find() -> Option<PathBuf> {
    if let Some(own) = std::env::var_os("KINWIRE_BROWSER").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(own)).filter(|p| p.is_file());
    }
    let home = std::env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        let apps = ["Google Chrome", "Chromium", "Microsoft Edge", "Brave Browser"];
        let places = ["/Applications".into(), home.join("Applications")];
        let all = apps.iter().flat_map(|app| places.iter().map(move |p| p.join(format!("{app}.app/Contents/MacOS/{app}"))));
        return all.into_iter().find(|p| p.is_file());
    }
    let names =
        ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "microsoft-edge-stable", "brave-browser"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders: Vec<PathBuf> = std::env::split_paths(&path).chain(["/usr/bin".into(), "/snap/bin".into()]).collect();
    names.iter().flat_map(|name| folders.iter().map(move |f| f.join(name))).find(|p| p.is_file())
}

impl Chrome {
    /// Starts it with a folder of its own, so that it knows nothing of the browser of the person. With `tries`, it also leaves the
    /// keychain alone.
    pub fn start(program: &Path, folder: &Path, tries: bool) -> Result<(Arc<Self>, UnboundedReceiver<Event>)> {
        let mut command = tokio::process::Command::new("/bin/sh");
        // It wants the two ends as its third and fourth file, which only a shell can do without unsafe code.
        command.args(["-c", "exec 3<&0 4>&1 </dev/null >/dev/null; exec \"$@\"", "sh"]).arg(program);
        command.args([
            "--headless=new",
            "--remote-debugging-pipe",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-background-networking",
            "--disable-component-update",
            "--mute-audio",
            // Twice as sharp, as most screens are by now. Shown smaller, it only looks better.
            "--force-device-scale-factor=2",
        ]);
        command.arg(format!("--user-data-dir={}", folder.display()));
        if tries {
            command.arg("--use-mock-keychain");
            // Sites that are not on this computer as far as anybody can tell by their names, without asking anybody.
            command.arg("--host-resolver-rules=MAP *.test 127.0.0.1");
        }
        // What belongs to an agent that started this window is none of its business.
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            if ["CLAUDE", "ANTHROPIC", "OPENAI", "CODEX", "XAI", "KINWIRE"].iter().any(|start| text.starts_with(start)) {
                command.env_remove(&name);
            }
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let mut child = command.spawn().context("the browser could not be started")?;
        let (mut input, output) = (child.stdin.take().context("no way in")?, child.stdout.take().context("no way out")?);
        let (out, mut lines) = unbounded_channel::<String>();
        let (events, received) = unbounded_channel();
        let (waiting, gone): (Waiting, _) = (Arc::default(), Arc::new(AtomicBool::new(false)));
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if input.write_all(line.as_bytes()).await.and(input.write_all(b"\0").await).and(input.flush().await).is_err() {
                    break;
                }
            }
            // It ends by itself once nobody can talk to it any more, and writes down what it has to.
            drop(input);
            if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
        });
        let (answers, over) = (waiting.clone(), gone.clone());
        tokio::spawn(async move {
            let (mut output, mut text) = (BufReader::new(output), Vec::new());
            while let Ok(1..) = output.read_until(0, &mut text).await {
                let value = serde_json::from_slice::<Value>(text.strip_suffix(&[0]).unwrap_or(&text)).unwrap_or_default();
                text.clear();
                if let Some(id) = value["id"].as_u64() {
                    let answer = match value["error"]["message"].as_str() {
                        Some(error) => Err(error.to_string()),
                        None => Ok(value["result"].clone()),
                    };
                    if let Some(asked) = answers.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
                        let _ = asked.send(answer);
                    }
                } else if let Some(name) = value["method"].as_str() {
                    let page = value["sessionId"].as_str().unwrap_or_default().to_string();
                    let _ = events.send(Event { page, name: name.into(), with: value["params"].clone() });
                }
            }
            over.store(true, Ordering::Release);
            // Whoever still waits hears that nothing comes any more.
            answers.lock().unwrap_or_else(|e| e.into_inner()).clear();
        });
        Ok((Arc::new(Self { out, waiting, count: AtomicU64::new(0), gone }), received))
    }

    pub fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    fn write(&self, page: &str, method: &str, with: Value) -> u64 {
        let id = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let mut line = json!({ "id": id, "method": method, "params": with });
        if !page.is_empty() {
            line["sessionId"] = page.into();
        }
        let _ = self.out.send(line.to_string());
        id
    }

    /// Without waiting for what comes of it.
    pub fn tell(&self, page: &str, method: &str, with: Value) {
        self.write(page, method, with);
    }

    pub async fn ask(&self, page: &str, method: &str, with: Value) -> Result<Value> {
        let (say, hear) = oneshot::channel();
        // Held while it is sent, or the answer could come before anybody waits for it.
        let id = {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_gone() {
                bail!("The browser has ended");
            }
            let id = self.write(page, method, with);
            waiting.insert(id, say);
            id
        };
        match tokio::time::timeout(WAIT, hear).await {
            Ok(Ok(answer)) => answer.map_err(|error| anyhow!(error)),
            Ok(Err(_)) => bail!("The browser has ended"),
            Err(_) => {
                self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                bail!("The browser did not answer in time")
            }
        }
    }
}
