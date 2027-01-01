//! Antigravity, through the streaming mode of `agy`. Written from its documentation. It can neither ask nor be interrupted there:
//! what its own settings do not allow is refused, and to stop it is to end it. It goes on with the same conversation later.

use super::{Mode, News, Options, Order, State, Step, Talks, Words};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Antigravity {
    place: PathBuf,
    /// What the answer is so far, and of which step.
    says: Option<(u64, String)>,
}

pub fn arguments(options: &Options, session: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["--input-format", "stream-json", "--output-format", "stream-json"].map(String::from).into();
    for (name, value) in [("--model", &options.model), ("--effort", &options.effort)] {
        if !value.is_empty() {
            args.extend([name.to_string(), value.clone()]);
        }
    }
    args.extend(session.into_iter().flat_map(|id| ["--conversation".to_string(), id.to_string()]));
    if options.mode == Mode::Full {
        args.push("--dangerously-skip-permissions".into());
    }
    args
}

impl Antigravity {
    pub fn new(place: PathBuf) -> Self {
        Self { place, says: None }
    }

    fn step(&self, update: &Value) -> Option<Step> {
        let info = &update["tool_info"];
        let name = update["tool_name"].as_str().or(info["name"].as_str())?;
        let given = &info["parameters"];
        let first = |keys: &[&str]| keys.iter().find_map(|key| given[*key].as_str()).map(String::from);
        let file = || {
            let path = first(&["TargetFile", "AbsolutePath", "FilePath", "Path", "File"])?;
            let near = std::path::Path::new(&path).strip_prefix(&self.place).map(|p| p.display().to_string());
            Some(near.unwrap_or(path))
        };
        let (verb, what) = match name {
            "run_command" => ("Ran", first(&["CommandLine", "Command"])),
            "view_file" | "read_file" | "list_dir" => ("Read", file().or(first(&["DirectoryPath"]))),
            "write_to_file" | "write_file" => ("Wrote", file()),
            n if n.contains("replace") || n.starts_with("edit") => ("Edited", file()),
            "grep_search" | "find_by_name" | "codebase_search" => ("Searched for", first(&["Query", "Pattern", "SearchPattern"])),
            "search_web" => ("Searched the web for", first(&["query", "Query"])),
            "read_url_content" => ("Read", first(&["Url", "URL"])),
            _ => ("Used", None),
        };
        let (what, output) = (what.unwrap_or_else(|| name.into()), String::new());
        let id = update["step_index"].as_u64()?.to_string();
        Some(Step { id, verb: verb.into(), what, output, state: State::Runs, changes: Vec::new() })
    }

    fn update(&mut self, update: &Value) -> Vec<News> {
        let done = update["state"] == "DONE";
        match update["step_type"].as_str().unwrap_or_default() {
            "agent_response" => {
                let (at, more) =
                    (update["step_index"].as_u64().unwrap_or_default(), update["text_delta"].as_str().unwrap_or_default());
                let mut news = Vec::new();
                // The next answer is one of its own, also when nothing came between them.
                if let Some((_, text)) = self.says.take_if(|(known, _)| *known != at) {
                    news.push(News::Said(text.trim_end().into()));
                }
                let (_, all) = self.says.get_or_insert_with(|| (at, String::new()));
                all.push_str(more);
                let all = all.trim_end().to_string();
                if done {
                    self.says = None;
                    news.extend((!all.is_empty()).then_some(News::Said(all)));
                } else if !more.is_empty() {
                    news.push(News::Text(more.into()));
                }
                news
            }
            "tool" => {
                let Some(step) = self.step(update) else { return Vec::new() };
                if !done {
                    return vec![News::Step(step)];
                }
                let (info, id) = (&update["tool_info"], step.id.clone());
                let problem = info["error"]["message"].as_str();
                let output = problem.or(info["output"].as_str()).unwrap_or_default().replace("\r\n", "\n");
                // Some come only when they are done.
                vec![News::Step(step), News::Went { id, output, failed: problem.is_some(), changes: Vec::new() }]
            }
            _ => Vec::new(),
        }
    }
}

impl Talks for Antigravity {
    fn hello(&mut self) -> Vec<Value> {
        Vec::new()
    }

    fn heard(&mut self, line: &Value) -> (Vec<News>, Vec<Value>) {
        let news = match line["event"].as_str().unwrap_or_default() {
            "init" => line["conversation_id"].as_str().map(|id| News::Session(id.into())).into_iter().collect(),
            "step_update" => self.update(&line["step_update"]),
            "result" => {
                let result = &line["result"];
                self.says = None;
                let words = || {
                    let said = result["error"]["message"].as_str().or(result["error"].as_str()).or(result["response"].as_str());
                    said.filter(|s| !s.trim().is_empty()).unwrap_or("The turn ended with an error").trim().to_string()
                };
                vec![News::Ended { problem: (result["status"] != "SUCCESS").then(words) }]
            }
            _ => Vec::new(),
        };
        (news, Vec::new())
    }

    fn order(&mut self, order: Order) -> Vec<Value> {
        let Order::Say(words) = order else { return Vec::new() };
        let Words { mut text, images } = words;
        // It takes only words here, and can look at a file it is told of.
        for image in images {
            text.push_str(&format!("\n\nLook at this picture: {}", image.display()));
        }
        vec![json!({ "event": "user", "message": { "content": text.trim_start() } })]
    }

    fn ends_to_stop(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Talk};
    use super::*;

    #[test]
    fn a_turn_is_told_step_by_step() {
        let mut a = Antigravity::new("/work".into());
        assert_eq!(a.order(Order::Say("Hi".into()))[0], json!({ "event": "user", "message": { "content": "Hi" } }));
        let mut talk = Talk::default();
        talk.say(&"Hi".into());
        let step = |n: u64, state: &str, rest: Value| {
            let mut all = json!({ "step_index": n, "state": state });
            all.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            json!({ "event": "step_update", "step_update": all })
        };
        let says = |text: &str| json!({ "step_type": "agent_response", "text_delta": text });
        let info = json!({ "name": "run_command", "parameters": { "CommandLine": "ls" }, "output": "a.rs\r\n" });
        let failed =
            json!({ "name": "write_to_file", "parameters": { "TargetFile": "/work/b.rs" }, "error": { "message": "denied" } });
        for line in [
            json!({ "event": "init", "conversation_id": "c-1", "init": {} }),
            step(0, "DONE", json!({ "step_type": "user_input" })),
            step(1, "ACTIVE", says("I lo")),
            step(1, "DONE", says("ok.\n")),
            step(2, "ACTIVE", says("And")),
            step(2, "DONE", says(" go.")),
            step(3, "ACTIVE", json!({ "step_type": "tool", "tool_name": "run_command", "tool_info": info })),
            step(3, "DONE", json!({ "step_type": "tool", "tool_name": "run_command", "tool_info": info })),
            step(4, "DONE", json!({ "step_type": "tool", "tool_name": "write_to_file", "tool_info": failed })),
            json!({ "event": "result", "result": { "status": "SUCCESS", "response": "And go." } }),
        ] {
            for news in a.heard(&line).0 {
                talk.heard(news);
            }
        }
        let items = &talk.thread.items;
        assert_eq!(talk.thread.session.as_deref(), Some("c-1"));
        assert!(matches!(&items[1], Item::Said { text } if text == "I look."), "{items:#?}");
        assert!(matches!(&items[2], Item::Said { text } if text == "And go."));
        assert!(matches!(&items[3], Item::Step(s) if s.what == "ls" && s.output == "a.rs\n" && s.state == State::Done));
        assert!(matches!(&items[4], Item::Step(s) if s.what == "b.rs" && s.output == "denied" && s.state == State::Failed));
        assert!(matches!(&items[5], Item::End { .. }) && !talk.runs());
        let (news, _) =
            a.heard(&json!({ "event": "result", "result": { "status": "ERROR", "error": { "message": "Not signed in" } } }));
        assert_eq!(news, [News::Ended { problem: Some("Not signed in".into()) }]);
    }

    #[test]
    fn it_goes_on_where_it_was() {
        let options = Options { model: "gemini".into(), mode: Mode::Full, ..Options::default() };
        let args = arguments(&options, Some("c-1")).join(" ");
        assert!(args.ends_with("--model gemini --conversation c-1 --dangerously-skip-permissions"), "{args}");
        assert!(!arguments(&Options::default(), None).join(" ").contains("skip"));
    }
}
