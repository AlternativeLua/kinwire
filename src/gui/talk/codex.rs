//! Codex, through `codex app-server`. Written from its published schema.

use super::{Ask, Change, Mode, Model, News, Options, Order, Reply, Spent, State, Step, Talks, Wants, Words};
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Codex {
    place: PathBuf,
    options: Options,
    /// The conversation to go on with, and then the one that is open.
    thread: Option<String>,
    open: bool,
    turn: Option<String>,
    /// Said before the conversation was open.
    waiting: Vec<Words>,
    count: u64,
    /// The request that began the last turn.
    began: u64,
    /// Nothing is wanted but to know the models.
    only_asks: bool,
    /// What it should know of where it runs.
    hint: String,
}

const HELLO: u64 = 1;
const MODELS: u64 = 2;
const THREAD: u64 = 3;

impl Codex {
    pub fn new(place: PathBuf, options: Options, session: Option<String>) -> Self {
        Self {
            place,
            options,
            thread: session,
            open: false,
            turn: None,
            waiting: Vec::new(),
            count: 10,
            began: 0,
            only_asks: false,
            hint: String::new(),
        }
    }

    pub fn told(self, hint: String) -> Self {
        Self { hint, ..self }
    }

    pub fn only_asks() -> Self {
        Self { only_asks: true, ..Self::new(PathBuf::new(), Options::default(), None) }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.count += 1;
        json!({ "id": self.count, "method": method, "params": params })
    }

    /// When it asks, and what it can reach at all.
    fn limits(&self) -> (&'static str, &'static str) {
        match self.options.mode {
            Mode::Supervised | Mode::Plan => ("untrusted", "workspace-write"),
            Mode::Edits | Mode::Auto => ("on-request", "workspace-write"),
            Mode::Full => ("never", "danger-full-access"),
        }
    }

    fn say(&mut self, words: Words) -> Value {
        let mut input = vec![json!({ "type": "text", "text": words.text, "text_elements": [] })];
        input.extend(words.images.iter().map(|path| json!({ "type": "localImage", "path": path })));
        let mut params = json!({ "threadId": self.thread, "input": input });
        for (name, value) in [("model", &self.options.model), ("effort", &self.options.effort)] {
            if !value.is_empty() {
                params[name] = value.clone().into();
            }
        }
        self.began = self.count + 1;
        self.request("turn/start", params)
    }

    fn near(&self, path: &str) -> String {
        std::path::Path::new(path).strip_prefix(&self.place).map_or(path.into(), |p| p.display().to_string())
    }

    fn changes(&self, item: &Value) -> Vec<Change> {
        let list = item["changes"].as_array().into_iter().flatten();
        list.filter_map(|c| {
            let (path, diff) = (self.near(c["path"].as_str()?), c["diff"].as_str().unwrap_or_default());
            Some(match c["kind"]["type"].as_str() {
                // Only the text itself, without marks.
                Some("add") if !diff.starts_with("@@") => Change::whole(&path, diff, '+'),
                Some("delete") if !diff.starts_with("@@") => Change::whole(&path, diff, '-'),
                _ => Change::unified(&path, diff),
            })
        })
        .collect()
    }

    fn step(&self, item: &Value) -> Option<Step> {
        let get = |key: &str| item[key].as_str().unwrap_or_default().to_string();
        let (verb, what) = match item["type"].as_str()? {
            "commandExecution" => ("Ran", get("command")),
            "fileChange" => {
                let paths = self.changes(item).into_iter().map(|c| c.path).collect::<Vec<_>>();
                ("Edited", paths.join(", "))
            }
            "mcpToolCall" => ("Used", format!("{} of {}", get("tool"), get("server"))),
            "webSearch" => ("Searched the web for", get("query")),
            _ => return None,
        };
        let (id, output, state) = (get("id"), String::new(), State::Runs);
        Some(Step { id, verb: verb.into(), what, output, state, changes: Vec::new() })
    }

    fn answered(&mut self, id: u64, line: &Value) -> (Vec<News>, Vec<Value>) {
        if let Some(problem) = line["error"]["message"].as_str() {
            // Without models one can still talk, and without a conversation or a turn nobody can.
            let ends = matches!(id, HELLO | THREAD) || id == self.began;
            return (ends.then(|| News::Ended { problem: Some(problem.into()) }).into_iter().collect(), Vec::new());
        }
        let result = &line["result"];
        match id {
            HELLO => {
                let (when, reach) = self.limits();
                let mut params = json!({ "cwd": self.place, "approvalPolicy": when, "sandbox": reach });
                if !self.options.model.is_empty() {
                    params["model"] = self.options.model.clone().into();
                }
                if let Some(window) = self.options.window {
                    params["config"] = json!({ "model_context_window": window });
                }
                if !self.hint.is_empty() {
                    params["developerInstructions"] = self.hint.clone().into();
                }
                let method = match &self.thread {
                    Some(id) => {
                        params["threadId"] = id.clone().into();
                        "thread/resume"
                    }
                    None => "thread/start",
                };
                let begin = json!({ "id": THREAD, "method": method, "params": params });
                let models = json!({ "id": MODELS, "method": "model/list", "params": {} });
                let mut back = vec![json!({ "method": "initialized", "params": {} }), models];
                back.extend((!self.only_asks).then_some(begin));
                (Vec::new(), back)
            }
            MODELS => {
                let list = result["data"].as_array().into_iter().flatten().filter(|m| m["hidden"] != true);
                let models = list.filter_map(|m| {
                    let efforts = m["supportedReasoningEfforts"].as_array().into_iter().flatten();
                    Some(Model {
                        id: m["model"].as_str()?.into(),
                        name: m["displayName"].as_str().or(m["model"].as_str())?.into(),
                        efforts: efforts.filter_map(|e| Some(e["reasoningEffort"].as_str()?.to_string())).collect(),
                        ..Model::default()
                    })
                });
                (vec![News::Models(models.collect())], Vec::new())
            }
            THREAD => {
                self.thread = result["thread"]["id"].as_str().map(String::from).or(self.thread.take());
                self.open = true;
                let waiting = std::mem::take(&mut self.waiting);
                let back = waiting.into_iter().map(|words| self.say(words)).collect();
                (self.thread.clone().map(News::Session).into_iter().collect(), back)
            }
            _ => (Vec::new(), Vec::new()),
        }
    }
}

impl Talks for Codex {
    fn hello(&mut self) -> Vec<Value> {
        let client = json!({ "name": "kinwire", "title": "Kinwire", "version": env!("CARGO_PKG_VERSION") });
        vec![json!({ "id": HELLO, "method": "initialize", "params": { "clientInfo": client, "capabilities": null } })]
    }

    fn heard(&mut self, line: &Value) -> (Vec<News>, Vec<Value>) {
        let Some(method) = line["method"].as_str() else {
            return line["id"].as_u64().map_or_else(Default::default, |id| self.answered(id, line));
        };
        let (id, params) = (&line["id"], &line["params"]);
        let item = &params["item"];
        if !id.is_null() {
            let what = |key: &str| params[key].as_str().unwrap_or_default().to_string();
            let (title, detail) = match method {
                "item/commandExecution/requestApproval" => ("Run this command?", what("command")),
                "item/fileChange/requestApproval" => ("Change files?", what("reason")),
                _ => {
                    let error = json!({ "code": -32601, "message": "Kinwire does not know this request" });
                    return (Vec::new(), vec![json!({ "id": id, "error": error })]);
                }
            };
            let wants = Wants::Leave { always: true };
            let ask = Ask { id: id.clone(), title: title.into(), detail, wants, raw: params.clone() };
            return (vec![News::Ask(Box::new(ask))], Vec::new());
        }
        let news = match method {
            "turn/started" => {
                self.turn = params["turn"]["id"].as_str().map(String::from);
                vec![News::Began]
            }
            "item/agentMessage/delta" => vec![News::Text(params["delta"].as_str().unwrap_or_default().into())],
            "item/reasoning/summaryTextDelta" => vec![News::Thinks(params["delta"].as_str().unwrap_or_default().into())],
            "item/reasoning/summaryPartAdded" => vec![News::Thinks("\n\n".into())],
            "item/completed" if item["type"] == "reasoning" => {
                let parts = item["summary"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
                vec![News::Thought(parts.join("\n\n"))]
            }
            "item/started" => self.step(item).map(News::Step).into_iter().collect(),
            "item/completed" if item["type"] == "agentMessage" => {
                vec![News::Said(item["text"].as_str().unwrap_or_default().into())]
            }
            "item/completed" => match self.step(item) {
                Some(step) => {
                    let failed = matches!(item["status"].as_str(), Some("failed" | "declined"));
                    let output = item["aggregatedOutput"].as_str().or(item["error"]["message"].as_str()).unwrap_or_default();
                    let (id, output, changes) = (step.id.clone(), output.to_string(), self.changes(item));
                    // Some come only when they are done.
                    vec![News::Step(step), News::Went { id, output, failed, changes }]
                }
                None => Vec::new(),
            },
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                let size = usage["modelContextWindow"].as_u64();
                let context = usage["last"]["totalTokens"].as_u64().map(|used| News::Context { used, size });
                let count = |key: &str| usage["total"][key].as_u64().unwrap_or_default();
                let cached = count("cachedInputTokens");
                let input = count("inputTokens").saturating_sub(cached);
                let spent = Spent { input, cached, output: count("outputTokens"), dollars: 0.0 };
                context.into_iter().chain((!spent.is_nothing()).then_some(News::Spent(spent))).collect()
            }
            "serverRequest/resolved" => vec![News::Gone(params["requestId"].clone())],
            "turn/completed" => {
                self.turn = None;
                let turn = &params["turn"];
                let words = turn["error"]["message"].as_str().unwrap_or("The turn ended with an error");
                vec![News::Ended { problem: (turn["status"] == "failed").then(|| words.into()) }]
            }
            _ => Vec::new(),
        };
        (news, Vec::new())
    }

    fn order(&mut self, order: Order) -> Vec<Value> {
        match order {
            Order::Say(words) if self.open => vec![self.say(words)],
            Order::Say(words) => {
                self.waiting.push(words);
                Vec::new()
            }
            Order::Stop => match (&self.thread, self.turn.clone()) {
                (Some(thread), Some(turn)) => {
                    let params = json!({ "threadId": thread, "turnId": turn });
                    vec![self.request("turn/interrupt", params)]
                }
                _ => Vec::new(),
            },
            // Counts from the next turn on, when it is started anew with it.
            Order::Mode(_) | Order::Remote(_) => Vec::new(),
            Order::Answer(ask, reply) => {
                let decision = match &reply {
                    Reply::Yes | Reply::Answers(_) => "accept",
                    Reply::Always => "acceptForSession",
                    Reply::No(_) => "decline",
                };
                let mut back = vec![json!({ "id": ask.id, "result": { "decision": decision } })];
                // There is no place for words in the answer, so they go to the turn that runs.
                if let (Reply::No(words), Some(turn)) = (reply, self.turn.clone())
                    && !words.is_empty()
                {
                    let input = json!([{ "type": "text", "text": words, "text_elements": [] }]);
                    let params = json!({ "threadId": self.thread, "expectedTurnId": turn, "input": input });
                    back.push(self.request("turn/steer", params));
                }
                back
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Talk};
    use super::*;

    #[test]
    fn a_chosen_size_counts_for_new_and_older_conversations() {
        for session in [None, Some("t-1".to_string())] {
            for window in [None, Some(200_000)] {
                let mut codex = Codex::new("/work".into(), Options { window, ..Options::default() }, session.clone());
                let (_, back) = codex.heard(&json!({ "id": HELLO, "result": {} }));
                let begin = back.iter().find(|b| b["id"] == THREAD).unwrap();
                assert_eq!(begin["params"]["config"]["model_context_window"].as_u64(), window);
            }
        }
    }

    #[test]
    fn a_conversation_begins_and_what_was_said_early_waits() {
        let asks = Options { mode: Mode::Supervised, ..Options::default() };
        let mut codex = Codex::new("/work".into(), asks, None);
        assert_eq!(codex.hello()[0]["method"], "initialize");
        assert!(codex.order(Order::Say("Hello".into())).is_empty());
        let (_, back) = codex.heard(&json!({ "id": HELLO, "result": {} }));
        assert_eq!((&back[2]["method"], &back[2]["params"]["approvalPolicy"]), (&json!("thread/start"), &json!("untrusted")));
        let (news, back) = codex.heard(&json!({ "id": THREAD, "result": { "thread": { "id": "t-1" } } }));
        assert_eq!(news, [News::Session("t-1".into())]);
        assert_eq!((&back[0]["method"], &back[0]["params"]["input"][0]["text"]), (&json!("turn/start"), &json!("Hello")));
        assert!(back[0]["params"]["developerInstructions"].is_null());
        let mut again = Codex::new("/work".into(), Options::default(), Some("t-1".into())).told("Be kind".into());
        assert_eq!(again.heard(&json!({ "id": HELLO, "result": {} })).1[2]["method"], "thread/resume");
        let mut new = Codex::new("/work".into(), Options::default(), None).told("Be kind".into());
        assert_eq!(new.heard(&json!({ "id": HELLO, "result": {} })).1[2]["params"]["developerInstructions"], "Be kind");
    }

    #[test]
    fn a_turn_is_understood() {
        let mut codex = Codex::new("/work".into(), Options::default(), None);
        codex.heard(&json!({ "id": THREAD, "result": { "thread": { "id": "t-1" } } }));
        let mut talk = Talk::default();
        talk.say(&"Go".into());
        let change =
            json!({ "path": "/work/a.rs", "kind": { "type": "update", "move_path": null }, "diff": "@@ -1 +1 @@\n-a\n+b\n" });
        let lines = [
            json!({ "method": "turn/started", "params": { "turn": { "id": "u" } } }),
            json!({ "method": "item/agentMessage/delta", "params": { "delta": "Hi" } }),
            json!({ "method": "item/completed", "params": { "item": { "type": "agentMessage", "id": "m", "text": "Hi." } } }),
            json!({ "method": "item/commandExecution/requestApproval", "id": 7, "params": { "command": "ls" } }),
            json!({ "method": "item/completed", "params": { "item": { "type": "fileChange", "id": "f", "changes": [change], "status": "completed" } } }),
            json!({ "method": "turn/completed", "params": { "turn": { "id": "u", "status": "completed" } } }),
        ];
        let mut asked = None;
        for line in &lines {
            for news in codex.heard(line).0 {
                if let News::Ask(ask) = &news {
                    asked = Some(ask.clone());
                    assert_eq!(codex.order(Order::Stop)[0]["params"]["turnId"], "u");
                }
                talk.heard(news);
            }
        }
        let no = codex.order(Order::Answer(asked.unwrap(), Reply::No(String::new())));
        assert_eq!(no, [json!({ "id": 7, "result": { "decision": "decline" } })]);
        assert!(matches!(&talk.thread.items[1], Item::Said { text } if text == "Hi."));
        let changes = talk.changes(0..talk.thread.items.len());
        assert_eq!((changes[0].path.as_str(), changes[0].count(), talk.runs()), ("a.rs", (1, 1), false));
    }
}
