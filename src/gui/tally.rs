//! Counts what was used and done, day by day, from what Claude Code wrote down of its sessions. That can be many gigabytes, so each
//! file is read once, and after that only what is new in it. Nothing of what was said is kept, only numbers.

use crate::home::private;
use anyhow::{Context as _, Result};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead as _, BufReader, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts up when something is counted in another way, as everything is read again then.
const VERSION: u32 = 1;
const MINUTES: usize = 24 * 60;
/// With a longer break than this, nobody was at work in between.
const BREAK: i64 = 5;

/// Days since 1970, where this computer is.
pub type Date = i32;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    /// Read again from what was sent before.
    pub cached: u64,
    /// Kept for that.
    pub written: u64,
    pub output: u64,
    /// What they would cost with a key.
    pub dollars: f64,
}

impl Tokens {
    pub fn all(&self) -> u64 {
        self.input + self.cached + self.written + self.output
    }

    pub fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.written += other.written;
        self.output += other.output;
        self.dollars += other.dollars;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    pub models: BTreeMap<String, Tokens>,
    pub added: u64,
    pub removed: u64,
    /// A bit for each minute in which something was done. Sessions beside each other count once.
    minutes: Vec<u64>,
}

impl Day {
    pub(super) fn mark(&mut self, minute: usize) {
        self.minutes.resize(MINUTES.div_ceil(64), 0);
        if let Some(part) = self.minutes.get_mut(minute / 64) {
            *part |= 1 << (minute % 64);
        }
    }

    pub fn minutes(&self) -> u64 {
        self.minutes.iter().map(|m| u64::from(m.count_ones())).sum()
    }

    pub fn tokens(&self) -> Tokens {
        self.models.values().fold(Tokens::default(), |mut all, one| {
            all.add(one);
            all
        })
    }
}

/// How far a file was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
struct Mark {
    read: u64,
    /// The minute of the last thing in it.
    last: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    version: u32,
    files: HashMap<String, Mark>,
    pub days: BTreeMap<Date, Day>,
    /// Where sessions worked, for what git knows of these.
    pub folders: BTreeSet<PathBuf>,
    /// Messages that were counted, as the same one stands in every session that went on from it.
    #[serde(with = "short")]
    seen: HashSet<u64>,
}

/// Many numbers as one text, which is a lot shorter than each by itself.
mod short {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use std::collections::HashSet;

    pub fn serialize<S: Serializer>(all: &HashSet<u64>, to: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = all.iter().flat_map(|n| n.to_le_bytes()).collect();
        to.serialize_str(&data_encoding::BASE64.encode(&bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<HashSet<u64>, D::Error> {
        let bytes = data_encoding::BASE64.decode(String::deserialize(from)?.as_bytes()).map_err(D::Error::custom)?;
        Ok(bytes.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect())
    }
}

/// Dollars for a million tokens: read, read again, and written. Those that are kept cost 1.25 times as much as read ones for five
/// minutes, and twice as much for an hour. From platform.claude.com/docs/en/about-claude/pricing, on 2027-01-01.
fn price(model: &str, long: bool) -> Option<[f64; 3]> {
    let model = model.strip_prefix("claude-")?;
    let is = |name: &str| {
        model == name || model.strip_prefix(name).is_some_and(|rest| rest.starts_with("-20") || rest.starts_with('['))
    };
    Some(match () {
        _ if is("fable-5-2") || is("mythos-5-2") => [8.0, 0.2, 40.0],
        _ if is("fable-5-1") || is("mythos-5-1") => [10.0, 0.25, 50.0],
        _ if is("fable-5") || is("mythos-5") => [10.0, 1.0, 50.0],
        _ if is("opus-5-6") || is("opus-5-5") => [4.0, 0.2, 20.0],
        _ if ["opus-5", "opus-4-8", "opus-4-7", "opus-4-6", "opus-4-5"].into_iter().any(is) => [5.0, 0.5, 25.0],
        _ if is("opus-4-1") || is("opus-4") => [15.0, 1.5, 75.0],
        _ if is("sonnet-5-6") || is("sonnet-5-5") => [2.0, 0.1, 10.0],
        _ if is("sonnet-5") => [2.0, 0.2, 10.0],
        _ if ["sonnet-4-6", "sonnet-4-5", "sonnet-4"].into_iter().any(is) => [3.0, 0.3, 15.0],
        _ if is("haiku-5-5") && long => [0.5, 0.05, 2.5],
        _ if is("haiku-5-5") => [0.1, 0.01, 0.5],
        _ if is("haiku-4-5") => [1.0, 0.1, 5.0],
        _ => return None,
    })
}

/// Whether what this model costs is known.
pub fn is_priced(model: &str) -> bool {
    price(model, false).is_some()
}

fn tokens_of(model: &str, usage: &Value) -> Tokens {
    let count = |value: &Value| value.as_u64().unwrap_or_default();
    let input = count(&usage["input_tokens"]);
    let cached = count(&usage["cache_read_input_tokens"]);
    let written = count(&usage["cache_creation_input_tokens"]);
    let output = count(&usage["output_tokens"]);
    let hour = count(&usage["cache_creation"]["ephemeral_1h_input_tokens"]).min(written);
    let long = input + cached + written > 100_000;
    let dollars = price(model, long).map_or(0.0, |[read, again, out]| {
        let all = input as f64 * read
            + cached as f64 * again
            + (written - hour) as f64 * read * 1.25
            + hour as f64 * read * 2.0
            + output as f64 * out;
        all / 1e6 * if usage["speed"] == "fast" { 2.0 } else { 1.0 }
    });
    Tokens { input, cached, written, output, dollars }
}

/// Lines that came and went with an edit.
fn lines_of(result: &Value) -> (u64, u64) {
    if result["type"] == "create" {
        return (result["content"].as_str().map_or(0, |t| t.lines().count() as u64), 0);
    }
    let hunks = result["structuredPatch"].as_array().into_iter().flatten();
    let lines = hunks.flat_map(|h| h["lines"].as_array().into_iter().flatten()).filter_map(Value::as_str);
    lines.fold((0, 0), |(added, removed), line| match line.as_bytes().first() {
        Some(b'+') => (added + 1, removed),
        Some(b'-') => (added, removed + 1),
        _ => (added, removed),
    })
}

/// A number for a name, which is the same each time.
fn hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

enum Found {
    Used(u64, Date, String, Tokens),
    Changed(u64, Date, (u64, u64)),
}

/// What is new in one file.
#[derive(Default)]
struct Part {
    mark: Mark,
    found: Vec<Found>,
    /// From one minute to another one, since 1970.
    spans: Vec<(i64, i64)>,
    folder: Option<PathBuf>,
}

/// The day and the minute of it, where this computer is.
fn here(zone: &TimeZone, minute: i64) -> Option<(Date, usize)> {
    let at = Timestamp::from_second(minute * 60).ok()?;
    let local = minute + i64::from(zone.to_offset(at).seconds()) / 60;
    Some((i32::try_from(local.div_euclid(MINUTES as i64)).ok()?, local.rem_euclid(MINUTES as i64) as usize))
}

/// What stands behind this name in a line, if it is a text, without understanding the whole line.
fn text_at<'a>(line: &'a [u8], name: &memchr::memmem::Finder) -> Option<&'a str> {
    let rest = &line[name.find(line)? + name.needle().len()..];
    std::str::from_utf8(&rest[..memchr::memchr(b'"', rest)?]).ok()
}

fn read(path: &Path, mark: Mark, zone: &TimeZone) -> Result<Part> {
    use memchr::memmem::Finder;
    let (time, used, patch, cwd) = (
        Finder::new(b"\"timestamp\":\""),
        Finder::new(b"\"usage\":{"),
        Finder::new(b"\"structuredPatch\":"),
        Finder::new(b"\"cwd\":\""),
    );
    let mut file = File::open(path)?;
    // One that is shorter than it was is another one now.
    let mark = if file.metadata()?.len() < mark.read { Mark::default() } else { mark };
    file.seek(SeekFrom::Start(mark.read))?;
    let mut lines = BufReader::with_capacity(1 << 20, file);
    let (mut part, mut line) = (Part { mark, ..Part::default() }, Vec::new());
    loop {
        line.clear();
        let length = lines.read_until(b'\n', &mut line)?;
        // The last one may still be written.
        if length == 0 || line.last() != Some(&b'\n') {
            break;
        }
        part.mark.read += length as u64;
        let Some(at) = text_at(&line, &time).and_then(|t| t.parse::<Timestamp>().ok()) else { continue };
        let minute = at.as_second().div_euclid(60);
        let from = if (0..=BREAK).contains(&(minute - part.mark.last)) { part.mark.last } else { minute };
        match part.spans.last_mut().filter(|(_, to)| *to == from) {
            Some((_, to)) => *to = minute,
            None => part.spans.push((from, minute)),
        }
        part.mark.last = minute;
        if part.folder.is_none() {
            part.folder = text_at(&line, &cwd).filter(|c| !c.contains('\\')).map(PathBuf::from);
        }
        let (has_used, has_patch) = (used.find(&line).is_some(), patch.find(&line).is_some());
        if !has_used && !has_patch {
            continue;
        }
        let (Ok(value), Some((date, _))) = (serde_json::from_slice::<Value>(&line), here(zone, minute)) else { continue };
        let message = &value["message"];
        if let (true, Some(model), Some(id)) = (value["type"] == "assistant", message["model"].as_str(), message["id"].as_str())
            && message["usage"].is_object()
            && !model.starts_with('<')
        {
            part.found.push(Found::Used(hash(id), date, model.into(), tokens_of(model, &message["usage"])));
        }
        if let (true, Some(id)) = (has_patch && value["type"] == "user", value["uuid"].as_str()) {
            part.found.push(Found::Changed(hash(id), date, lines_of(&value["toolUseResult"])));
        }
    }
    Ok(part)
}

/// Every transcript below this folder, also those of helpers, with how long it is.
fn transcripts(folder: &Path, found: &mut Vec<(PathBuf, u64)>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (Ok(kind), path) = (entry.file_type(), entry.path()) else { continue };
        if kind.is_dir() {
            transcripts(&path, found);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            found.extend(entry.metadata().ok().map(|m| (path, m.size())));
        }
    }
}

impl Tally {
    pub fn load(file: &Path) -> Self {
        let known: Option<Self> = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        known.filter(|t| t.version == VERSION).unwrap_or_else(|| Self { version: VERSION, ..Self::default() })
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        let folder = file.parent().context("no folder for it")?;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
        let fresh = file.with_extension("new");
        private().create(true).truncate(true).write(true).open(&fresh)?.write_all(&serde_json::to_vec(self)?)?;
        Ok(std::fs::rename(&fresh, file)?)
    }

    /// Reads what is new below these folders. Returns whether anything was.
    pub fn read(&mut self, folders: &[PathBuf], zone: &TimeZone) -> bool {
        let mut all = Vec::new();
        folders.iter().for_each(|folder| transcripts(folder, &mut all));
        let mark = |path: &Path| self.files.get(&*path.to_string_lossy()).copied().unwrap_or_default();
        let mut todo: Vec<(PathBuf, Mark, u64)> = all
            .into_iter()
            .map(|(path, size)| (mark(&path), path, size))
            .filter(|(m, _, size)| m.read != *size)
            .map(|(m, p, s)| (p, m, s))
            .collect();
        if todo.is_empty() {
            return false;
        }
        // The largest first, so that none of them is left alone with one at the end. Never on all cores, as there is no hurry.
        todo.sort_by_key(|(_, mark, size)| std::cmp::Reverse(size.saturating_sub(mark.read)));
        let workers = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4));
        let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while let Some((path, mark, _)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Ok(part) = read(path, *mark, zone) {
                            done.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_string_lossy().into_owned(), part));
                        }
                    }
                });
            }
        });
        let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
        let some = !done.is_empty();
        done.into_iter().for_each(|(path, part)| self.take(path, part, zone));
        some
    }

    fn take(&mut self, path: String, part: Part, zone: &TimeZone) {
        for found in part.found {
            match found {
                Found::Used(id, date, model, tokens) if self.seen.insert(id) => {
                    self.days.entry(date).or_default().models.entry(model).or_default().add(&tokens);
                }
                Found::Changed(id, date, (added, removed)) if self.seen.insert(id) => {
                    let day = self.days.entry(date).or_default();
                    (day.added, day.removed) = (day.added + added, day.removed + removed);
                }
                _ => {}
            }
        }
        for (date, minute) in part.spans.into_iter().flat_map(|(from, to)| from..=to).filter_map(|m| here(zone, m)) {
            self.days.entry(date).or_default().mark(minute);
        }
        self.folders.extend(part.folder);
        self.files.insert(path, part.mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn used(id: &str, at: &str, model: &str, output: u64) -> String {
        let usage = json!({ "input_tokens": 10, "cache_read_input_tokens": 1_000_000, "cache_creation_input_tokens": 30,
            "cache_creation": { "ephemeral_1h_input_tokens": 20 }, "output_tokens": output });
        let message = json!({ "id": id, "model": model, "usage": usage });
        format!("{}\n", json!({ "type": "assistant", "timestamp": at, "cwd": "/work/game", "uuid": at, "message": message }))
    }

    fn edit(id: &str, at: &str, result: Value) -> String {
        format!("{}\n", json!({ "type": "user", "timestamp": at, "uuid": id, "toolUseResult": result }))
    }

    #[test]
    fn each_message_counts_once_and_only_what_is_new_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let (file, deep) = (folder.path().join("a/s-1.jsonl"), folder.path().join("a/s-1/helpers"));
        std::fs::create_dir_all(&deep).unwrap();
        let patch = json!({ "structuredPatch": [{ "lines": [" a", "+b", "+c", "-d"] }] });
        let begun = [
            // One message stands on a line for each of its parts.
            used("m-1", "2026-12-31T10:00:00.000Z", "claude-opus-5-6", 100),
            used("m-1", "2026-12-31T10:00:05.000Z", "claude-opus-5-6", 100),
            edit("u-1", "2026-12-31T10:03:00.000Z", patch.clone()),
            edit("u-2", "2026-12-31T11:00:00.000Z", json!({ "type": "create", "content": "x\ny\n", "structuredPatch": [] })),
            used("m-9", "2026-12-31T11:00:00.000Z", "<synthetic>", 5),
        ];
        std::fs::write(&file, begun.concat()).unwrap();
        // A session that went on from it has the same once more.
        std::fs::write(folder.path().join("a/s-2.jsonl"), begun.concat()).unwrap();
        std::fs::write(deep.join("h.jsonl"), used("m-2", "2026-12-31T10:01:00.000Z", "claude-haiku-4-5-20251001", 10)).unwrap();
        let (mut tally, zone, folders) = (Tally::load(Path::new("/nowhere")), TimeZone::UTC, [folder.path().to_path_buf()]);
        assert!(tally.read(&folders, &zone));
        let day = tally.days.values().next().unwrap().clone();
        assert_eq!((tally.days.len(), day.added, day.removed), (1, 4, 1));
        assert_eq!(day.models.keys().collect::<Vec<_>>(), ["claude-haiku-4-5-20251001", "claude-opus-5-6"]);
        assert_eq!(day.models["claude-opus-5-6"].output, 100);
        // From 10:00 to 10:03, and then one minute an hour later.
        assert_eq!(day.minutes(), 5);
        assert!(tally.folders.contains(Path::new("/work/game")));
        assert!(!tally.read(&folders, &zone), "nothing is new");

        // It goes on, also after it was kept, and a line that is not whole yet waits.
        let kept = folder.path().join("kept/usage.json");
        tally.save(&kept).unwrap();
        let mut tally = Tally::load(&kept);
        let next = used("m-3", "2027-01-01T00:30:00.000Z", "claude-opus-5-6", 7);
        std::fs::write(&file, format!("{}{}", begun.concat(), &next[..50])).unwrap();
        tally.read(&folders, &zone);
        assert_eq!(tally.days.len(), 1);
        std::fs::write(&file, format!("{}{next}", begun.concat())).unwrap();
        assert!(tally.read(&folders, &zone));
        assert_eq!(tally.days.len(), 2);
        assert_eq!(tally.days.values().last().unwrap().tokens().output, 7);
        assert_eq!(*tally.days.values().next().unwrap(), day);
    }

    #[test]
    fn a_day_is_one_where_the_person_is() {
        let zone = TimeZone::fixed(jiff::tz::offset(2));
        let late = "2026-12-31T22:30:00Z".parse::<Timestamp>().unwrap().as_second() / 60;
        let (date, minute) = here(&zone, late).unwrap();
        assert_eq!((date, minute), (here(&TimeZone::UTC, late).unwrap().0 + 1, 30));
    }

    #[test]
    fn costs_are_those_of_the_price_list() {
        let usage = json!({ "input_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000, "cache_creation_input_tokens": 2_000_000,
            "cache_creation": { "ephemeral_1h_input_tokens": 1_000_000 }, "output_tokens": 1_000_000 });
        let dollars = |model: &str| tokens_of(model, &usage).dollars;
        // 4 read, 0.20 read again, 5 and 8 kept, 20 written.
        assert!((dollars("claude-opus-5-6") - 37.2).abs() < 1e-9);
        assert!((dollars("claude-sonnet-4-5-20250929") - (3.0 + 0.3 + 3.75 + 6.0 + 15.0)).abs() < 1e-9);
        assert!((dollars("claude-fable-5-2") - (8.0 + 0.2 + 10.0 + 16.0 + 40.0)).abs() < 1e-9);
        let short = json!({ "input_tokens": 1000, "output_tokens": 1000 });
        assert!((tokens_of("claude-haiku-5-5", &short).dollars - 0.0006).abs() < 1e-12);
        let fast = json!({ "input_tokens": 1_000_000, "speed": "fast" });
        assert!((tokens_of("claude-opus-5-5", &fast).dollars - 8.0).abs() < 1e-9);
        assert_eq!(dollars("qwen3:8b"), 0.0);
        assert!(is_priced("claude-opus-5-6[1m]") && !is_priced("claude-opus-9") && !is_priced("qwen3:8b"));
    }

    /// Looks at what is really there, for how long that takes: `KINWIRE_TALLY=<file to keep it in> cargo test -- --ignored`.
    #[test]
    #[ignore = "reads the whole history of this computer"]
    fn the_whole_history_is_counted() {
        let Some(kept) = std::env::var_os("KINWIRE_TALLY").map(PathBuf::from) else { return };
        for _ in 0..2 {
            let begun = std::time::Instant::now();
            let mut tally = Tally::load(&kept);
            let of = std::env::var_os("KINWIRE_TALLY_OF").map(PathBuf::from);
            tally.read(&[of.unwrap_or_else(|| std::env::home_dir().unwrap().join(".claude/projects"))], &TimeZone::system());
            tally.save(&kept).unwrap();
            let all = tally.days.values().fold(Tokens::default(), |mut all, day| {
                all.add(&day.tokens());
                all
            });
            let minutes: u64 = tally.days.values().map(Day::minutes).sum();
            let lines = tally.days.values().fold((0, 0), |(a, r), d| (a + d.added, r + d.removed));
            let took = begun.elapsed();
            eprintln!("{took:?}: {} days, {all:?}, {minutes} minutes, {lines:?} lines", tally.days.len());
        }
    }
}
