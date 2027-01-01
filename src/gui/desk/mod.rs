//! Agents that use the apps of this computer. Each app needs the leave of the person for each session, whatever else the agent may
//! do without asking. An agent sees only windows of such an app, and the person always comes first: once they touch the mouse or the
//! keyboard, the agent waits.

#[cfg(target_os = "macos")]
mod mac;

use crate::browse::{Answer, Wanted};
use crate::guard;
use crate::gui::talk::{Ask, Reply, Wants};
use crate::gui::web::keys;
use crate::gui::{Shell, parts, reach};
use anyhow::{Context, Result, bail, ensure};
use gpui_kit::{
    AnyElement, Context as Cx, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, TestSupportExt as _,
    assets::IconName, div, px,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Whether there is a way to do it on this system.
pub const THERE: bool = cfg!(target_os = "macos");
/// The longer side of a picture. More would only be made smaller before a model sees it.
const LONGEST: f64 = 1280.0;
/// Whoever touched something this long ago may still be at it.
const AT_IT: f64 = 3.0;
/// Shorter than any agent waits for a tool.
const PATIENCE: Duration = Duration::from_secs(45);
const MOST_TEXT: usize = 5000;

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// What the system calls it, such as `com.apple.TextEdit`.
    pub id: String,
    pub name: String,
    pub pid: i32,
}

/// One that is on the screen, in points from the top left.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: u32,
    pub pid: i32,
    pub title: String,
    pub at: (f64, f64),
    pub size: (f64, f64),
}

impl Window {
    fn holds(&self, (x, y): (f64, f64)) -> bool {
        (self.at.0..self.at.0 + self.size.0).contains(&x) && (self.at.1..self.at.1 + self.size.1).contains(&y)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Click { at: (f64, f64), times: u32, right: bool },
    Drag { from: (f64, f64), to: (f64, f64) },
    Scroll { at: (f64, f64), down: i32, right: i32 },
    Type(String),
    Press { key: String, held: keys::Held },
}

/// What the system can do. Another one stands in for it in tests, so that none of them moves a real mouse.
pub trait Screen: Send + Sync {
    /// Whether the person allowed Kinwire to see windows, and to use mouse and keyboard.
    fn allowed(&self) -> (bool, bool);
    /// Has the system ask for both.
    fn ask_leave(&self);
    fn apps(&self) -> Vec<App>;
    /// From the front to the back.
    fn windows(&self) -> Vec<Window>;
    fn picture(&self, window: &Window, size: (u32, u32)) -> Result<Vec<u8>>;
    /// The app that gets the keys now.
    fn front(&self) -> Option<String>;
    /// Opens it if it is not open.
    fn bring(&self, app: &str) -> Result<()>;
    /// The app that a click there would reach, if that is known.
    fn under(&self, at: (f64, f64)) -> Option<App>;
    /// Seconds since anything was pressed or moved.
    fn idle(&self) -> f64;
    /// A password is being typed somewhere.
    fn secret(&self) -> bool;
    fn act(&self, act: &Act) -> Result<()>;
}

/// How much an agent can ever do with an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    Nothing,
    Look,
    All,
}

/// By the id of an app. What keeps secrets or sets the rules of the computer is for nobody but the person. Where anything typed is a
/// command, an agent would get around what it has to ask for elsewhere, and a browser is signed in to everything.
fn reach_of(id: &str) -> Reach {
    let id = id.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|one| id.contains(one));
    match () {
        _ if id.is_empty() => Reach::Nothing,
        _ if has(&[
            "kinwire",
            "systempreferences",
            "systemsettings",
            "keychain",
            "com.apple.passwords",
            "1password",
            "bitwarden",
            "lastpass",
            "dashlane",
            "keepass",
            "enpass",
            "nordpass",
            "protonpass",
            "proton.pass",
            "authenticator",
            "authy",
            "securityagent",
            "loginwindow",
            "wallet",
            "ledger",
            "com.apple.dock",
            "controlcenter",
            "systemuiserver",
            "notificationcenter",
            "installer",
            "screensharing",
            "remotedesktop",
        ]) =>
        {
            Reach::Nothing
        }
        _ if has(&[
            "terminal",
            "iterm",
            "warp",
            "ghostty",
            "alacritty",
            "kitty",
            "wezterm",
            "hyper",
            "tabby",
            "vscode",
            "vscodium",
            "visualstudio",
            "cursor",
            "todesktop",
            "windsurf",
            "dev.zed",
            "jetbrains",
            "sublimetext",
            "com.apple.dt.",
            "scripteditor",
            "automator",
            "shortcuts",
            "claude",
            "com.openai",
            "safari",
            "chrome",
            "chromium",
            "firefox",
            "zen-browser",
            "edgemac",
            "brave",
            "thebrowser",
            "opera",
            "vivaldi",
            "duckduckgo",
            "orion",
        ]) =>
        {
            Reach::Look
        }
        _ => Reach::All,
    }
}

/// Keys that would leave the app, lock the computer or take a picture of everything.
fn leaves(key: &str, held: &keys::Held) -> bool {
    let key = key.to_lowercase();
    let is = |all: &[&str]| all.contains(&key.as_str());
    held.command && is(&["tab", " ", "space", "`", "h", "m"])
        || held.command && held.alt && is(&["escape", "esc", "d"])
        || held.command && held.shift && is(&["q", "3", "4", "5", "6"])
        || held.command && held.control && is(&["q", "f"])
        || held.control && key.starts_with("arrow")
        || held.control && is(&[" ", "space"])
        || key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok()
}

/// What the last picture of a session showed, as places in it only count for that.
#[derive(Debug, Clone)]
struct Seen {
    app: App,
    window: Window,
    /// From the picture to the screen.
    scale: f64,
}

#[derive(Default)]
struct Session {
    /// The apps it may use, by their id.
    may: BTreeMap<String, (String, Reach)>,
    /// What the person said to one they were asked about, until the agent hears of it.
    said: HashMap<String, Option<String>>,
    seen: Option<Seen>,
}

/// What the window hears.
pub enum Told {
    /// The person is asked whether this session may use an app.
    Asks(Box<Ask>),
    /// What it may use is different now.
    Changed,
}

struct Inner {
    on: AtomicBool,
    screen: Option<Box<dyn Screen>>,
    sessions: Mutex<HashMap<String, Session>>,
    /// When an agent did something last, as the system counts that like something the person did.
    acted: Mutex<Option<Instant>>,
    /// There is one mouse.
    turn: tokio::sync::Mutex<()>,
    tell: UnboundedSender<(String, Told)>,
    /// Shorter in tests.
    patience: Duration,
}

#[derive(Clone)]
pub struct Desk(Arc<Inner>);

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a question is one of these, and for which app.
pub fn asked_for(ask: &Ask) -> Option<&str> {
    ask.raw["kinwire_computer"].as_str()
}

fn text(what: impl Into<String>) -> Answer {
    Answer { text: what.into(), ..Answer::default() }
}

impl Desk {
    pub fn new(tell: UnboundedSender<(String, Told)>) -> Self {
        #[cfg(target_os = "macos")]
        let screen: Option<Box<dyn Screen>> = Some(Box::new(mac::Mac));
        #[cfg(not(target_os = "macos"))]
        let screen: Option<Box<dyn Screen>> = None;
        Self::with(screen, tell, PATIENCE)
    }

    pub fn with(screen: Option<Box<dyn Screen>>, tell: UnboundedSender<(String, Told)>, patience: Duration) -> Self {
        Self(Arc::new(Inner {
            on: AtomicBool::new(false),
            screen,
            sessions: Mutex::default(),
            acted: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
            tell,
            patience,
        }))
    }

    pub fn is_on(&self) -> bool {
        self.0.screen.is_some() && self.0.on.load(Ordering::Relaxed)
    }

    /// Off, every session loses what it was allowed.
    pub fn set_on(&self, on: bool) {
        self.0.on.store(on, Ordering::Relaxed);
        if !on {
            lock(&self.0.sessions).clear();
        }
    }

    pub fn allowed(&self) -> (bool, bool) {
        self.0.screen.as_ref().map_or((false, false), |s| s.allowed())
    }

    pub fn ask_leave(&self) {
        if let Some(screen) = &self.0.screen {
            screen.ask_leave();
        }
    }

    /// The apps this session may use, and how.
    pub fn used_by(&self, talk: &str) -> Vec<(String, Reach)> {
        lock(&self.0.sessions).get(talk).map(|s| s.may.values().cloned().collect()).unwrap_or_default()
    }

    /// Takes everything back that it was allowed. What it is doing right now is the last of it.
    pub fn stop(&self, talk: &str) {
        if lock(&self.0.sessions).remove(talk).is_some_and(|s| !s.may.is_empty()) {
            let _ = self.0.tell.send((talk.into(), Told::Changed));
        }
    }

    /// What the person said to the question for this app.
    pub fn answer(&self, talk: &str, ask: &Ask, reply: &Reply) {
        let Some(id) = asked_for(ask) else { return };
        let name = ask.raw["name"].as_str().unwrap_or(id).to_string();
        {
            let mut all = lock(&self.0.sessions);
            let session = all.entry(talk.into()).or_default();
            match reply {
                Reply::Yes | Reply::Always if self.is_on() => {
                    session.may.insert(id.into(), (name, reach_of(id)));
                    session.said.insert(id.into(), None);
                }
                Reply::No(words) => drop(session.said.insert(id.into(), Some(words.clone()))),
                _ => drop(session.said.insert(id.into(), Some(String::new()))),
            }
        }
        let _ = self.0.tell.send((talk.into(), Told::Changed));
    }

    /// Does what an agent wants. That can take a moment, and the system is asked where nothing else waits for it.
    pub async fn call(&self, wanted: &Wanted) -> Answer {
        let tool = wanted.tool.strip_prefix(crate::operate::WAY).unwrap_or_default();
        let done = async {
            ensure!(self.is_on(), "Your user has turned computer use off, in the settings of Kinwire");
            match tool {
                "apps" => self.lists(&wanted.talk).await,
                "use_app" => self.asks(&wanted.talk, &wanted.with).await,
                "look" => self.looks(&wanted.talk, &wanted.with).await,
                _ => self.does(&wanted.talk, tool, &wanted.with).await,
            }
        };
        done.await.unwrap_or_else(|error: anyhow::Error| Answer { text: format!("{error:#}"), failed: true, picture: None })
    }

    /// Asks the system beside everything else.
    async fn system<T: Send + 'static>(&self, work: impl FnOnce(&dyn Screen) -> T + Send + 'static) -> Result<T> {
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || inner.screen.as_deref().map(work)).await?.context("This only works on a Mac so far")
    }

    async fn lists(&self, talk: &str) -> Result<Answer> {
        let apps = self.system(|s| s.apps()).await?;
        let may = lock(&self.0.sessions).get(talk).map(|s| s.may.clone()).unwrap_or_default();
        let lines = apps.iter().filter_map(|app| {
            let now = match (reach_of(&app.id), may.contains_key(&app.id)) {
                (Reach::Nothing, _) => return None,
                (Reach::All, true) => "you may use it",
                (Reach::Look, true) => "you may look at it",
                (Reach::All, false) => "ask with `use_app`",
                (Reach::Look, false) => "ask with `use_app`, only to look at it",
            };
            Some(format!("- {} ({}): {now}", guard::quotable(&app.name, 60), app.id))
        });
        Ok(text(format!("Open right now:\n{}", lines.collect::<Vec<_>>().join("\n"))))
    }

    /// The app with this name or id, also one that is not open, if it is named by its id.
    async fn find(&self, wanted: &str) -> Result<App> {
        let wanted = wanted.trim().to_string();
        ensure!(!wanted.is_empty(), "Say which app");
        let apps = self.system(|s| s.apps()).await?;
        let same = |a: &&App| a.id.eq_ignore_ascii_case(&wanted) || a.name.eq_ignore_ascii_case(&wanted);
        if let Some(app) = apps.iter().find(same) {
            return Ok(app.clone());
        }
        let is_id = wanted.contains('.') && wanted.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        ensure!(
            is_id && !wanted.starts_with('-'),
            "No app called {} is open. `apps` lists them. One that is not open is named by its id, such as com.apple.TextEdit",
            guard::quotable(&wanted, 60)
        );
        Ok(App { id: wanted.clone(), name: wanted, pid: 0 })
    }

    async fn asks(&self, talk: &str, with: &Value) -> Result<Answer> {
        let app = self.find(with["app"].as_str().unwrap_or_default()).await?;
        let reach = reach_of(&app.id);
        ensure!(
            reach != Reach::Nothing,
            "Kinwire lets no agent use {}. Ask your user to do that part themselves",
            guard::quotable(&app.name, 60)
        );
        let (sees, acts) = self.system(|s| s.allowed()).await?;
        ensure!(
            sees && (acts || reach == Reach::Look),
            "The Mac does not allow Kinwire to do that yet. Ask your user to open the settings of Kinwire, under Window, and allow it at \
             “Computer use”"
        );
        let why = guard::one_line(with["why"].as_str().unwrap_or_default(), 300);
        ensure!(!why.is_empty(), "Say why, as your user decides by that");
        let may = |desk: &Self| lock(&desk.0.sessions).get(talk).is_some_and(|s| s.may.contains_key(&app.id));
        if !may(self) {
            lock(&self.0.sessions).entry(talk.into()).or_default().said.remove(&app.id);
            let _ = self.0.tell.send((talk.into(), Told::Asks(Box::new(question(&app, reach, &why)))));
            let until = Instant::now() + self.0.patience;
            let said = loop {
                let said = lock(&self.0.sessions).get_mut(talk).and_then(|s| s.said.remove(&app.id));
                if said.is_some() || Instant::now() > until || !self.is_on() {
                    break said;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            match said {
                Some(None) => {}
                Some(Some(words)) if words.is_empty() => {
                    bail!("Your user said no. Go on without this app, or ask what to do instead")
                }
                Some(Some(words)) => bail!("Your user said no, and wrote: {words}"),
                // An answer that comes after that counts the next time.
                None if may(self) => {}
                None => bail!(
                    "Your user has not answered yet. They see the question in Kinwire. Ask again in a while, or do something else"
                ),
            }
        }
        let id = app.id.clone();
        self.system(move |s| s.bring(&id)).await??;
        Ok(text(match reach {
            Reach::All => format!("You may use {} in this session. `look` at it first", app.name),
            _ => format!("You may look at {} in this session, and not click or type in it", app.name),
        }))
    }

    /// The app, if this session may do as much with it.
    fn may(&self, talk: &str, id: &str, least: Reach) -> Result<()> {
        let all = lock(&self.0.sessions);
        let known = all.get(talk).and_then(|s| s.may.get(id));
        let Some((name, reach)) = known else { bail!("Your user has not allowed that app in this session. Ask with `use_app`") };
        ensure!(*reach >= least, "You may only look at {name}, and not click or type in it");
        Ok(())
    }

    async fn looks(&self, talk: &str, with: &Value) -> Result<Answer> {
        let app = self.find(with["app"].as_str().unwrap_or_default()).await?;
        self.may(talk, &app.id, Reach::Look)?;
        ensure!(app.pid != 0, "{} is not open. `use_app` opens it", app.name);
        let pid = app.pid;
        let all: Vec<Window> = self.system(move |s| s.windows().into_iter().filter(|w| w.pid == pid).collect()).await?;
        let number = with["window"].as_u64().map_or(0, |n| (n as usize).saturating_sub(1));
        let Some(window) = all.get(number).cloned() else {
            bail!(
                "{}",
                if all.is_empty() {
                    "It has no window on the screen right now. `use_app` brings it to the front"
                } else {
                    "There is no window with that number"
                }
            );
        };
        let scale = (window.size.0.max(window.size.1) / LONGEST).max(1.0);
        let size = ((window.size.0 / scale).round().max(1.0) as u32, (window.size.1 / scale).round().max(1.0) as u32);
        let of = window.clone();
        let png = self.system(move |s| s.picture(&of, size)).await??;
        // It can have been taken back while the picture was made.
        self.may(talk, &app.id, Reach::Look)?;
        let lines = all.iter().enumerate().map(|(n, w)| {
            let title =
                if w.title.is_empty() { "without a name".into() } else { format!("“{}”", guard::quotable(&w.title, 80)) };
            format!("{}. {title}{}", n + 1, if n == number { ", in the picture" } else { "" })
        });
        let words = format!(
            "{}, {} by {}. Its windows, with names that others can have written:\n{}",
            app.name,
            size.0,
            size.1,
            lines.take(20).collect::<Vec<_>>().join("\n")
        );
        if let Some(session) = lock(&self.0.sessions).get_mut(talk) {
            session.seen = Some(Seen { app, window, scale });
        }
        Ok(Answer { text: words, picture: Some(data_encoding::BASE64.encode(&png)), failed: false })
    }

    /// Waits until the person leaves mouse and keyboard alone, and not for long.
    async fn waits_for_person(&self) -> Result<()> {
        let until = Instant::now() + self.0.patience.min(Duration::from_secs(8));
        loop {
            let idle = self.system(|s| s.idle()).await?;
            // What an agent did counts as well, so only something after that was the person.
            let own = lock(&self.0.acted).map_or(f64::MAX, |at| at.elapsed().as_secs_f64());
            if idle >= AT_IT || idle + 0.5 >= own {
                return Ok(());
            }
            ensure!(
                Instant::now() < until,
                "Your user is using the computer right now, and comes first. Wait a while, or ask them"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn does(&self, talk: &str, tool: &str, with: &Value) -> Result<Answer> {
        let _turn = self.0.turn.lock().await;
        let seen = lock(&self.0.sessions).get(talk).and_then(|s| s.seen.clone());
        let seen = seen.context("Take a picture with `look` first")?;
        self.may(talk, &seen.app.id, Reach::All)?;
        let number = |key: &str| with[key].as_f64().filter(|n| n.is_finite());
        let place = |x: &str, y: &str| -> Result<(f64, f64)> {
            let (x, y) = number(x).zip(number(y)).context("Say where, as a place in the last picture")?;
            let at = (seen.window.at.0 + x * seen.scale, seen.window.at.1 + y * seen.scale);
            ensure!(x >= 0.0 && y >= 0.0 && seen.window.holds(at), "That is outside of the picture");
            Ok(at)
        };
        let times = with["times"].as_u64().unwrap_or(1);
        let act = match tool {
            "click" => Act::Click { at: place("x", "y")?, times: times.clamp(1, 3) as u32, right: with["right"] == true },
            "drag" => Act::Drag { from: place("x", "y")?, to: place("to_x", "to_y")? },
            "scroll" => {
                let far = |key: &str| number(key).unwrap_or_default().clamp(-5000.0, 5000.0) as i32;
                Act::Scroll { at: place("x", "y")?, down: far("down"), right: far("right") }
            }
            "type" => {
                let text = with["text"].as_str().unwrap_or_default();
                ensure!(!text.is_empty(), "There is nothing to type");
                ensure!(text.chars().count() <= MOST_TEXT, "That is too much at once. Type it in parts");
                Act::Type(text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
            }
            "press" => {
                let (key, held) = keys::parse(with["key"].as_str().unwrap_or_default()).context("There is no such key")?;
                ensure!(!leaves(&key, &held), "That key does something outside of the app, so it is for your user");
                Act::Press { key, held }
            }
            _ => bail!("There is no such tool"),
        };
        self.waits_for_person().await?;
        let (id, app) = (seen.app.id.clone(), seen.app.name.clone());
        let bring = id.clone();
        self.system(move |s| {
            if s.front().as_deref() != Some(bring.as_str()) {
                s.bring(&bring)?;
            }
            let until = Instant::now() + Duration::from_secs(3);
            while s.front().as_deref() != Some(bring.as_str()) {
                ensure!(Instant::now() < until, "It did not come to the front, so nothing was done");
                std::thread::sleep(Duration::from_millis(50));
            }
            anyhow::Ok(())
        })
        .await??;
        let repeats = if tool == "press" { times.clamp(1, 50) } else { 1 };
        for _ in 0..repeats {
            // Each time, as the person can take it back or turn to something else in the middle.
            ensure!(self.is_on(), "Your user has turned computer use off");
            self.may(talk, &id, Reach::All)?;
            self.waits_for_person().await?;
            let (act, seen, id) = (act.clone(), seen.clone(), id.clone());
            self.system(move |s| safely(s, &seen, &id, &act)).await??;
            *lock(&self.0.acted) = Some(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        *lock(&self.0.acted) = Some(Instant::now());
        Ok(text(format!("Done in {app}. `look` to see what came of it")))
    }
}

/// Does it, if it reaches nothing but that app. Everything is looked at right before, as it can have changed since the picture.
fn safely(screen: &dyn Screen, seen: &Seen, id: &str, act: &Act) -> Result<()> {
    ensure!(screen.front().as_deref() == Some(id), "Another app is in front now, so nothing was done. Look again");
    let places = match act {
        Act::Click { at, .. } | Act::Scroll { at, .. } => vec![*at],
        Act::Drag { from, to } => vec![*from, *to],
        Act::Type(_) | Act::Press { .. } => {
            ensure!(!screen.secret(), "This is a field for a password. Ask your user to type it themselves");
            Vec::new()
        }
    };
    if !places.is_empty() {
        let now = screen.windows().into_iter().find(|w| w.id == seen.window.id);
        let same = now.is_some_and(|w| w.at == seen.window.at && w.size == seen.window.size);
        ensure!(same, "The window has moved or changed since the picture. Look again");
    }
    for at in places {
        let under = screen.under(at);
        // Parts of an app, such as the dialog for its files, can be drawn by helpers of the system.
        let other = under.filter(|app| app.id != id && !is_helper(&app.id));
        if let Some(other) = other {
            bail!("{} is in front of that place, so nothing was done. Look again", guard::quotable(&other.name, 60));
        }
    }
    screen.act(act)
}

fn is_helper(id: &str) -> bool {
    matches!(
        id,
        "com.apple.appkit.xpc.openAndSavePanelService"
            | "com.apple.WebKit.WebContent"
            | "com.apple.ViewBridgeAuxiliary"
            | "com.apple.quicklook.QuickLookUIService"
            | "com.apple.inputmethod.EmojiFunctionRowItem"
            | "com.apple.CharacterPaletteIM"
    )
}

fn question(app: &App, reach: Reach, why: &str) -> Ask {
    let (title, what) = match reach {
        Reach::All => (
            format!("Let it use {}?", app.name),
            format!("It sees the windows of {} and uses them with your mouse and keyboard, as you could.", app.name),
        ),
        _ => (
            format!("Let it look at {}?", app.name),
            format!("It sees the windows of {}, and cannot click or type there.", app.name),
        ),
    };
    let care = match app.id.to_lowercase() {
        id if ["mail", "messages", "whatsapp", "slack", "discord", "telegram", "teams", "signal"]
            .iter()
            .any(|m| id.contains(m)) =>
        {
            "\nIt could read what others wrote to you, and write in your name."
        }
        id if id.contains("finder") => "\nIt could open, move and delete your files.",
        _ => "",
    };
    let detail =
        format!("{what}{care}\nThis counts for this session until you stop it or close Kinwire.\n\nWhy, in its words: {why}");
    Ask {
        id: json!(format!("kinwire-computer-{}", app.id)),
        title,
        detail,
        wants: Wants::Leave { always: false },
        raw: json!({ "kinwire_computer": app.id, "name": app.name }),
    }
}

/// A screen with one app that is only made up, for the window that is only tried.
#[cfg(feature = "gui-preview")]
struct Stage;

#[cfg(feature = "gui-preview")]
impl Screen for Stage {
    fn allowed(&self) -> (bool, bool) {
        (true, true)
    }
    fn ask_leave(&self) {}
    fn apps(&self) -> Vec<App> {
        vec![App { id: "com.example.notes".into(), name: "Notes".into(), pid: 7 }]
    }
    fn windows(&self) -> Vec<Window> {
        vec![Window { id: 1, pid: 7, title: "Plan".into(), at: (0.0, 0.0), size: (800.0, 600.0) }]
    }
    fn picture(&self, _: &Window, _: (u32, u32)) -> Result<Vec<u8>> {
        Ok(Vec::new())
    }
    fn front(&self) -> Option<String> {
        Some("com.example.notes".into())
    }
    fn bring(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn under(&self, _: (f64, f64)) -> Option<App> {
        None
    }
    fn idle(&self) -> f64 {
        60.0
    }
    fn secret(&self) -> bool {
        false
    }
    fn act(&self, _: &Act) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
impl Desk {
    /// Where there is no screen at all.
    pub fn none() -> Self {
        Self::with(None, tokio::sync::mpsc::unbounded_channel().0, PATIENCE)
    }
}

#[cfg(feature = "gui-preview")]
impl Desk {
    pub fn stage(tell: UnboundedSender<(String, Told)>) -> Self {
        Self::with(Some(Box::new(Stage)), tell, PATIENCE)
    }
}

impl Shell {
    pub(super) fn hear_desk(
        &mut self,
        mut told: UnboundedReceiver<(String, Told)>,
        window: &mut gpui_kit::Window,
        cx: &mut Cx<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            while let Some((talk, told)) = told.recv().await {
                let heard = reach(&this, cx, |this, _, cx| {
                    if let Told::Asks(ask) = told {
                        this.asks_for_app(&talk, *ask, cx);
                    }
                    this.on_each_side(Self::draw_again);
                    cx.notify();
                });
                if heard.await.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Beside the agent’s own questions, and told of in the same way.
    fn asks_for_app(&mut self, id: &str, ask: Ask, cx: &mut Cx<Self>) {
        let Some(talk) = self.chats.talk_mut(id) else { return };
        let asked = talk.asks.len();
        // It asks again for as long as nobody answers.
        match talk.asks.iter().position(|a| a.id == ask.id) {
            Some(at) => talk.asks[at] = ask,
            None => talk.asks.push(ask),
        }
        self.notify_away(id, false, asked, cx);
    }

    /// Above the place to write, while the open session may use something, with the way to end that.
    pub(super) fn desk_line(&self, cx: &mut Cx<Self>) -> Option<AnyElement> {
        let id = self.open_talk()?.thread.id.clone();
        let all = self.chats.desk.used_by(&id);
        if all.is_empty() {
            return None;
        }
        let names = |reach: Reach| {
            let those: Vec<&str> = all.iter().filter(|(_, r)| *r == reach).map(|(name, _)| name.as_str()).collect();
            (!those.is_empty()).then(|| those.join(" and "))
        };
        let words = match (names(Reach::All), names(Reach::Look)) {
            (Some(uses), Some(sees)) => format!("The agent can use {uses}, and look at {sees}"),
            (Some(uses), None) => format!("The agent can use {uses}"),
            (_, sees) => format!("The agent can look at {}", sees.unwrap_or_default()),
        };
        let stop = parts::text_button("stop-computer", "Take it back").icon(IconName::X);
        let stop = stop.on_click(cx.listener(move |this, _, _, cx| {
            this.chats.desk.stop(&id);
            cx.notify();
        }));
        let row = div().flex().items_center().gap_2().pl_4().pr_2().mb_2().min_h(px(30.0));
        let row = row.child(parts::lead(parts::icon(IconName::MousePointer2)));
        let row = row.child(div().id("uses-computer").flex_1().min_w_0().truncate().child(words).test_support()).child(stop);
        Some(row.into_any_element())
    }

    /// In the settings: what the Mac itself allows, once this is on.
    pub(super) fn desk_leave(&self, cx: &mut Cx<Self>) -> Option<AnyElement> {
        if !self.chats.desk.is_on() {
            return None;
        }
        let (sees, acts) = self.chats.desk.allowed();
        let (sign, words) = match (sees, acts) {
            (true, true) => (parts::Mark::Good, "The Mac allows it"),
            (false, _) => (parts::Mark::Waits, "The Mac does not let Kinwire see windows yet"),
            _ => (parts::Mark::Waits, "The Mac does not let Kinwire use mouse and keyboard yet"),
        };
        let ask = (!sees || !acts).then(|| {
            let button = parts::text_button("allow-computer", "Allow in System Settings…");
            button
                .tooltip("Turn Kinwire on under Screen Recording and under Accessibility. It may have to start again after that")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.chats.desk.ask_leave();
                    cx.notify();
                }))
        });
        let row = div().flex().items_center().gap_2().pl(px(24.0)).pb_2().child(parts::state(sign, words).flex_1()).children(ask);
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    /// A screen with two apps that are only made up, and what was done on it.
    struct Fake {
        done: Arc<Mutex<Vec<Act>>>,
        front: Mutex<String>,
        windows: Arc<Mutex<Vec<Window>>>,
        over: Arc<Mutex<Option<App>>>,
        idle: Arc<Mutex<f64>>,
        secret: Arc<AtomicBool>,
    }

    fn app(id: &str, name: &str, pid: i32) -> App {
        App { id: id.into(), name: name.into(), pid }
    }

    impl Screen for Fake {
        fn allowed(&self) -> (bool, bool) {
            (true, true)
        }
        fn ask_leave(&self) {}
        fn apps(&self) -> Vec<App> {
            vec![
                app("com.example.notes", "Notes", 7),
                app("com.apple.Terminal", "Terminal", 8),
                app("com.apple.systempreferences", "System Settings", 9),
            ]
        }
        fn windows(&self) -> Vec<Window> {
            lock(&self.windows).clone()
        }
        fn picture(&self, _: &Window, size: (u32, u32)) -> Result<Vec<u8>> {
            Ok(format!("{size:?}").into_bytes())
        }
        fn front(&self) -> Option<String> {
            Some(lock(&self.front).clone())
        }
        fn bring(&self, app: &str) -> Result<()> {
            *lock(&self.front) = app.into();
            Ok(())
        }
        fn under(&self, _: (f64, f64)) -> Option<App> {
            lock(&self.over).clone()
        }
        fn idle(&self) -> f64 {
            *lock(&self.idle)
        }
        fn secret(&self) -> bool {
            self.secret.load(Ordering::Relaxed)
        }
        fn act(&self, act: &Act) -> Result<()> {
            lock(&self.done).push(act.clone());
            Ok(())
        }
    }

    struct Try {
        desk: Desk,
        told: UnboundedReceiver<(String, Told)>,
        done: Arc<Mutex<Vec<Act>>>,
        windows: Arc<Mutex<Vec<Window>>>,
        over: Arc<Mutex<Option<App>>>,
        idle: Arc<Mutex<f64>>,
        secret: Arc<AtomicBool>,
    }

    impl Try {
        fn new() -> Self {
            let window = |id, pid| Window { id, pid, title: "Plan".into(), at: (100.0, 50.0), size: (2560.0, 1000.0) };
            let (done, windows) = (Arc::default(), Arc::new(Mutex::new(vec![window(1, 7), window(2, 8)])));
            let (over, idle, secret) = (Arc::default(), Arc::new(Mutex::new(60.0)), Arc::default());
            let (tell, told) = unbounded_channel();
            let front = Mutex::new("com.apple.finder".into());
            let fake = Fake {
                done: Arc::clone(&done),
                front,
                windows: Arc::clone(&windows),
                over: Arc::clone(&over),
                idle: Arc::clone(&idle),
                secret: Arc::clone(&secret),
            };
            let desk = Desk::with(Some(Box::new(fake)), tell, Duration::from_millis(400));
            desk.set_on(true);
            Self { desk, told, done, windows, over, idle, secret }
        }

        async fn does(&self, tool: &str, with: Value) -> Answer {
            self.desk.call(&Wanted { talk: "t-1".into(), tool: format!("computer/{tool}"), with }).await
        }

        async fn fails(&self, tool: &str, with: Value) -> String {
            let answer = self.does(tool, with.clone()).await;
            assert!(answer.failed, "{tool} {with}: {}", answer.text);
            answer.text
        }

        /// Asks for an app, and the person says this.
        async fn asks(&mut self, name: &str, reply: Reply) -> Answer {
            let desk = self.desk.clone();
            let wanted = wants(name);
            let (answer, ()) = tokio::join!(self.desk.call(&wanted), async {
                let Some((talk, Told::Asks(ask))) = self.told.recv().await else { panic!("nobody was asked") };
                desk.answer(&talk, &ask, &reply);
            });
            while self.told.try_recv().is_ok() {}
            answer
        }
    }

    fn wants(name: &str) -> Wanted {
        Wanted { talk: "t-1".into(), tool: "computer/use_app".into(), with: json!({ "app": name, "why": "To write the plan" }) }
    }

    #[tokio::test]
    async fn nothing_is_done_without_leave_for_that_app() {
        let mut t = Try::new();
        assert!(t.fails("look", json!({ "app": "Notes" })).await.contains("not allowed"));
        assert!(t.fails("click", json!({ "x": 1, "y": 1 })).await.contains("look"));
        assert!(t.asks("Notes", Reply::No("Use the file".into())).await.text.contains("Use the file"));
        assert!(t.fails("look", json!({ "app": "Notes" })).await.contains("not allowed"));
        // Without an answer it does not wait for ever, and what is said later counts the next time.
        assert!(t.desk.call(&wants("Notes")).await.text.contains("not answered"));
        let Some((_, Told::Asks(ask))) = t.told.recv().await else { panic!() };
        t.desk.answer("t-1", &ask, &Reply::Yes);
        assert!(!t.desk.call(&wants("Notes")).await.failed);

        let seen = t.does("look", json!({ "app": "notes" })).await;
        assert!(seen.text.contains("1280 by 500") && seen.picture.is_some(), "{}", seen.text);
        // Places in the picture are half as far apart as on the screen here.
        t.does("click", json!({ "x": 10, "y": 20, "times": 2 })).await;
        t.does("type", json!({ "text": "Hi\u{1b}[2K\nyou" })).await;
        assert_eq!(*lock(&t.done), [Act::Click { at: (120.0, 90.0), times: 2, right: false }, Act::Type("Hi[2K\nyou".into())]);
        // Another session has to ask for itself.
        let other = Wanted { talk: "t-2".into(), tool: "computer/look".into(), with: json!({ "app": "Notes" }) };
        assert!(t.desk.call(&other).await.failed);
        // Taken back, it is over at once.
        t.desk.stop("t-1");
        assert!(t.fails("type", json!({ "text": "more" })).await.contains("look"));
        assert!(t.desk.used_by("t-1").is_empty());
        t.desk.set_on(false);
        assert!(t.fails("apps", json!({})).await.contains("turned computer use off"));
        assert_eq!(lock(&t.done).len(), 2);
    }

    #[tokio::test]
    async fn some_apps_are_only_looked_at_and_others_never_used() {
        let mut t = Try::new();
        let list = t.does("apps", json!({})).await.text;
        assert!(list.contains("Notes") && list.contains("only to look") && !list.contains("System Settings"), "{list}");
        assert!(t.desk.call(&wants("System Settings")).await.text.contains("no agent"));
        assert!(t.told.try_recv().is_err(), "the person is not even asked");
        assert!(!t.asks("Terminal", Reply::Yes).await.failed);
        assert!(!t.does("look", json!({ "app": "Terminal" })).await.failed);
        for (tool, with) in
            [("type", json!({ "text": "rm" })), ("click", json!({ "x": 1, "y": 1 })), ("press", json!({ "key": "Enter" }))]
        {
            assert!(t.fails(tool, with).await.contains("only look"));
        }
        assert!(lock(&t.done).is_empty());
        for id in ["com.1password.1password", "com.apple.keychainaccess", "io.github.alternativelua.kinwire", ""] {
            assert_eq!(reach_of(id), Reach::Nothing, "{id}");
        }
        for id in
            ["com.google.Chrome", "com.microsoft.VSCode", "com.apple.Safari", "com.apple.dt.Xcode", "com.apple.ScriptEditor2"]
        {
            assert_eq!(reach_of(id), Reach::Look, "{id}");
        }
        assert_eq!(reach_of("com.apple.TextEdit"), Reach::All);
    }

    #[tokio::test]
    async fn the_person_comes_first_and_nothing_else_is_hit() {
        let mut t = Try::new();
        t.asks("Notes", Reply::Yes).await;
        t.does("look", json!({ "app": "Notes" })).await;
        let click = || json!({ "x": 5, "y": 5 });
        // They moved the mouse a second ago.
        *lock(&t.idle) = 1.0;
        assert!(t.fails("click", click()).await.contains("comes first"));
        *lock(&t.idle) = 60.0;
        // Something else lies over that place.
        *lock(&t.over) = Some(app("com.apple.dock", "Dock", 3));
        assert!(t.fails("click", click()).await.contains("Dock is in front"));
        *lock(&t.over) = Some(app("com.apple.appkit.xpc.openAndSavePanelService", "Open", 4));
        assert!(!t.does("click", click()).await.failed);
        // What the agent did itself is not the person.
        *lock(&t.idle) = 0.1;
        assert!(!t.does("click", click()).await.failed);
        *lock(&t.idle) = 60.0;
        t.secret.store(true, Ordering::Relaxed);
        assert!(t.fails("type", json!({ "text": "hunter2" })).await.contains("password"));
        t.secret.store(false, Ordering::Relaxed);
        for key in ["Cmd+Tab", "Cmd+Space", "Cmd+Shift+q", "Cmd+Shift+4", "F3", "Control+ArrowLeft"] {
            assert!(t.fails("press", json!({ "key": key })).await.contains("outside of the app"), "{key}");
        }
        assert!(!t.does("press", json!({ "key": "Cmd+s" })).await.failed);
        assert!(t.fails("click", json!({ "x": 5000, "y": 5 })).await.contains("outside of the picture"));
        lock(&t.windows)[0].at.0 += 1.0;
        assert!(t.fails("click", click()).await.contains("moved"));
        assert_eq!(lock(&t.done).len(), 3);
    }
}
