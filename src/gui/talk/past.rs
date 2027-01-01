//! Sessions of Claude Code that were begun anywhere on this computer, also in a terminal: finding them, and reading them in to go
//! on with them here.

use super::claude::Claude;
use super::{Item, News, Spent, Talk, Talks as _, title_of};
use crate::claude::{login_folder, logins};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How many of a project are offered.
const MOST: usize = 200;
/// How far from its beginning the first words of the person are looked for.
const BEGIN: u64 = 2 * 1024 * 1024;
/// How much of a long one is read in. What came before is still known to the agent.
const END: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Past {
    pub session: String,
    /// Which account it belongs to, as `providers` writes it.
    pub login: String,
    pub folder: PathBuf,
    pub title: String,
    pub used: i64,
    pub file: PathBuf,
}

impl Past {
    /// What belongs to it: what was said, and beside that what its helpers did.
    pub fn files(&self) -> Vec<PathBuf> {
        vec![self.file.clone(), self.file.with_extension("")]
    }
}

/// The same for a session of an account that is only known by its name.
pub fn files_of(login: &str, session: &str) -> Vec<PathBuf> {
    login_folder(login).map(|home| files_in(&home, session)).unwrap_or_default()
}

fn files_in(home: &Path, session: &str) -> Vec<PathBuf> {
    // It becomes a part of a path, so it has to be nothing but a name.
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Vec::new();
    }
    let projects = std::fs::read_dir(home.join("projects")).into_iter().flatten().flatten().map(|p| p.path());
    let found = projects.flat_map(|p| [p.join(format!("{session}.jsonl")), p.join(session)]);
    found.filter(|path| path.exists()).collect()
}

/// What Claude Code calls the folder for a project.
fn name_for(folder: &Path) -> String {
    folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// What the person wrote in a line, unless it is something else that only looks like it.
fn typed(line: &Value) -> Option<String> {
    let aside = |key: &str| line[key].as_bool().unwrap_or_default();
    if line["type"] != "user" || aside("isMeta") || aside("isSidechain") || aside("isCompactSummary") {
        return None;
    }
    let text = match &line["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) if !parts.iter().any(|p| p["type"] == "tool_result") => {
            parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    if let Some(rest) = text.split_once("<command-name>").map(|(_, rest)| rest) {
        return rest.split('<').next().map(|name| name.trim().to_string()).filter(|n| !n.is_empty());
    }
    (!text.is_empty() && !text.starts_with('<')).then(|| text.to_string())
}

/// 2026-12-31T17:34:10.972Z as milliseconds.
fn time(line: &Value) -> Option<i64> {
    let text = line["timestamp"].as_str()?;
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    // Days since 1970, with years that begin in March, so that a leap day is their last one.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 719_469;
    let seconds = ((days * 24 + number(11, 13)?) * 60 + number(14, 16)?) * 60 + number(17, 19)?;
    Some(seconds * 1000 + number(20, 23).unwrap_or(0))
}

/// The folder a session was opened in and what was said first, as far as it says so near its beginning.
fn begin(file: &Path) -> Option<(PathBuf, String)> {
    let mut lines = BufReader::new(File::open(file).ok()?.take(BEGIN));
    let (mut folder, mut line) = (None, Vec::new());
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        // Looking at each line costs a lot less than understanding all of them.
        let has = |word: &[u8]| line.windows(word.len()).any(|w| w == word);
        if (folder.is_none() && has(b"\"cwd\"") || has(b"\"user\""))
            && let Ok(value) = serde_json::from_slice::<Value>(&line)
        {
            folder = folder.or_else(|| value["cwd"].as_str().map(PathBuf::from));
            if let (Some(folder), Some(text)) = (&folder, typed(&value)) {
                return Some((folder.clone(), title_of(&text)));
            }
        }
        line.clear();
    }
    None
}

/// Those in a folder and everything inside of it, the newest first.
pub fn find(folder: &Path) -> Vec<Past> {
    let homes = logins().into_iter().filter_map(|login| Some((login_folder(&login).ok()?, login)));
    find_in(folder, homes.collect())
}

fn find_in(folder: &Path, homes: Vec<(PathBuf, String)>) -> Vec<Past> {
    let real = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let name = name_for(&real);
    let mut files = Vec::new();
    for (home, login) in homes {
        let projects = std::fs::read_dir(home.join("projects")).into_iter().flatten().flatten();
        let near = projects.filter(|p| p.file_name().to_string_lossy().starts_with(&name));
        for file in near.flat_map(|p| std::fs::read_dir(p.path()).into_iter().flatten().flatten()) {
            let path = file.path();
            let used = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            if path.extension().is_some_and(|e| e == "jsonl") && !file.file_name().to_string_lossy().starts_with("agent-") {
                files.push((used.map_or(0, |t| t.as_millis() as i64), path, login.clone()));
            }
        }
    }
    files.sort_by_key(|(used, ..)| std::cmp::Reverse(*used));
    let read = files.into_iter().filter_map(|(used, file, login)| {
        let (place, title) = begin(&file)?;
        let session = file.file_stem()?.to_str()?.to_string();
        // Another project can have a name that only begins the same.
        let inside = place.starts_with(&real) || place.starts_with(folder);
        inside.then_some(Past { session, login, folder: place, title, used, file })
    });
    read.take(MOST).collect()
}

/// What was said and done in it, as if it had been a session of this window.
pub fn read(past: &Past) -> std::io::Result<Vec<Item>> {
    let mut file = File::open(&past.file)?;
    let from = file.metadata()?.len().saturating_sub(END);
    file.seek(SeekFrom::Start(from))?;
    let mut lines = BufReader::new(file);
    let mut line = Vec::new();
    if from > 0 {
        lines.read_until(b'\n', &mut line)?;
        line.clear();
    }
    let mut talk = Talk::default();
    if from > 0 {
        talk.thread.items.push(Item::Note { text: "What came before this is still known to the agent".into(), bad: false });
    }
    let mut agent = Claude::new(past.folder.clone());
    let (mut began, mut last) = (None, 0);
    // A turn is over when the next one begins, as nothing in the file says so.
    let end = |talk: &mut Talk, began: &mut Option<i64>, last: i64| {
        if let Some(began) = began.take() {
            talk.thread.items.push(Item::End { ms: (last - began).max(0), at: last, spent: Spent::default() });
        }
    };
    while lines.read_until(b'\n', &mut line)? > 0 {
        let value = serde_json::from_slice::<Value>(&line).unwrap_or_default();
        line.clear();
        if value["isSidechain"].as_bool().unwrap_or_default() {
            continue;
        }
        if let Some(text) = typed(&value) {
            end(&mut talk, &mut began, last);
            let at = time(&value).unwrap_or(last);
            talk.thread.items.push(Item::You { text, at, images: Vec::new() });
            (began, last) = (Some(at), at);
            continue;
        }
        if !matches!(value["type"].as_str(), Some("assistant" | "user")) {
            continue;
        }
        last = time(&value).unwrap_or(last);
        // They are written down as they were said, so each of them is whole.
        let mut value = value;
        value["tool_use_result"] = value["toolUseResult"].take();
        value["parent_tool_use_id"] = Value::Null;
        for news in agent.heard(&value).0 {
            // None of this is new, and none of it begins a turn here.
            talk.began = Some(began.unwrap_or(last));
            if matches!(news, News::Said(_) | News::Step(_) | News::Went { .. }) {
                talk.heard(news);
            }
        }
    }
    end(&mut talk, &mut began, last);
    Ok(Talk::kept(talk.thread).thread.items)
}

#[cfg(test)]
mod tests {
    use super::super::State;
    use super::*;

    fn write(home: &Path, project: &Path, id: &str, lines: &[String]) -> PathBuf {
        let folder = home.join("projects").join(name_for(project));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{id}.jsonl"));
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        file
    }

    fn line(kind: &str, cwd: &Path, minute: u32, content: &str, more: &str) -> String {
        let (cwd, at) = (cwd.display(), format!("2026-12-31T23:{minute:02}:10.500Z"));
        format!(r#"{{"type":"{kind}","cwd":"{cwd}","timestamp":"{at}","message":{{"content":{content}}}{more}}}"#)
    }

    #[test]
    fn a_session_from_a_terminal_is_found_and_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let (home, game) = (dir.path().join(".claude"), dir.path().canonicalize().unwrap().join("game.rs"));
        let (inside, other) = (game.join("server"), game.with_file_name("game.rs-old"));
        for folder in [&inside, &other] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let lines = [
            r#"{"type":"last-prompt","lastPrompt":"x"}"#.to_string(),
            line("user", &game, 1, r#""<local-command-caveat>no</local-command-caveat>""#, r#","isMeta":true"#),
            line("user", &game, 2, r#""Fix the lobby\nand the menu""#, ""),
            line(
                "assistant",
                &game,
                3,
                r#"[{"type":"text","text":"I look."},{"type":"tool_use","id":"t","name":"Bash","input":{"command":"ls"}}]"#,
                "",
            ),
            line("user", &game, 4, r#"[{"type":"tool_result","tool_use_id":"t","content":"a.rs"}]"#, ""),
            line("assistant", &game, 5, r#"[{"type":"text","text":"Helper"}]"#, r#","isSidechain":true"#),
            line("assistant", &game, 6, r#"[{"type":"text","text":"Done."}]"#, ""),
            line("user", &game, 7, r#"[{"type":"text","text":"Thanks"}]"#, ""),
        ];
        write(&home, &game, "aaaa-1111", &lines);
        write(&home, &inside, "bbbb-2222", &[line("user", &inside, 1, r#""Port?""#, "")]);
        write(&home, &other, "cccc-3333", &[line("user", &other, 1, r#""Not this""#, "")]);
        write(&home, &game, "dddd-4444", &[r#"{"type":"system"}"#.into()]);
        let mut found = find_in(&game, vec![(home, "work".into())]);
        found.sort_by(|a, b| a.session.cmp(&b.session));
        assert_eq!(found.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Fix the lobby", "Port?"]);
        assert_eq!((found[0].login.as_str(), &found[1].folder), ("work", &inside));

        let home = dir.path().join(".claude");
        assert_eq!(files_in(&home, "aaaa-1111"), [found[0].file.clone()]);
        assert!(["", "..", "*", "a/b", "eeee"].iter().all(|name| files_in(&home, name).is_empty()));

        let items = read(&found[0]).unwrap();
        assert!(matches!(&items[0], Item::You { text, .. } if text.starts_with("Fix the lobby")), "{items:#?}");
        assert!(matches!(&items[1], Item::Said { text } if text == "I look."));
        assert!(matches!(&items[2], Item::Step(s) if s.state == State::Done && s.output == "a.rs" && s.what == "ls"));
        assert!(matches!(&items[3], Item::Said { text } if text == "Done."));
        assert!(matches!(&items[4], Item::End { ms, .. } if *ms == 4 * 60_000));
        assert_eq!(items.len(), 7);
    }

    #[test]
    fn times_are_understood() {
        let at = |text: &str| time(&serde_json::json!({ "timestamp": text }));
        assert_eq!(at("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(at("2024-02-29T12:00:01.250Z"), Some(1_709_208_001_250));
        assert_eq!(at("2026-12-31T23:22:49Z"), Some(1_798_759_369_000));
        assert_eq!(at("soon"), None);
    }
}
