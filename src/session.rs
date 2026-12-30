//! Reads what was said and done in a Claude Code session, for the person it belongs to. Other people's computers never get any of it.

use crate::claude;
use crate::guard;
use crate::net::ask_for;
use crate::node::{Caller, Node, lock};
use crate::wire::{Answer, Frame, MAX_FRAME, Page, Piece};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const CHUNK: u64 = 512 * 1024;
/// One line can hold a whole file that was read.
const LONGEST: u64 = 64 * 1024 * 1024;
const PIECE: usize = 20_000;
const PAGE: usize = 256 * 1024;

fn one(tool: &str, input: &Value) -> String {
    let keys = ["command", "file_path", "notebook_path", "pattern", "query", "url", "description", "skill", "prompt", "text"];
    let found = keys.iter().find_map(|k| input.get(k).and_then(Value::as_str)).map(String::from);
    let what = found.unwrap_or_else(|| match input.as_object() {
        Some(o) if o.is_empty() => String::new(),
        _ => input.to_string(),
    });
    // `mcp__plugin_kinwire_kinwire__send` as `kinwire send`.
    let name = match tool.strip_prefix("mcp__").and_then(|t| t.rsplit_once("__")) {
        Some((server, tool)) => format!("{} {tool}", server.rsplit('_').next().unwrap_or(server)),
        None => tool.to_string(),
    };
    format!("{name}  {what}").trim_end().to_string()
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let part = |p: &Value| match p.get("type").and_then(Value::as_str) {
                Some("text") => p.get("text").and_then(Value::as_str).map(String::from),
                Some(other) => Some(format!("[{other}]")),
                None => None,
            };
            parts.iter().filter_map(part).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

fn piece(who: &str, text: &str) -> Option<Piece> {
    let clean = guard::clean(text);
    let clean = clean.trim_matches('\n').trim_end();
    let mut out: String = clean.chars().take(PIECE).collect();
    if out.len() < clean.len() {
        out.push_str("\n… and more than fits here");
    }
    (!out.trim().is_empty()).then(|| Piece { who: who.into(), text: out })
}

/// What one line of the file shows, or nothing for all that Claude Code only writes for itself.
fn pieces(line: &[u8]) -> Vec<Piece> {
    let Ok(d) = serde_json::from_slice::<Value>(line) else { return Vec::new() };
    let flag = |name: &str| d.get(name).and_then(Value::as_bool) == Some(true);
    let kind = d.get("type").and_then(Value::as_str).unwrap_or_default();
    if flag("isMeta") || flag("isSidechain") || !matches!(kind, "user" | "assistant") {
        return Vec::new();
    }
    let content = d.pointer("/message/content").unwrap_or(&Value::Null);
    let said = |text: &str| match kind {
        _ if flag("isCompactSummary") => piece("summary", text),
        "assistant" => piece("claude", text),
        _ if text.trim_start().starts_with('<') => piece("other", text),
        _ => piece("you", text),
    };
    match content {
        Value::String(text) => said(text).into_iter().collect(),
        Value::Array(parts) => {
            let show = |p: &Value| match p.get("type").and_then(Value::as_str)? {
                "text" => said(p.get("text")?.as_str()?),
                "tool_use" => piece("tool", &one(p.get("name")?.as_str()?, p.get("input").unwrap_or(&Value::Null))),
                "tool_result" => {
                    let failed = p.get("is_error").and_then(Value::as_bool) == Some(true);
                    piece(if failed { "failed" } else { "result" }, &text_of(p.get("content")?))
                }
                "image" => piece("you", "[image]"),
                _ => None,
            };
            parts.iter().filter_map(show).collect()
        }
        _ => Vec::new(),
    }
}

fn size(list: &[Piece]) -> usize {
    list.iter().map(|p| p.text.len() + 40).sum()
}

fn read(file: &mut File, from: u64, to: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0; (to - from) as usize];
    file.seek(SeekFrom::Start(from))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Whole lines only, as the last one may still be being written.
fn whole(bytes: &[u8]) -> usize {
    bytes.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1)
}

/// The part that ends at `at`, or at the end of the file.
pub fn older(path: &Path, at: Option<u64>) -> Result<Page> {
    let mut file = File::open(path).context("this session has no conversation yet")?;
    let length = file.metadata()?.len();
    let mut end = at.unwrap_or(length).min(length);
    let (mut last, mut chunk) = (None, CHUNK);
    let mut out: Vec<Vec<Piece>> = Vec::new();
    let mut total = 0;
    'file: while end > 0 {
        let from = end.saturating_sub(chunk);
        let bytes = read(&mut file, from, end)?;
        let first = if from == 0 { 0 } else { bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |at| at + 1) };
        let until = if last.is_none() { whole(&bytes) } else { bytes.len() };
        if first >= until {
            if from == 0 {
                last.get_or_insert(until as u64);
                end = 0;
                break;
            }
            ensure!(chunk < LONGEST, "a line of this session is too long to be shown");
            chunk *= 4;
            continue;
        }
        chunk = CHUNK;
        last.get_or_insert(from + until as u64);
        end = from + until as u64;
        for line in bytes[first..until].split_inclusive(|b| *b == b'\n').rev() {
            let list = pieces(line);
            if total > 0 && total + size(&list) > PAGE {
                break 'file;
            }
            total += size(&list);
            end -= line.len() as u64;
            out.push(list);
        }
        if total > 0 {
            break;
        }
    }
    Ok(Page { start: end, end: last.unwrap_or(0), pieces: out.into_iter().rev().flatten().collect() })
}

/// What was added since `at`.
pub fn newer(path: &Path, at: u64) -> Result<Page> {
    let mut file = File::open(path).context("this session has no conversation yet")?;
    let length = file.metadata()?.len();
    if at > length {
        return older(path, None);
    }
    let mut chunk = CHUNK;
    let bytes = loop {
        let bytes = read(&mut file, at, length.min(at + chunk))?;
        if whole(&bytes) > 0 || at + chunk >= length || chunk >= LONGEST {
            break bytes;
        }
        chunk *= 4;
    };
    let (mut end, mut total, mut out) = (at, 0, Vec::new());
    for line in bytes[..whole(&bytes)].split_inclusive(|b| *b == b'\n') {
        let list = pieces(line);
        if total > 0 && total + size(&list) > PAGE {
            break;
        }
        total += size(&list);
        end += line.len() as u64;
        out.extend(list);
    }
    Ok(Page { start: at, end, pieces: out })
}

fn valid_session(id: &str) -> bool {
    (8..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Where Claude Code keeps a session, when no hook has said so yet.
fn look_for(id: &str) -> Option<PathBuf> {
    let accounts = claude::accounts().into_iter().filter_map(|a| claude::account_folder(&a).ok());
    let folders = std::iter::once(std::env::home_dir()?.join(".claude")).chain(accounts);
    let projects = folders.filter_map(|f| std::fs::read_dir(f.join("projects")).ok()).flatten().flatten();
    let name = format!("{id}.jsonl");
    projects.map(|d| d.path().join(&name)).find(|p| p.is_file())
}

/// The file of a session. After /clear, the one known from before belongs to the conversation before.
pub(crate) fn written(id: &str, known: Option<PathBuf>) -> Option<PathBuf> {
    let known = known.filter(|p| p.file_stem().is_some_and(|name| name == id) && p.is_file());
    known.or_else(|| look_for(id).filter(|_| valid_session(id)))
}

impl Node {
    /// A hook says where the session is written down.
    pub fn written_in(&self, caller: &Caller, path: PathBuf) -> Result<()> {
        ensure!(path.extension().is_some_and(|e| e == "jsonl"), "that is not the file of a session");
        self.with_session(caller, |s| s.transcript = Some(path))
    }

    /// A part of a session here. Which file that is, only this computer decides.
    pub(crate) fn page_here(&self, agent: &str, at: Option<u64>, back: bool) -> Result<Page> {
        let (id, known, hooked) = lock(&self.0.sessions)
            .iter()
            .find(|s| s.name == agent)
            .map(|s| (s.id.clone(), s.transcript.clone(), s.hooked()))
            .context("that session is not open any more")?;
        ensure!(!hooked, "only sessions of Claude Code can be read here so far");
        let path = written(&id, known).context("this session has no conversation yet")?;
        match at.filter(|_| !back) {
            Some(at) => newer(&path, at),
            None => older(&path, at),
        }
    }

    /// For the person here: a part of any session on this computer, or on another one of their own.
    pub async fn session_page(&self, address: &str, at: Option<u64>, back: bool) -> Result<Page> {
        let (agent, computer) = address.split_once('@').context("that is not the address of an agent")?;
        if computer == self.device()? {
            let (node, agent) = (self.clone(), agent.to_string());
            return tokio::task::spawn_blocking(move || node.page_here(&agent, at, back)).await?;
        }
        let peer =
            lock(&self.0.store).peers()?.into_iter().find(|p| p.name == computer).context("that computer is not paired")?;
        ensure!(peer.mine, "{computer} belongs to {}, and conversations are only shown on their owner’s computers", peer.person);
        let link = self.link(peer.id);
        let conn = link.as_ref().and_then(|l| l.live()).with_context(|| format!("{computer} is not connected"))?;
        ensure!(link.is_some_and(|l| l.speaks() >= 5), "{computer} needs Kinwire 0.6 or later for this");
        match ask_for(&conn, &Frame::Session { agent: agent.into(), at, back }, MAX_FRAME * 2).await? {
            Answer::Page(mut page) => {
                page.pieces = page.pieces.iter().filter_map(|p| piece(&p.who, &p.text)).collect();
                Ok(page)
            }
            Answer::Refused { reason } => bail!("{}", guard::one_line(&reason, 200)),
            _ => bail!("{computer} cannot show it right now"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn line(kind: &str, content: &str, more: &str) -> String {
        format!("{{\"type\":\"{kind}\",\"message\":{{\"content\":{content}}}{more}}}\n")
    }

    #[test]
    fn a_session_is_read_in_parts_without_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        assert!(older(&path, None).is_err());
        let mut file = File::create(&path).unwrap();
        for n in 0..3000 {
            file.write_all(line("user", &format!("\"question {n} {}\"", "x".repeat(200)), "").as_bytes()).unwrap();
            file.write_all(line("mode", "null", ",\"noise\":\"zzz\"").as_bytes()).unwrap();
        }
        // One line larger than what is read at once.
        file.write_all(
            line("user", &format!("[{{\"type\":\"tool_result\",\"content\":\"{}\"}}]", "y".repeat(1_200_000)), "").as_bytes(),
        )
        .unwrap();
        file.write_all(b"{\"type\":\"user\",\"mess").unwrap();
        let (mut at, mut all, mut parts) = (None, Vec::new(), 0);
        loop {
            let page = older(&path, at).unwrap();
            assert!(size(&page.pieces) <= PAGE + PIECE * 5);
            all.splice(0..0, page.pieces);
            (at, parts) = (Some(page.start), parts + 1);
            if page.start == 0 {
                break;
            }
        }
        assert!(parts > 1 && all.len() == 3001, "{parts} {}", all.len());
        assert!((0..3000).all(|n| all[n].text.starts_with(&format!("question {n} "))));
        assert!(all[3000].who == "result" && all[3000].text.len() < 21_000);

        let end = older(&path, None).unwrap().end;
        assert!(newer(&path, end).unwrap().pieces.is_empty(), "half a line is not shown");
        file.write_all(b"age\":{\"content\":\"now whole\"}}\n").unwrap();
        let page = newer(&path, end).unwrap();
        assert_eq!((page.pieces.len(), page.pieces[0].text.as_str()), (1, "now whole"));
        assert!(newer(&path, page.end).unwrap().pieces.is_empty());
        std::fs::write(&path, line("user", "\"fresh\"", "")).unwrap();
        assert_eq!(newer(&path, page.end).unwrap().pieces[0].text, "fresh");
        std::fs::write(&path, "").unwrap();
        assert_eq!(older(&path, None).unwrap().start, 0);
    }

    #[test]
    fn only_what_was_said_and_done_is_shown() {
        let show = |line: String| pieces(line.as_bytes()).into_iter().map(|p| (p.who, p.text)).collect::<Vec<_>>();
        let one = |who: &str, text: &str| vec![(who.to_string(), text.to_string())];
        assert_eq!(
            show(line("assistant", r#"[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Done.\u001b[2J"}]"#, "")),
            one("claude", "Done.[2J")
        );
        assert_eq!(
            show(line("assistant", r#"[{"type":"tool_use","name":"Bash","input":{"command":"ls","description":"x"}}]"#, "")),
            one("tool", "Bash  ls")
        );
        assert_eq!(
            show(line(
                "user",
                r#"[{"type":"tool_result","is_error":true,"content":[{"type":"text","text":"no"},{"type":"image"}]}]"#,
                ""
            )),
            one("failed", "no\n[image]")
        );
        assert_eq!(show(line("user", r#""<cross-session-message>hi""#, ""))[0].0, "other");
        assert_eq!(super::one("mcp__plugin_kinwire_kinwire__send", &serde_json::json!({"text": "hi"})), "kinwire send  hi");
        assert!(show(line("user", r#""hidden""#, ",\"isMeta\":true")).is_empty());
        assert!(show(line("system", r#""x""#, "")).is_empty() && show("not json".into()).is_empty());
    }
}
