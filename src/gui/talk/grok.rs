//! Grok Build, through the Agent Client Protocol that `grok agent stdio` speaks. Written from the published protocol and the
//! documentation of Grok Build.

use super::{Ask, Change, Command, Mode, Model, News, Options, Order, Reply, State, Step, Talks, Wants, Words, claude};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

const HELLO: u64 = 1;
const SIGN_IN: u64 = 2;
const OPEN: u64 = 3;
const EFFORT: u64 = 4;
/// The same once more in the other way to write it, as the documentation has both.
const EFFORT_AGAIN: u64 = 5;
/// From here on, each request is a message of the person.
const SAID: u64 = 10;

/// The method that uses what `grok login` has kept.
const KEPT: &str = "cached_token";

pub struct Grok {
    place: PathBuf,
    options: Options,
    session: Option<String>,
    open: bool,
    waiting: Vec<Words>,
    count: u64,
    /// Steps as they were told so far, as later news only has what changed.
    steps: HashMap<String, Step>,
    server: Option<(String, [String; 3])>,
}

pub fn arguments(options: &Options) -> Vec<String> {
    let mut args = vec!["agent".to_string()];
    if !options.model.is_empty() {
        args.extend(["--model".into(), options.model.clone()]);
    }
    if options.mode == Mode::Full {
        args.push("--always-approve".into());
    }
    args.push("stdio".into());
    args
}

/// What is different between two texts, with a little around it.
fn difference(path: String, old: Option<&str>, new: &str) -> Change {
    const AROUND: usize = 3;
    let Some(old) = old else { return Change::whole(&path, new, '+') };
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[same..].iter().rev().zip(b[same..].iter().rev()).take_while(|(x, y)| x == y).count();
    let from = same.saturating_sub(AROUND);
    let line = |sign: char, text: &&str| format!("{sign}{text}");
    let mut lines: Vec<String> = a[from..same].iter().map(|l| line(' ', l)).collect();
    lines.extend(a[same..a.len() - end].iter().map(|l| line('-', l)));
    lines.extend(b[same..b.len() - end].iter().map(|l| line('+', l)));
    lines.extend(a[a.len() - end..].iter().take(AROUND).map(|l| line(' ', l)));
    let at = from as u64 + 1;
    Change { path, hunks: vec![super::Hunk { old: at, new: at, lines }] }
}

impl Grok {
    pub fn new(place: PathBuf, options: Options, session: Option<String>) -> Self {
        let (waiting, steps) = (Vec::new(), HashMap::new());
        Self { place, options, session, open: false, waiting, count: SAID, steps, server: None }
    }

    /// Something it can use besides what it has: a program, and what that is started with.
    pub fn with_server(self, server: Option<(String, [String; 3])>) -> Self {
        Self { server, ..self }
    }

    fn near(&self, path: &str) -> String {
        std::path::Path::new(path).strip_prefix(&self.place).map_or(path.into(), |p| p.display().to_string())
    }

    fn request(id: u64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    fn begin(&self) -> Value {
        let servers = self
            .server
            .iter()
            .map(|(program, args)| json!({ "name": crate::browse::NAME, "command": program, "args": args, "env": [] }));
        let mut params = json!({ "cwd": self.place, "mcpServers": servers.collect::<Vec<_>>() });
        match &self.session {
            Some(id) => {
                params["sessionId"] = id.clone().into();
                Self::request(OPEN, "session/load", params)
            }
            None => {
                params["_meta"] = json!({ "autoMode": self.options.mode == Mode::Auto });
                Self::request(OPEN, "session/new", params)
            }
        }
    }

    fn say(&mut self, words: Words) -> Value {
        let pictures = words.images.iter().filter_map(|path| {
            let data = data_encoding::BASE64.encode(&std::fs::read(path).ok()?);
            Some(json!({ "type": "image", "mimeType": claude::picture(path)?, "data": data }))
        });
        let mut prompt: Vec<Value> = pictures.collect();
        if !words.text.is_empty() || prompt.is_empty() {
            prompt.push(json!({ "type": "text", "text": words.text }));
        }
        self.count += 1;
        Self::request(self.count, "session/prompt", json!({ "sessionId": self.session, "prompt": prompt }))
    }

    /// The models and efforts it has, from the options of a session.
    fn models(result: &Value) -> Vec<Model> {
        let choices = |id: &str| -> Vec<(String, String)> {
            let all = result["configOptions"].as_array().into_iter().flatten();
            let option = all.into_iter().find(|o| o["id"] == id || o["category"] == id);
            let list = option.into_iter().flat_map(|o| o["options"].as_array().into_iter().flatten());
            // They can be in groups.
            let flat = list.flat_map(|o| o["options"].as_array().cloned().unwrap_or_else(|| vec![o.clone()]));
            flat.filter_map(|o| {
                let id = o["value"].as_str()?.to_string();
                Some((id.clone(), o["name"].as_str().map_or(id, String::from)))
            })
            .collect()
        };
        let efforts: Vec<String> = choices("reasoning_effort").into_iter().map(|(id, _)| id).collect();
        let models = choices("model");
        if models.is_empty() {
            // Here each model has its own efforts.
            let list = result["models"]["availableModels"].as_array().into_iter().flatten();
            return list
                .filter_map(|m| {
                    let id = m["modelId"].as_str()?.to_string();
                    let own = m["_meta"]["reasoningEfforts"].as_array().into_iter().flatten();
                    let own: Vec<String> = own.filter_map(|e| e["value"].as_str().map(String::from)).collect();
                    let (name, efforts) =
                        (m["name"].as_str().unwrap_or(&id).into(), if own.is_empty() { efforts.clone() } else { own });
                    Some(Model { name, id, efforts, ..Model::default() })
                })
                .collect();
        }
        models.into_iter().map(|(id, name)| Model { id, name, efforts: efforts.clone(), ..Model::default() }).collect()
    }

    fn step(&mut self, call: &Value) -> Option<Step> {
        let id = call["toolCallId"].as_str()?.to_string();
        let input = &call["rawInput"];
        let place = call["locations"][0]["path"].as_str().map(|p| self.near(p));
        let title = call["title"].as_str().map(String::from);
        let text = |key: &str| input[key].as_str().map(String::from);
        let told = match call["kind"].as_str() {
            Some("execute") => Some(("Ran", text("command").or(title))),
            Some("read") => Some(("Read", place.or(title))),
            Some("edit" | "move") => Some(("Edited", place.or(title))),
            Some("delete") => Some(("Deleted", place.or(title))),
            Some("search") => Some(("Searched for", text("pattern").or(text("query")).or(title))),
            Some("fetch") => Some(("Read", text("url").or(title))),
            Some(_) => Some(("Used", text("tool_name").or(title))),
            None => title.map(|title| ("Used", Some(title))),
        };
        let known = self.steps.entry(id.clone()).or_insert_with(|| {
            let (verb, what, output, changes) = ("Used".into(), String::new(), String::new(), Vec::new());
            Step { id, verb, what, output, state: State::Runs, changes }
        });
        if let Some((verb, what)) = told {
            // A name alone does not say what kind of thing it is.
            if call["kind"].is_string() {
                known.verb = verb.into();
            }
            known.what = what.unwrap_or_else(|| known.what.clone());
        }
        let parts = call["content"].as_array().cloned().unwrap_or_default();
        let said: Vec<&str> = parts.iter().filter_map(|p| p["content"]["text"].as_str()).collect();
        if !said.is_empty() {
            known.output = said.join("\n");
        } else if let Some(out) = call["rawOutput"].as_str() {
            known.output = out.into();
        } else if let Some(out) = call["rawOutput"]["output"]["OkayOutput"].as_str() {
            // What a tool of another program gives back.
            known.output = out.into();
        }
        let changes: Vec<Change> = (parts.iter().filter(|p| p["type"] == "diff"))
            .filter_map(|p| {
                let path = std::path::Path::new(p["path"].as_str()?);
                let near = path.strip_prefix(&self.place).unwrap_or(path).display().to_string();
                Some(difference(near, p["oldText"].as_str(), p["newText"].as_str()?))
            })
            .collect();
        if !changes.is_empty() {
            known.changes = changes;
        }
        Some(known.clone())
    }

    fn update(&mut self, update: &Value) -> Vec<News> {
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => update["content"]["text"].as_str().map(|t| News::Text(t.into())).into_iter().collect(),
            "agent_thought_chunk" => update["content"]["text"].as_str().map(|t| News::Thinks(t.into())).into_iter().collect(),
            "tool_call" | "tool_call_update" => {
                let Some(step) = self.step(update) else { return Vec::new() };
                match update["status"].as_str() {
                    Some(state @ ("completed" | "failed")) => {
                        let (id, output, changes) = (step.id.clone(), step.output.clone(), step.changes.clone());
                        self.steps.remove(&id);
                        let fresh = Step { output: String::new(), changes: Vec::new(), ..step };
                        vec![News::Step(fresh), News::Went { id, output, failed: state == "failed", changes }]
                    }
                    // What it gives back comes with its end.
                    _ => vec![News::Step(Step { output: String::new(), changes: Vec::new(), ..step })],
                }
            }
            "available_commands_update" => {
                let list = update["availableCommands"].as_array().into_iter().flatten();
                let commands = list.filter_map(|c| {
                    let about = c["description"].as_str().unwrap_or_default().into();
                    Some(Command { name: c["name"].as_str()?.trim_start_matches('/').into(), about })
                });
                vec![News::Commands(commands.collect())]
            }
            "usage_update" => {
                let (used, size) = (update["used"].as_u64(), update["size"].as_u64());
                used.map(|used| News::Context { used, size }).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn answered(&mut self, id: u64, line: &Value) -> (Vec<News>, Vec<Value>) {
        let problem = line["error"]["message"].as_str().map(String::from);
        let result = &line["result"];
        match (id, problem) {
            (HELLO, None) => {
                let mut ways = result["authMethods"].as_array().into_iter().flatten();
                match ways.any(|m| m["id"] == KEPT) {
                    true => (Vec::new(), vec![Self::request(SIGN_IN, "authenticate", json!({ "methodId": KEPT }))]),
                    // Opening a page to sign in is nothing to do unasked, so this says by itself what is missing.
                    false => (Vec::new(), vec![self.begin()]),
                }
            }
            (SIGN_IN, None) => (Vec::new(), vec![self.begin()]),
            (OPEN, None) => {
                self.session = result["sessionId"].as_str().map(String::from).or(self.session.take());
                self.open = true;
                let mut news: Vec<News> = self.session.clone().map(News::Session).into_iter().collect();
                let models = Self::models(result);
                let knows_effort = models.iter().any(|m| m.efforts.contains(&self.options.effort));
                if !models.is_empty() {
                    news.push(News::Models(models));
                }
                let mut back = Vec::new();
                if knows_effort {
                    let effort = json!({
                        "sessionId": self.session, "configId": "reasoning_effort", "type": "id", "value": self.options.effort
                    });
                    back.push(Self::request(EFFORT, "session/set_config_option", effort));
                }
                let waiting = std::mem::take(&mut self.waiting);
                back.extend(waiting.into_iter().map(|words| self.say(words)).collect::<Vec<_>>());
                (news, back)
            }
            (HELLO | SIGN_IN | OPEN, Some(problem)) => {
                let help = "Open Grok Build in a terminal once to sign in, or run: grok login";
                (vec![News::Ended { problem: Some(format!("{problem}\n{help}")) }], Vec::new())
            }
            (EFFORT, Some(_)) => {
                let value = json!({ "value": self.options.effort });
                let effort = json!({ "sessionId": self.session, "configId": "reasoning_effort", "value": value });
                (Vec::new(), vec![Self::request(EFFORT_AGAIN, "session/set_config_option", effort)])
            }
            (EFFORT | EFFORT_AGAIN, _) => (Vec::new(), Vec::new()),
            (id, problem) if id == self.count => {
                self.steps.clear();
                let problem = problem.or_else(|| match result["stopReason"].as_str() {
                    Some("refusal") => Some("It declined to go on with this".into()),
                    Some("max_tokens") => Some("It reached the most it can write at once".into()),
                    Some("max_turn_requests") => Some("It reached the most steps for one turn".into()),
                    _ => None,
                });
                (vec![News::Ended { problem }], Vec::new())
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// The answer of this kind that it offers.
    fn option(raw: &Value, kinds: &[&str]) -> Option<Value> {
        let options = raw["options"].as_array()?;
        kinds.iter().find_map(|kind| options.iter().find(|o| o["kind"] == **kind)).map(|o| o["optionId"].clone())
    }

    fn decide(id: &Value, raw: &Value, reply: &Reply) -> Value {
        let kinds: &[&str] = match reply {
            Reply::Yes | Reply::Answers(_) => &["allow_once", "allow_always"],
            Reply::Always => &["allow_always", "allow_once"],
            Reply::No(_) => &["reject_once", "reject_always"],
        };
        let outcome = match Self::option(raw, kinds) {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            None => json!({ "outcome": "cancelled" }),
        };
        json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } })
    }
}

impl Talks for Grok {
    fn hello(&mut self) -> Vec<Value> {
        let client = json!({ "name": "kinwire", "title": "Kinwire", "version": env!("CARGO_PKG_VERSION") });
        // It reads files and runs commands by itself, so nothing of that is offered.
        let can = json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false });
        let params = json!({ "protocolVersion": 1, "clientCapabilities": can, "clientInfo": client });
        vec![Self::request(HELLO, "initialize", params)]
    }

    fn heard(&mut self, line: &Value) -> (Vec<News>, Vec<Value>) {
        let Some(method) = line["method"].as_str() else {
            return line["id"].as_u64().map_or_else(Default::default, |id| self.answered(id, line));
        };
        let (id, params) = (&line["id"], &line["params"]);
        if method == "session/update" {
            // What was said before is told once more when a session is opened again, and it is known here.
            return (if self.open { self.update(&params["update"]) } else { Vec::new() }, Vec::new());
        }
        if method == "session/request_permission" {
            let call = &params["toolCall"];
            let edits = call["kind"] == "edit";
            if edits && self.options.mode == Mode::Edits {
                return (Vec::new(), vec![Self::decide(id, params, &Reply::Yes)]);
            }
            let step = self.step(call);
            let detail = step.as_ref().map(|s| s.what.clone()).unwrap_or_default();
            let title = match call["kind"].as_str() {
                Some("execute") => "Run this command?".to_string(),
                Some("edit") => "Change this file?".into(),
                Some("delete") => "Delete this file?".into(),
                _ => "Allow this step?".into(),
            };
            let always = Self::option(params, &["allow_always"]).is_some();
            let ask = Ask { id: id.clone(), title, detail, wants: Wants::Leave { always }, raw: params.clone() };
            return (vec![News::Ask(Box::new(ask))], Vec::new());
        }
        if id.is_null() {
            return (Vec::new(), Vec::new());
        }
        let error = json!({ "code": -32601, "message": "Kinwire does not know this request" });
        (Vec::new(), vec![json!({ "jsonrpc": "2.0", "id": id, "error": error })])
    }

    fn order(&mut self, order: Order) -> Vec<Value> {
        match order {
            Order::Say(words) if self.open => vec![self.say(words)],
            Order::Say(words) => {
                self.waiting.push(words);
                Vec::new()
            }
            Order::Stop => {
                vec![json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": self.session } })]
            }
            Order::Answer(ask, reply) => vec![Self::decide(&ask.id, &ask.raw, &reply)],
            Order::Mode(mode) => {
                // What it asks itself counts from the next start on. Whether files need a yes is decided here.
                self.options.mode = mode;
                Vec::new()
            }
            Order::Remote(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Talk;
    use super::*;

    fn grok(mode: Mode, session: Option<&str>) -> Grok {
        Grok::new("/work".into(), Options { mode, ..Options::default() }, session.map(String::from))
    }

    #[test]
    fn a_conversation_begins_signs_in_and_what_was_said_early_waits() {
        let mut g = grok(Mode::Auto, None);
        assert_eq!(g.hello()[0]["params"]["protocolVersion"], 1);
        assert!(g.order(Order::Say("Hello".into())).is_empty());
        let ways = json!({ "authMethods": [{ "id": "grok.com" }, { "id": "cached_token" }] });
        let (_, back) = g.heard(&json!({ "id": HELLO, "result": ways }));
        assert_eq!((&back[0]["method"], &back[0]["params"]["methodId"]), (&json!("authenticate"), &json!("cached_token")));
        let (_, back) = g.heard(&json!({ "id": SIGN_IN, "result": {} }));
        assert_eq!((&back[0]["method"], &back[0]["params"]["_meta"]["autoMode"]), (&json!("session/new"), &json!(true)));
        let options = json!([
            { "id": "model", "type": "select", "options": [{ "value": "grok-4.6", "name": "Grok 4.6" }] },
            { "id": "reasoning_effort", "type": "select", "options": [{ "name": "All", "options": [{ "value": "high" }] }] }
        ]);
        let (news, back) = g.heard(&json!({ "id": OPEN, "result": { "sessionId": "s-1", "configOptions": options } }));
        assert_eq!(news[0], News::Session("s-1".into()));
        let News::Models(models) = &news[1] else { panic!("no models") };
        assert_eq!((models[0].name.as_str(), &models[0].efforts), ("Grok 4.6", &vec!["high".to_string()]));
        assert_eq!((&back[0]["method"], &back[0]["params"]["prompt"][0]["text"]), (&json!("session/prompt"), &json!("Hello")));

        // Nobody is signed in: it says what to do, and opens nothing by itself.
        let mut g = grok(Mode::Auto, None);
        let (_, back) = g.heard(&json!({ "id": HELLO, "result": { "authMethods": [{ "id": "grok.com" }] } }));
        assert_eq!(back[0]["method"], "session/new");
        let (news, _) = g.heard(&json!({ "id": OPEN, "error": { "code": -32000, "message": "Authentication required" } }));
        assert!(matches!(&news[0], News::Ended { problem: Some(p) } if p.contains("grok login")));
    }

    #[test]
    fn a_turn_is_told_step_by_step() {
        let mut g = grok(Mode::Supervised, Some("s-1"));
        let update = |update: Value| json!({ "method": "session/update", "params": { "sessionId": "s-1", "update": update } });
        let chunk =
            |text: &str| update(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }));
        assert_eq!(g.heard(&json!({ "id": HELLO, "result": {} })).1[0]["method"], "session/load");
        // What was said before is not said again.
        assert!(g.heard(&chunk("Old")).0.is_empty());
        g.heard(&json!({ "id": OPEN, "result": {} }));
        let sent = g.order(Order::Say("Fix it".into()));
        let mut talk = Talk::default();
        talk.say(&"Fix it".into());
        let edit = json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "b", "status": "completed",
            "content": [{ "type": "diff", "path": "/work/a.rs", "oldText": "1\n2\n3\n4\n5\n6", "newText": "1\n2\n3\n4\nfive\n6" }]
        });
        for line in [
            chunk("I "),
            chunk("look."),
            update(
                json!({ "sessionUpdate": "tool_call", "toolCallId": "a", "title": "`ls`", "kind": "execute", "rawInput": { "command": "ls" } }),
            ),
            update(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "a", "status": "completed",
                "content": [{ "type": "content", "content": { "type": "text", "text": "a.rs" } }] })),
            update(
                json!({ "sessionUpdate": "tool_call", "toolCallId": "b", "title": "Edit", "kind": "edit", "locations": [{ "path": "/work/a.rs" }] }),
            ),
            update(edit),
            json!({ "id": sent[0]["id"], "result": { "stopReason": "end_turn" } }),
        ] {
            for news in g.heard(&line).0 {
                talk.heard(news);
            }
        }
        let items = &talk.thread.items;
        assert!(matches!(&items[1], Item::Said { text } if text == "I look."), "{items:#?}");
        assert!(matches!(&items[2], Item::Step(s) if s.what == "ls" && s.output == "a.rs" && s.state == State::Done));
        let Item::Step(edit) = &items[3] else { panic!("no edit") };
        assert_eq!((edit.what.as_str(), edit.changes[0].count(), edit.changes[0].hunks[0].old), ("a.rs", (1, 1), 2));
        assert!(!talk.runs());
    }

    #[test]
    fn it_asks_and_hears_the_answer() {
        let ask = json!({ "id": 7, "method": "session/request_permission", "params": {
            "toolCall": { "toolCallId": "a", "kind": "edit", "title": "Edit a.rs" },
            "options": [{ "optionId": "y", "kind": "allow_once" }, { "optionId": "n", "kind": "reject_once" }]
        } });
        let mut g = grok(Mode::Supervised, None);
        let (news, _) = g.heard(&ask);
        let News::Ask(asked) = &news[0] else { panic!("it did not ask") };
        assert_eq!((asked.title.as_str(), &asked.wants), ("Change this file?", &Wants::Leave { always: false }));
        let chosen = |g: &mut Grok, reply| g.order(Order::Answer(asked.clone(), reply))[0]["result"]["outcome"].clone();
        assert_eq!(chosen(&mut g, Reply::Yes)["optionId"], "y");
        assert_eq!(chosen(&mut g, Reply::No(String::new()))["optionId"], "n");
        // Where files may be changed, nobody has to be asked about that.
        g.order(Order::Mode(Mode::Edits));
        assert_eq!(g.heard(&ask).1[0]["result"]["outcome"]["optionId"], "y");
        let (_, back) = g.heard(&json!({ "id": 9, "method": "fs/read_text_file", "params": {} }));
        assert_eq!(back[0]["error"]["code"], -32601);
    }

    use super::super::Item;
}
