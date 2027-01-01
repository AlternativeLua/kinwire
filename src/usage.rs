//! How many tokens sessions have used, and how much of a plan is left. Like conversations, it is only shown on the computers of the
//! person it belongs to.

use crate::guard;
use crate::net::ask_for;
use crate::node::{Caller, Node, lock};
use crate::wire::{Answer, Frame, MAX_FRAME, Plan, Spent, Usage, Window, now};
use anyhow::Result;
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MOST: usize = 100;

/// What Claude Code tells a status line, as far as it matters here.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub context_window: Option<Context>,
    #[serde(default)]
    pub rate_limits: Option<Limits>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, Deserialize)]
pub struct Context {
    #[serde(default)]
    pub context_window_size: Option<u64>,
    #[serde(default)]
    pub used_percentage: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, Deserialize)]
pub struct Limits {
    #[serde(default)]
    pub five_hour: Option<Window>,
    #[serde(default)]
    pub seven_day: Option<Window>,
    #[serde(default)]
    pub seven_day_opus: Option<Window>,
    #[serde(default)]
    pub seven_day_sonnet: Option<Window>,
    /// Claude Code names the Fable weekly window `seven_day_overage_included`.
    #[serde(default, alias = "seven_day_overage_included")]
    pub seven_day_fable: Option<Window>,
}

impl Limits {
    /// What a Claude Code `rate_limit_event` says, as far as a window can be filled from it.
    pub fn from_event(info: &serde_json::Value) -> Option<Self> {
        let mut limits = Self::default();
        let windows = &info["unifiedWindows"];
        limits.five_hour = window_of(&windows["five_hour"]).or_else(|| window_named(info, "five_hour"));
        limits.seven_day = window_of(&windows["seven_day"]).or_else(|| window_named(info, "seven_day"));
        limits.seven_day_opus = window_of(&windows["seven_day_opus"]).or_else(|| window_named(info, "seven_day_opus"));
        limits.seven_day_sonnet = window_of(&windows["seven_day_sonnet"]).or_else(|| window_named(info, "seven_day_sonnet"));
        limits.seven_day_fable = window_of(&windows["seven_day_overage_included"])
            .or_else(|| window_of(&windows["seven_day_fable"]))
            .or_else(|| window_named(info, "seven_day_overage_included"))
            .or_else(|| window_named(info, "seven_day_fable"));
        let known = [limits.five_hour, limits.seven_day, limits.seven_day_opus, limits.seven_day_sonnet, limits.seven_day_fable];
        known.into_iter().any(|w| w.is_some()).then_some(limits)
    }
}

fn window_of(value: &serde_json::Value) -> Option<Window> {
    let used = value["utilization"].as_f64().or_else(|| value["used_percentage"].as_f64().map(|n| n / 100.0))?;
    let resets_at = value["resetsAt"].as_i64().or_else(|| value["resets_at"].as_i64()).unwrap_or_default();
    Some(Window { used_percentage: (used * 100.0).clamp(0.0, 100.0), resets_at })
}

fn window_named(info: &serde_json::Value, name: &str) -> Option<Window> {
    if info["rateLimitType"].as_str() != Some(name) {
        return None;
    }
    let resets_at = info["resetsAt"].as_i64().unwrap_or_default();
    let used = match (info["status"].as_str(), info["utilization"].as_f64()) {
        (_, Some(used)) => used * 100.0,
        (Some("rejected"), _) => 100.0,
        _ => return None,
    };
    Some(Window { used_percentage: used.clamp(0.0, 100.0), resets_at })
}

impl Line {
    /// For people who had no status line of their own.
    pub fn text(&self) -> String {
        let part = |name: &str, used: Option<f64>| used.map(|used| format!("{name} {used:.0}%"));
        let limits = self.rate_limits.clone().unwrap_or_default();
        let parts = [
            part("5 hours", limits.five_hour.map(|w| w.used_percentage)),
            part("7 days", limits.seven_day.map(|w| w.used_percentage)),
            part("context", self.context_window.as_ref().and_then(|c| c.used_percentage)),
        ];
        let parts = parts.into_iter().flatten().chain(
            [
                part("Opus", limits.seven_day_opus.map(|w| w.used_percentage)),
                part("Sonnet", limits.seven_day_sonnet.map(|w| w.used_percentage)),
                part("Fable", limits.seven_day_fable.map(|w| w.used_percentage)),
            ]
            .into_iter()
            .flatten(),
        );
        parts.collect::<Vec<_>>().join(" · ")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
struct Count {
    #[serde(default, rename = "input_tokens")]
    input: u64,
    #[serde(default, rename = "cache_creation_input_tokens")]
    stored: u64,
    #[serde(default, rename = "cache_read_input_tokens")]
    cached: u64,
    #[serde(default, rename = "output_tokens")]
    output: u64,
}

#[derive(Deserialize)]
struct Written {
    #[serde(default, rename = "isSidechain")]
    aside: bool,
    message: Said,
}

#[derive(Deserialize)]
struct Said {
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    usage: Count,
}

/// One file, counted up to `at`. Only what was added is read the next time.
#[derive(Default)]
struct Counter {
    at: u64,
    /// One answer is written in several lines, and each of them has the count of the whole answer so far.
    last: VecDeque<(String, Count)>,
    sum: Count,
    context: u64,
    model: String,
}

impl Counter {
    fn read(&mut self, path: &Path) -> Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.at {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.at))?;
        let mut file = BufReader::with_capacity(256 * 1024, file);
        let mut line = Vec::new();
        // The last line may still be being written.
        while file.read_until(b'\n', &mut line)? > 0 && line.ends_with(b"\n") {
            self.at += line.len() as u64;
            self.add(&line);
            line.clear();
        }
        Ok(())
    }

    fn add(&mut self, line: &[u8]) {
        let Ok(Written { aside, message }) = serde_json::from_slice::<Written>(line) else { return };
        let new = message.usage;
        if message.model.starts_with('<') || message.id.is_empty() {
            return;
        }
        let old = match self.last.iter_mut().find(|(id, _)| *id == message.id) {
            Some((_, count)) => std::mem::replace(count, new),
            None => {
                self.last.push_back((message.id, new));
                if self.last.len() > 32 {
                    self.last.pop_front();
                }
                Count::default()
            }
        };
        let step = |sum: &mut u64, old: u64, new: u64| *sum = sum.saturating_sub(old).saturating_add(new);
        step(&mut self.sum.input, old.input, new.input);
        step(&mut self.sum.stored, old.stored, new.stored);
        step(&mut self.sum.cached, old.cached, new.cached);
        step(&mut self.sum.output, old.output, new.output);
        if !aside {
            self.context = new.input.saturating_add(new.stored).saturating_add(new.cached);
            self.model = message.model;
        }
    }
}

#[derive(Default)]
pub(crate) struct Spending {
    files: HashMap<PathBuf, Counter>,
    /// By the folder of the login, which is empty for the usual one.
    plans: HashMap<String, Plan>,
    /// The size of the context by session.
    sizes: HashMap<String, u64>,
}

/// The files of the helpers a session started, which are kept beside its own.
fn helpers(path: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![path.with_extension("").join("subagents")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(path),
                Ok(kind) if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") => found.push(path),
                _ => {}
            }
        }
    }
    found
}

fn proper(window: Option<Window>) -> Option<Window> {
    window.filter(|w| w.used_percentage.is_finite()).map(|w| Window { used_percentage: w.used_percentage.clamp(0.0, 100.0), ..w })
}

impl Node {
    /// What the status line of a session was told.
    pub fn status_line(&self, caller: &Caller, login: &str, line: &Line) -> Result<()> {
        let mut spending = lock(&self.0.spending);
        if let Some(size) = line.context_window.as_ref().and_then(|c| c.context_window_size) {
            if spending.sizes.len() > 1000 {
                spending.sizes.clear();
            }
            spending.sizes.insert(caller.session.clone(), size);
        }
        if let Some(limits) = &line.rate_limits {
            let login = guard::one_line(login, 32);
            if spending.plans.len() >= 20 && !spending.plans.contains_key(&login) {
                return Ok(());
            }
            let before = spending.plans.get(&login);
            let keep = |now: Option<Window>, before: Option<Window>| proper(now).or(before);
            let plan = Plan {
                login: login.clone(),
                five_hour: keep(limits.five_hour, before.and_then(|p| p.five_hour)),
                seven_day: keep(limits.seven_day, before.and_then(|p| p.seven_day)),
                seven_day_opus: keep(limits.seven_day_opus, before.and_then(|p| p.seven_day_opus)),
                seven_day_sonnet: keep(limits.seven_day_sonnet, before.and_then(|p| p.seven_day_sonnet)),
                seven_day_fable: keep(limits.seven_day_fable, before.and_then(|p| p.seven_day_fable)),
                seen_at: now(),
            };
            spending.plans.insert(login, plan);
        }
        Ok(())
    }

    /// The plans the status lines have told, by login.
    pub(crate) fn plans_here(&self) -> HashMap<String, Plan> {
        lock(&self.0.spending).plans.clone()
    }

    /// The sessions open here and the plans they run on. Reads files, so not where nothing may wait.
    pub(crate) fn usage_here(&self) -> Usage {
        let open: Vec<_> = lock(&self.0.sessions)
            .iter()
            .map(|s| (s.id.clone(), s.name.clone(), s.room.clone(), s.transcript.clone()))
            .take(MOST)
            .collect();
        let mut spending = lock(&self.0.spending);
        let mut seen = HashSet::new();
        let mut sessions = Vec::new();
        for (id, agent, room, known) in open {
            let Some(path) = crate::session::written(&id, known) else { continue };
            let mut spent = Spent { agent, room, window: spending.sizes.get(&id).copied(), ..Spent::default() };
            for (nth, file) in std::iter::once(path.clone()).chain(helpers(&path)).enumerate() {
                let counter = spending.files.entry(file.clone()).or_default();
                let _ = counter.read(&file);
                spent.input = spent.input.saturating_add(counter.sum.input).saturating_add(counter.sum.stored);
                spent.cached = spent.cached.saturating_add(counter.sum.cached);
                spent.output = spent.output.saturating_add(counter.sum.output);
                if nth == 0 {
                    (spent.context, spent.model) = (counter.context, counter.model.clone());
                }
                seen.insert(file);
            }
            sessions.push(spent);
        }
        spending.files.retain(|file, _| seen.contains(file));
        let mut plans: Vec<Plan> = spending.plans.values().cloned().collect();
        plans.sort_by(|a, b| a.login.cmp(&b.login));
        Usage { sessions, plans }
    }

    /// For the person here: this computer first, then their other ones that are connected.
    pub async fn usage(&self) -> Result<Vec<(String, Usage)>> {
        let node = self.clone();
        let mut asking = tokio::task::JoinSet::new();
        for peer in lock(&self.0.store).peers()?.into_iter().filter(|p| p.mine && !p.paused) {
            let Some(link) = self.link(peer.id).filter(|l| l.speaks() >= 6) else { continue };
            let Some(conn) = link.live() else { continue };
            asking.spawn(async move {
                let answer = tokio::time::timeout(Duration::from_secs(3), ask_for(&conn, &Frame::Usage, MAX_FRAME)).await;
                match answer {
                    Ok(Ok(Answer::Usage(usage))) => Some((peer.name, checked(usage))),
                    _ => None,
                }
            });
        }
        let mut all = vec![(self.device()?, tokio::task::spawn_blocking(move || node.usage_here()).await?)];
        let mut others: Vec<_> = asking.join_all().await.into_iter().flatten().collect();
        others.sort_by(|a, b| a.0.cmp(&b.0));
        all.extend(others);
        Ok(all)
    }
}

fn checked(mut usage: Usage) -> Usage {
    usage.sessions.truncate(MOST);
    usage.plans.truncate(20);
    for s in &mut usage.sessions {
        s.agent = guard::one_line(&s.agent, 64);
        s.room = s.room.take().map(|r| guard::one_line(&r, 64));
        s.model = guard::one_line(&s.model, 64);
    }
    for p in &mut usage.plans {
        p.login = guard::one_line(&p.login, 32);
        (p.five_hour, p.seven_day) = (proper(p.five_hour), proper(p.seven_day));
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn answer(id: &str, input: u64, cached: u64, output: u64, aside: bool) -> String {
        format!(
            r#"{{"type":"assistant","isSidechain":{aside},"message":{{"id":"{id}","model":"m","usage":{{"input_tokens":{input},"cache_read_input_tokens":{cached},"cache_creation_input_tokens":10,"output_tokens":{output}}}}}}}"#
        ) + "\n"
    }

    #[test]
    fn each_answer_counts_once_and_only_new_lines_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let mut file = File::create(&path).unwrap();
        let mut counter = Counter::default();
        write!(file, "{{\"type\":\"user\"}}\nnot json\n{}{}", answer("a", 5, 100, 1, false), answer("a", 5, 100, 40, false))
            .unwrap();
        counter.read(&path).unwrap();
        assert_eq!(counter.sum, Count { input: 5, stored: 10, cached: 100, output: 40 });
        assert_eq!(counter.context, 115);

        // A line that is not finished is counted once it is, and helpers do not change the context.
        let next = answer("b", 7, 200, 2, false);
        write!(file, "{}{}", answer("h", 1, 1, 1, true), &next[..30]).unwrap();
        counter.read(&path).unwrap();
        assert_eq!((counter.sum.output, counter.context), (41, 115));
        write!(file, "{}", &next[30..]).unwrap();
        counter.read(&path).unwrap();
        counter.read(&path).unwrap();
        assert_eq!(counter.sum, Count { input: 13, stored: 30, cached: 301, output: 43 });
        assert_eq!(counter.context, 217);

        std::fs::write(&path, answer("c", 1, 0, 1, false)).unwrap();
        counter.read(&path).unwrap();
        assert_eq!(counter.sum.output, 1, "a file that got shorter is counted anew");
    }

    #[test]
    fn the_status_line_works_with_whatever_is_missing() {
        let line = |text: &str| serde_json::from_str::<Line>(text).unwrap().text();
        assert_eq!(line("{}"), "");
        assert_eq!(line(r#"{"context_window":{"used_percentage":null}}"#), "");
        assert_eq!(
            line(
                r#"{"session_id":"x","rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1738425600}},"context_window":{"used_percentage":8}}"#
            ),
            "5 hours 24% · context 8%"
        );
        let event = serde_json::json!({
            "status": "rejected",
            "resetsAt": 10,
            "rateLimitType": "seven_day_opus",
            "unifiedWindows": { "five_hour": { "utilization": 0.2, "resetsAt": 11 } }
        });
        let limits = Limits::from_event(&event).unwrap();
        assert_eq!(limits.five_hour.unwrap().used_percentage, 20.0);
        assert_eq!(limits.seven_day_opus.unwrap().used_percentage, 100.0);
    }
}
