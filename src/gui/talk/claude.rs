//! Claude Code, as its own SDKs talk to it: `claude -p` with JSON in both directions. Also with models on this computer.

use super::{
    Ask, Change, Command, Hunk, Mind, Mode, Model, News, Options, Order, Question, Reply, Spent, State, Step, Talks, Wants,
};
use serde_json::{Value, json};
use std::path::PathBuf;

pub fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Supervised => "manual",
        Mode::Edits => "acceptEdits",
        Mode::Auto => "auto",
        Mode::Plan => "plan",
        Mode::Full => "bypassPermissions",
    }
}

pub fn arguments(options: &Options, session: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["-p", "--output-format", "stream-json", "--input-format", "stream-json", "--verbose"]
        .into_iter()
        .chain(["--include-partial-messages", "--permission-prompt-tool", "stdio", "--permission-mode", mode(options.mode)])
        .map(String::from)
        .collect();
    // Without it, only that it thinks is told. It counts for this program alone.
    args.extend(["--settings", r#"{"showThinkingSummaries":true}"#].map(String::from));
    for (name, value) in [("--model", &options.model), ("--effort", &options.effort)] {
        if !value.is_empty() {
            args.extend([name.to_string(), value.clone()]);
        }
    }
    if let Some(window) = options.window {
        args.extend(["--autocompact".into(), window.to_string()]);
    }
    args.extend(session.into_iter().flat_map(|id| ["--resume".to_string(), id.to_string()]));
    args
}

/// For asking which models there are. Nothing of the person's settings is loaded, so no hook takes it for a session.
pub fn only_asks() -> Vec<String> {
    let mut args = arguments(&Options::default(), None);
    args.extend(["--setting-sources", "", "--strict-mcp-config", "--no-session-persistence"].map(String::from));
    args
}

pub struct Claude {
    place: PathBuf,
    count: u64,
    remote: bool,
}

impl Claude {
    pub fn new(place: PathBuf) -> Self {
        Self { place, count: 0, remote: false }
    }

    /// Shows the session in the Claude app as well, from where the person can go on with it.
    pub fn with_remote(self, remote: bool) -> Self {
        Self { remote, ..self }
    }

    fn control(&mut self, request: Value) -> Value {
        self.count += 1;
        json!({ "type": "control_request", "request_id": format!("kinwire-{}", self.count), "request": request })
    }

    /// Paths in the project without the way to it.
    fn near(&self, path: &str) -> String {
        std::path::Path::new(path).strip_prefix(&self.place).map_or(path.into(), |p| p.display().to_string())
    }

    fn words(&self, tool: &str, input: &Value) -> (String, String) {
        let get = |key: &str| input[key].as_str().unwrap_or_default().to_string();
        let file = || self.near(&get("file_path"));
        let (verb, what) = match tool {
            "Bash" => ("Ran", get("command")),
            "Read" => ("Read", file()),
            "Write" => ("Wrote", file()),
            "Edit" | "MultiEdit" => ("Edited", file()),
            "NotebookEdit" => ("Edited", self.near(&get("notebook_path"))),
            "Glob" | "Grep" => ("Searched for", get("pattern")),
            "WebSearch" => ("Searched the web for", get("query")),
            "WebFetch" => ("Read", get("url")),
            "Task" | "Agent" => ("Asked a helper:", get("description")),
            "Skill" => ("Used the skill", get("skill")),
            "AskUserQuestion" => ("Asked", input["questions"][0]["question"].as_str().unwrap_or_default().into()),
            "ExitPlanMode" => ("Made a plan", String::new()),
            // `mcp__server__tool`, also with the name of a plugin in it.
            other if other.strip_prefix("mcp__").is_some_and(|rest| rest.starts_with(crate::browse::NAME)) => {
                let (verb, what) = browsed(other.rsplit("__").next().unwrap_or_default(), input);
                return (verb.into(), what);
            }
            other if other.strip_prefix("mcp__").is_some_and(|rest| rest.starts_with(crate::operate::NAME)) => {
                let (verb, what) = operated(other.rsplit("__").next().unwrap_or_default(), input);
                return (verb.into(), what);
            }
            other => match other.strip_prefix("mcp__").and_then(|rest| rest.rsplit_once("__")) {
                Some((server, tool)) => {
                    let server = server.rsplit('_').next().unwrap_or(server);
                    return ("Used".into(), format!("{tool} of {server}"));
                }
                None => ("Used", other.to_string()),
            },
        };
        (verb.into(), what)
    }

    fn asks(&self, id: &Value, request: &Value) -> Ask {
        let (tool, input) = (request["tool_name"].as_str().unwrap_or_default(), &request["input"]);
        let (_, what) = self.words(tool, input);
        let always = request["permission_suggestions"].as_array().is_some_and(|s| !s.is_empty());
        let (title, detail, wants) = match tool {
            "AskUserQuestion" => {
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                let list = input["questions"].as_array().into_iter().flatten().map(|q| Question {
                    text: text(&q["question"]),
                    several: q["multiSelect"].as_bool().unwrap_or_default(),
                    options: (q["options"].as_array().into_iter().flatten())
                        .map(|o| (text(&o["label"]), text(&o["description"])))
                        .collect(),
                });
                ("It has a question".to_string(), String::new(), Wants::Answers(list.collect()))
            }
            "ExitPlanMode" => {
                let plan = input["plan"].as_str().unwrap_or_default().to_string();
                ("Go on with this plan?".into(), String::new(), Wants::Plan(plan))
            }
            "Bash" => ("Run this command?".into(), what, Wants::Leave { always }),
            "Write" => ("Write this file?".into(), proposed(what, input), Wants::Leave { always }),
            "Edit" | "MultiEdit" | "NotebookEdit" => ("Change this file?".into(), proposed(what, input), Wants::Leave { always }),
            _ if tool.starts_with("mcp__") && tool.contains(crate::browse::NAME) => {
                let title = match tool.rsplit("__").next().unwrap_or_default() {
                    "open" => "Open this page?",
                    "click" => "Click this in the browser?",
                    "type" => "Type this in the browser?",
                    "press" => "Press this key in the browser?",
                    "script" => "Run this in the page?",
                    "read" | "picture" | "console" | "wait" => "Look at the page in the browser?",
                    _ => "Use the browser?",
                };
                (title.into(), what, Wants::Leave { always })
            }
            _ if tool.starts_with("mcp__") && tool.contains(crate::operate::NAME) => {
                let title = match tool.rsplit("__").next().unwrap_or_default() {
                    "apps" => "See which apps are open?",
                    "use_app" => "Ask you for this app?",
                    "look" => "Look at this app?",
                    "click" => "Click this on your computer?",
                    "drag" => "Drag this on your computer?",
                    "scroll" => "Scroll there on your computer?",
                    "type" => "Type this on your computer?",
                    "press" => "Press this key on your computer?",
                    _ => "Use your computer?",
                };
                (title.into(), what, Wants::Leave { always })
            }
            _ => {
                let name = request["display_name"].as_str().unwrap_or(tool);
                (format!("Use {name}?"), what, Wants::Leave { always })
            }
        };
        Ask { id: id.clone(), title, detail, wants, raw: request.clone() }
    }

    fn changes(&self, result: &Value) -> Vec<Change> {
        let Some(path) = result["filePath"].as_str() else { return Vec::new() };
        let path = self.near(path);
        if result["type"] == "create" {
            return vec![Change::whole(&path, result["content"].as_str().unwrap_or_default(), '+')];
        }
        let hunks: Vec<Hunk> = (result["structuredPatch"].as_array().into_iter().flatten())
            .map(|h| Hunk {
                old: h["oldStart"].as_u64().unwrap_or(1),
                new: h["newStart"].as_u64().unwrap_or(1),
                lines: h["lines"].as_array().into_iter().flatten().filter_map(|l| Some(l.as_str()?.to_string())).collect(),
            })
            .collect();
        if hunks.is_empty() { Vec::new() } else { vec![Change { path, hunks }] }
    }
}

/// What was done in the browser, in words.
fn browsed(tool: &str, input: &Value) -> (&'static str, String) {
    let get = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let some = |key: &str| input[key].as_f64().map(|n| n.to_string());
    match tool {
        "open" => ("Opened", get("url")),
        "read" => ("Read the page", String::new()),
        "click" => {
            let place = || Some(format!("at {}, {}", some("x")?, some("y")?));
            let what =
                Some(get("what")).filter(|w| !w.is_empty()).or_else(place).or_else(|| some("number").map(|n| format!("[{n}]")));
            ("Clicked", what.unwrap_or_default())
        }
        "type" => ("Typed", get("text")),
        "press" => ("Pressed", get("key")),
        "scroll" => ("Scrolled", String::new()),
        "picture" => ("Looked at the page", String::new()),
        "wait" => ("Waited for", Some(get("text")).filter(|t| !t.is_empty()).unwrap_or_else(|| "the page".into())),
        "script" => ("Ran in the page", get("code")),
        "console" => ("Read the console", String::new()),
        "size" => {
            ("Resized the page", some("width").zip(some("height")).map_or("to fit".into(), |(w, h)| format!("to {w} by {h}")))
        }
        _ => ("Used the browser", String::new()),
    }
}

/// What was done with the apps of this computer, in words.
fn operated(tool: &str, input: &Value) -> (&'static str, String) {
    let get = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let place = || format!("at {}, {}", input["x"].as_f64().unwrap_or_default(), input["y"].as_f64().unwrap_or_default());
    match tool {
        "apps" => ("Looked which apps are open", String::new()),
        "use_app" => ("Asked to use", get("app")),
        "look" => ("Looked at", get("app")),
        "click" => ("Clicked", Some(get("what")).filter(|w| !w.is_empty()).unwrap_or_else(place)),
        "drag" => ("Dragged", place()),
        "scroll" => ("Scrolled", String::new()),
        "type" => ("Typed", get("text")),
        "press" => ("Pressed", get("key")),
        _ => ("Used the computer", String::new()),
    }
}

/// The text of a result, which is one text or a list of parts.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let parts = parts.iter().map(|p| p["text"].as_str().map_or("[a picture]".into(), String::from));
            parts.collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

fn models(answer: &Value) -> Vec<Model> {
    let list = answer["models"].as_array().into_iter().flatten();
    list.filter_map(|m| {
        let id = m["value"].as_str()?;
        let efforts = m["supportedEffortLevels"].as_array().into_iter().flatten();
        Some(Model {
            id: if id == "default" { String::new() } else { id.into() },
            name: match (id, m["description"].as_str().and_then(|d| d.split_once(" · "))) {
                // Which one that is stands before the dot.
                ("default", Some((name, _))) => format!("{name} (usual)"),
                _ => m["displayName"].as_str().unwrap_or(id).into(),
            },
            efforts: efforts.filter_map(|e| Some(e.as_str()?.to_string())).collect(),
            real: m["resolvedModel"].as_str().unwrap_or_default().into(),
            old: m["overflow"].as_bool().unwrap_or_default(),
        })
    })
    .collect()
}

fn commands(answer: &Value) -> Vec<Command> {
    let list = answer["commands"].as_array().into_iter().flatten();
    list.filter_map(|c| Some(Command { name: c["name"].as_str()?.into(), about: c["description"].as_str()?.into() })).collect()
}

/// How much the last answer was based on, and how much fits.
fn context(result: &Value) -> Option<News> {
    let last = result["usage"]["iterations"].as_array()?.last()?;
    let count = |key: &str| last[key].as_u64().unwrap_or_default();
    let used = count("input_tokens") + count("cache_read_input_tokens") + count("cache_creation_input_tokens");
    let sizes = result["modelUsage"].as_object()?.values().filter_map(|m| m["contextWindow"].as_u64());
    Some(News::Context { used: used + count("output_tokens"), size: sizes.max() })
}

/// What fills the place for what it has in mind, as `/context` tells it. This also knows a smaller size that the person chose.
fn mind(answer: &Value) -> Option<[News; 2]> {
    let (used, size) = (answer["totalTokens"].as_u64()?, answer["maxTokens"].as_u64()?);
    let parts = answer["categories"].as_array()?.iter().filter(|c| c["kind"] == "used").filter_map(|c| {
        let name = match c["id"].as_str().unwrap_or_default() {
            "system_prompt" => "Instructions",
            "system_tools" => "Tools",
            "mcp_tools" => "Tools of MCP servers",
            "mcp_instructions" => "Words of MCP servers",
            "custom_agents" => "Agents",
            "memory_files" => "Memory and CLAUDE.md",
            "messages" => "This conversation",
            _ => c["name"].as_str()?,
        };
        Some((name.to_string(), c["tokens"].as_u64().filter(|n| *n > 0)?))
    });
    let until = answer["autoCompactThreshold"].as_u64().filter(|_| answer["isAutoCompactEnabled"] == true);
    Some([News::Context { used, size: Some(size) }, News::Mind(Mind { parts: parts.collect(), until })])
}

/// Everything since the conversation began, for all models that worked on it.
fn spent(result: &Value) -> Option<News> {
    let mut all = Spent::default();
    for model in result["modelUsage"].as_object()?.values() {
        let count = |key: &str| model[key].as_u64().unwrap_or_default();
        all.input += count("inputTokens") + count("cacheCreationInputTokens");
        all.cached += count("cacheReadInputTokens");
        all.output += count("outputTokens");
        all.dollars += model["costUSD"].as_f64().unwrap_or_default();
    }
    (!all.is_nothing()).then_some(News::Spent(all))
}

/// The kinds of pictures a model can look at.
pub fn picture(path: &std::path::Path) -> Option<&'static str> {
    Some(match path.extension()?.to_str()?.to_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

impl Talks for Claude {
    fn hello(&mut self) -> Vec<Value> {
        let mut hello = vec![self.control(json!({ "subtype": "initialize", "hooks": null }))];
        hello.extend(self.remote.then(|| self.order(Order::Remote(true))).into_iter().flatten());
        hello
    }

    fn heard(&mut self, line: &Value) -> (Vec<News>, Vec<Value>) {
        // What helpers do is a part of the step that asked them.
        let own = line["parent_tool_use_id"].is_null();
        let news = match line["type"].as_str().unwrap_or_default() {
            "control_response" => {
                let answer = &line["response"]["response"];
                if let Some(link) = answer["session_url"].as_str() {
                    // It is opened with a click, so it has to be what it says.
                    let link = Some(link.to_string()).filter(|l| l.starts_with("https://claude.ai/"));
                    return (vec![News::Remote(link)], Vec::new());
                }
                if let Some(mind) = mind(answer) {
                    return (mind.into(), Vec::new());
                }
                let (models, commands) = (models(answer), commands(answer));
                let commands = (!commands.is_empty()).then_some(News::Commands(commands));
                // The models last, as whoever only asks for them leaves then.
                commands.into_iter().chain((!models.is_empty()).then_some(News::Models(models))).collect()
            }
            "system" => match line["subtype"].as_str().unwrap_or_default() {
                "init" => {
                    let id = line["session_id"].as_str().unwrap_or_default().to_string();
                    let mut news = vec![News::Session(id), News::Began];
                    if let Some(model) = line["model"].as_str().filter(|m| !m.is_empty()) {
                        news.push(News::Using(model.into()));
                    }
                    news
                }
                "bridge_state" if matches!(line["state"].as_str(), Some("failed" | "disconnected")) => vec![News::Remote(None)],
                "compact_boundary" => vec![News::Note { text: "What came before was summarised".into(), bad: false }],
                _ => Vec::new(),
            },
            "stream_event" if own => {
                let text = line["event"]["delta"]["text"].as_str().filter(|_| line["event"]["delta"]["type"] == "text_delta");
                let thinks = line["event"]["delta"]["thinking"].as_str().map(|t| News::Thinks(t.into()));
                text.map(|t| News::Text(t.into())).or(thinks).into_iter().collect()
            }
            "assistant" if own => {
                let parts = line["message"]["content"].as_array().into_iter().flatten();
                let news = parts.filter_map(|p| match p["type"].as_str()? {
                    "text" => Some(News::Said(p["text"].as_str()?.into())),
                    "thinking" => Some(News::Thought(p["thinking"].as_str()?.into())),
                    "tool_use" => {
                        let (verb, what) = self.words(p["name"].as_str()?, &p["input"]);
                        let (id, output, state) = (p["id"].as_str()?.into(), String::new(), State::Runs);
                        Some(News::Step(Step { id, verb, what, output, state, changes: Vec::new() }))
                    }
                    _ => None,
                });
                news.collect()
            }
            "user" if own => {
                let parts = line["message"]["content"].as_array().into_iter().flatten();
                let news = parts.filter(|p| p["type"] == "tool_result").filter_map(|p| {
                    Some(News::Went {
                        id: p["tool_use_id"].as_str()?.into(),
                        output: text_of(&p["content"]),
                        failed: p["is_error"].as_bool().unwrap_or_default(),
                        changes: self.changes(&line["tool_use_result"]),
                    })
                });
                news.collect()
            }
            "control_request" => {
                let (id, request) = (&line["request_id"], &line["request"]);
                if request["subtype"] == "can_use_tool" {
                    return (vec![News::Ask(Box::new(self.asks(id, request)))], Vec::new());
                }
                let error = json!({ "subtype": "error", "request_id": id, "error": "Kinwire does not know this request" });
                return (Vec::new(), vec![json!({ "type": "control_response", "response": error })]);
            }
            "control_cancel_request" => vec![News::Gone(line["request_id"].clone())],
            "rate_limit_event" => {
                let info = &line["rate_limit_info"];
                let mut news = Vec::new();
                if let Some(limits) = crate::usage::Limits::from_event(info) {
                    news.push(News::Limit(crate::usage::Line {
                        session_id: line["session_id"].as_str().unwrap_or_default().into(),
                        rate_limits: Some(limits),
                        ..crate::usage::Line::default()
                    }));
                }
                if info["status"] == "rejected" {
                    let at = info["resetsAt"].as_i64().unwrap_or_default() * 1000 - crate::wire::now();
                    let minutes = (at.max(0) / 60_000) as u64;
                    let text = format!("The limit of the plan is reached. It starts anew in {}", crate::tui::view::soon(minutes));
                    news.push(News::Note { text, bad: true });
                }
                news
            }
            "result" => {
                let failed = line["is_error"].as_bool().unwrap_or_default() || line["subtype"] != "success";
                let errors = line["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
                let words = line["result"].as_str().map_or_else(|| errors.join("\n"), String::from);
                let words = if words.is_empty() { "The turn ended with an error".into() } else { words };
                let ended = News::Ended { problem: failed.then_some(words) };
                // Counted from what it knows already, so this sends nothing to the model.
                let ask = self.control(json!({ "subtype": "get_context_usage", "detail": "summary" }));
                return (context(line).into_iter().chain(spent(line)).chain([ended]).collect(), vec![ask]);
            }
            _ => Vec::new(),
        };
        (news, Vec::new())
    }

    fn order(&mut self, order: Order) -> Vec<Value> {
        match order {
            Order::Say(words) => {
                let pictures = words.images.iter().filter_map(|path| {
                    let data = data_encoding::BASE64.encode(&std::fs::read(path).ok()?);
                    let source = json!({ "type": "base64", "media_type": picture(path)?, "data": data });
                    Some(json!({ "type": "image", "source": source }))
                });
                let mut content: Vec<Value> = pictures.collect();
                if !words.text.is_empty() || content.is_empty() {
                    content.push(json!({ "type": "text", "text": words.text }));
                }
                let message = json!({ "role": "user", "content": content });
                vec![json!({ "type": "user", "message": message, "parent_tool_use_id": null, "session_id": "" })]
            }
            Order::Stop => vec![self.control(json!({ "subtype": "interrupt" }))],
            Order::Remote(on) => vec![self.control(json!({ "subtype": "remote_control", "enabled": on }))],
            Order::Mode(to) => vec![self.control(json!({ "subtype": "set_permission_mode", "mode": mode(to) }))],
            Order::Answer(ask, reply) => {
                let input = &ask.raw["input"];
                let answer = match reply {
                    Reply::Yes if matches!(ask.wants, Wants::Plan(_)) => {
                        let back = json!([{ "type": "setMode", "mode": "default", "destination": "session" }]);
                        json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": back })
                    }
                    Reply::Yes => json!({ "behavior": "allow", "updatedInput": input }),
                    Reply::Always => {
                        // Never longer than this session, whatever was suggested.
                        let mut rules = ask.raw["permission_suggestions"].clone();
                        for rule in rules.as_array_mut().into_iter().flatten() {
                            rule["destination"] = "session".into();
                        }
                        json!({ "behavior": "allow", "updatedInput": input, "updatedPermissions": rules })
                    }
                    Reply::Answers(answers) => {
                        let mut input = input.clone();
                        let questions = input["questions"].as_array().cloned().unwrap_or_default();
                        let named =
                            questions.iter().zip(answers).filter_map(|(q, a)| Some((q["question"].as_str()?.into(), a.into())));
                        input["answers"] = Value::Object(named.collect());
                        json!({ "behavior": "allow", "updatedInput": input })
                    }
                    Reply::No(words) => {
                        let words = match words.is_empty() {
                            true => "The user declined this. Do not try it in another way; go on without it or ask.".to_string(),
                            false => format!("The user declined this and said: {words}"),
                        };
                        json!({ "behavior": "deny", "message": words })
                    }
                };
                let response = json!({ "subtype": "success", "request_id": ask.id, "response": answer });
                vec![json!({ "type": "control_response", "response": response })]
            }
        }
    }
}

/// Which file it is about, and below that the lines that would go and come.
fn proposed(file: String, input: &Value) -> String {
    let mut out = vec![file];
    let edits = input["edits"].as_array().map_or_else(|| vec![input], |all| all.iter().collect());
    for edit in edits {
        let lines = |sign: char, name: &str| -> Vec<String> {
            edit[name].as_str().unwrap_or_default().lines().map(|line| format!("{sign} {line}")).collect()
        };
        let new = ["new_string", "new_source", "content"].into_iter().flat_map(|name| lines('+', name));
        let all: Vec<String> = lines('−', "old_string").into_iter().chain(new).collect();
        if edit["edit_mode"] == "delete" {
            out.push("This cell is deleted".into());
        } else if edit["replace_all"] == true {
            out.push("Everywhere in the file:".into());
        }
        out.extend(all);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Talk};
    use super::*;

    /// Written down from a real session of Claude Code 2.1.352, and cut to what matters.
    const RECORDED: &str = include_str!("recorded.jsonl");

    #[test]
    fn a_real_session_is_understood() {
        let mut claude = Claude::new("/work".into());
        assert_eq!(claude.hello()[0]["request"]["subtype"], "initialize");
        let mut talk = Talk::default();
        talk.say(&"Make a file".into());
        let mut answers = Vec::new();
        for line in RECORDED.lines() {
            let (news, _) = claude.heard(&serde_json::from_str(line).unwrap());
            for news in news {
                if let News::Ask(ask) = &news {
                    let reply = match &ask.wants {
                        Wants::Answers(q) => Reply::Answers(vec![q[0].options[0].0.clone()]),
                        _ => Reply::Always,
                    };
                    answers.push(claude.order(Order::Answer(ask.clone(), reply)).remove(0));
                }
                talk.heard(news);
            }
        }
        let steps = talk.thread.items.iter().filter_map(|i| match i {
            Item::Step(s) => Some((s.verb.as_str(), s.what.as_str(), s.state)),
            _ => None,
        });
        let steps: Vec<_> = steps.collect();
        assert_eq!(
            steps,
            [
                ("Wrote", "a.txt", State::Done),
                ("Edited", "a.txt", State::Done),
                ("Ran", "ls missing-file", State::Failed),
                ("Asked", "Tea or coffee?", State::Done),
            ]
        );
        assert_eq!(talk.changes(0..talk.thread.items.len())[0].count(), (3, 1));
        let said = talk.thread.items.iter().filter(|i| matches!(i, Item::Said { .. })).count();
        assert_eq!((said, talk.runs(), talk.thread.session.is_some()), (2, false, true));
        let first = &answers[0]["response"]["response"];
        assert_eq!((&first["behavior"], &first["updatedPermissions"][0]["destination"]), (&json!("allow"), &json!("session")));
        assert_eq!(answers[2]["response"]["response"]["updatedInput"]["answers"]["Tea or coffee?"], "Tea");
    }

    #[test]
    fn declining_says_why_and_a_plan_ends_planning() {
        let mut claude = Claude::new("/work".into());
        let request = json!({ "type": "control_request", "request_id": "r", "request": { "subtype": "can_use_tool",
            "tool_name": "ExitPlanMode", "input": { "plan": "1. Look" } } });
        let (news, _) = claude.heard(&request);
        let News::Ask(ask) = &news[0] else { panic!("{news:?}") };
        assert_eq!(ask.wants, Wants::Plan("1. Look".into()));
        let yes = claude.order(Order::Answer(ask.clone(), Reply::Yes)).remove(0);
        assert_eq!(yes["response"]["response"]["updatedPermissions"][0]["mode"], "default");
        let no = claude.order(Order::Answer(ask.clone(), Reply::No("Smaller steps".into()))).remove(0);
        assert_eq!(no["response"]["response"]["message"], "The user declined this and said: Smaller steps");
        // What it does not know is answered too, or Claude Code would wait forever.
        let (_, back) = claude.heard(&json!({ "type": "control_request", "request_id": "x", "request": { "subtype": "new" } }));
        assert_eq!(back[0]["response"]["subtype"], "error");
    }

    #[test]
    fn pictures_go_along_and_the_context_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (picture, gone) = (dir.path().join("a.PNG"), dir.path().join("gone.png"));
        std::fs::write(&picture, b"png").unwrap();
        let mut claude = Claude::new("/work".into());
        let words = super::super::Words { text: "Look".into(), images: vec![picture, gone] };
        let sent = claude.order(Order::Say(words)).remove(0);
        let content = &sent["message"]["content"];
        assert_eq!((&content[0]["source"]["media_type"], &content[0]["source"]["data"]), (&json!("image/png"), &json!("cG5n")));
        assert_eq!((&content[1]["text"], content.as_array().unwrap().len()), (&json!("Look"), 2));

        let usage = json!({ "iterations": [{ "input_tokens": 1 }, { "input_tokens": 2, "cache_read_input_tokens": 90, "output_tokens": 8 }] });
        let line =
            json!({ "type": "result", "subtype": "success", "usage": usage, "modelUsage": { "m": { "contextWindow": 200 } } });
        let (news, _) = claude.heard(&line);
        assert_eq!(news, [News::Context { used: 100, size: Some(200) }, News::Ended { problem: None }]);
        // What helpers used with another model counts as well.
        let used = json!({
            "a": { "inputTokens": 5, "cacheCreationInputTokens": 10, "cacheReadInputTokens": 100, "outputTokens": 7, "costUSD": 0.5 },
            "b": { "inputTokens": 1, "outputTokens": 2, "costUSD": 0.25 },
        });
        let (news, _) = claude.heard(&json!({ "type": "result", "subtype": "success", "modelUsage": used }));
        assert_eq!(news[0], News::Spent(Spent { input: 16, cached: 100, output: 9, dollars: 0.75 }));
    }

    #[test]
    fn what_it_does_in_the_browser_is_said_in_words() {
        let claude = Claude::new("/work".into());
        let words = |tool: &str, input: Value| claude.words(&format!("mcp__kinwire_browser__{tool}"), &input);
        assert_eq!(words("open", json!({ "url": "http://localhost:3000" })), ("Opened".into(), "http://localhost:3000".into()));
        assert_eq!(words("click", json!({ "number": 4, "what": "the Order button" })).1, "the Order button");
        assert_eq!(
            (words("click", json!({ "number": 4 })).1, words("click", json!({ "x": 5, "y": 6 })).1),
            ("[4]".into(), "at 5, 6".into())
        );
        let asked = json!({ "tool_name": "mcp__kinwire_browser__open", "input": { "url": "https://example.com" } });
        let ask = claude.asks(&json!("1"), &asked);
        assert_eq!((ask.title.as_str(), ask.detail.as_str()), ("Open this page?", "https://example.com"));
    }

    #[test]
    fn what_it_does_with_apps_is_said_in_words() {
        let claude = Claude::new("/work".into());
        let words = |tool: &str, input: Value| claude.words(&format!("mcp__kinwire_computer__{tool}"), &input);
        assert_eq!(words("look", json!({ "app": "Notes" })), ("Looked at".into(), "Notes".into()));
        assert_eq!(words("click", json!({ "x": 5, "y": 6 })).1, "at 5, 6");
        let asked = json!({ "tool_name": "mcp__kinwire_computer__type", "input": { "text": "Hi" } });
        let ask = claude.asks(&json!("1"), &asked);
        assert_eq!((ask.title.as_str(), ask.detail.as_str()), ("Type this on your computer?", "Hi"));
    }

    #[test]
    fn it_starts_as_the_person_chose() {
        let options = Options { model: "haiku".into(), effort: "low".into(), mode: Mode::Edits, window: None };
        let args = arguments(&options, Some("abc")).join(" ");
        assert!(
            args.ends_with("--model haiku --effort low --resume abc") && args.contains("--permission-mode acceptEdits"),
            "{args}"
        );
        assert!(!arguments(&Options::default(), None).join(" ").contains("--model"));
    }

    #[test]
    fn what_it_has_in_mind_is_told_by_kind() {
        let sized = Options { window: Some(200_000), ..Options::default() };
        assert!(arguments(&sized, None).join(" ").ends_with("--autocompact 200000"));
        let mut claude = Claude::new("/work".into());
        let (_, back) = claude.heard(&json!({ "type": "result", "subtype": "success" }));
        assert_eq!(back[0]["request"], json!({ "subtype": "get_context_usage", "detail": "summary" }));
        // As Claude Code 2.1.352 answers it with that size.
        let kind =
            |id: &str, name: &str, tokens: u64, kind: &str| json!({ "id": id, "name": name, "tokens": tokens, "kind": kind });
        let parts = json!([
            kind("system_prompt", "System prompt", 3209, "used"),
            kind("system_tools_deferred", "System tools (deferred)", 23838, "deferred"),
            kind("skills", "Skills", 2991, "used"),
            kind("mcp_tools", "MCP tools", 0, "used"),
            kind("messages", "Messages", 1596, "used"),
            kind("autocompact_buffer", "Autocompact buffer", 33000, "buffer"),
            kind("free_space", "Free space", 135300, "free"),
        ]);
        let mut answer = json!({
            "categories": parts, "totalTokens": 31700, "maxTokens": 200000, "autoCompactThreshold": 167000, "isAutoCompactEnabled": true
        });
        let heard = |claude: &mut Claude, answer: &Value| {
            claude.heard(&json!({ "type": "control_response", "response": { "subtype": "success", "response": answer } })).0
        };
        let parts = [("Instructions", 3209), ("Skills", 2991), ("This conversation", 1596)].map(|(n, t)| (n.to_string(), t));
        let mind = Mind { parts: parts.into(), until: Some(167_000) };
        assert_eq!(heard(&mut claude, &answer), [News::Context { used: 31_700, size: Some(200_000) }, News::Mind(mind)]);
        answer["isAutoCompactEnabled"] = false.into();
        assert!(matches!(&heard(&mut claude, &answer)[1], News::Mind(Mind { until: None, .. })));
    }

    #[test]
    fn a_limit_of_the_plan_is_kept() {
        let mut claude = Claude::new("/work".into());
        let line = json!({
            "type": "rate_limit_event",
            "session_id": "s-1",
            "rate_limit_info": {
                "status": "allowed",
                "unifiedWindows": { "seven_day_opus": { "utilization": 1.0, "resetsAt": 10 } }
            }
        });
        let (news, _) = claude.heard(&line);
        let News::Limit(limit) = &news[0] else { panic!("{news:?}") };
        assert_eq!(limit.session_id, "s-1");
        assert_eq!(limit.rate_limits.as_ref().unwrap().seven_day_opus.unwrap().used_percentage, 100.0);
        let (news, _) =
            claude.heard(&json!({ "type": "system", "subtype": "init", "session_id": "s-1", "model": "claude-opus-5-5" }));
        assert_eq!(news[2], News::Using("claude-opus-5-5".into()));
    }

    #[test]
    fn a_change_is_shown_before_it_is_allowed() {
        let edit = json!({"old_string": "a\nb", "new_string": "c"});
        assert_eq!(proposed("x.rs".into(), &edit), "x.rs\n− a\n− b\n+ c");
        let all = json!({"edits": [edit, {"old_string": "d", "new_string": "", "replace_all": true}]});
        assert_eq!(proposed("x.rs".into(), &all), "x.rs\n− a\n− b\n+ c\nEverywhere in the file:\n− d");
        assert_eq!(proposed("x.rs".into(), &json!({"content": "new"})), "x.rs\n+ new");
        assert_eq!(proposed("x.rs".into(), &json!({})), "x.rs");
        assert!(proposed("x.ipynb".into(), &json!({"edit_mode": "delete"})).contains("deleted"));
    }
}
