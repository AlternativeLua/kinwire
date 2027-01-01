//! Conversations with agents, as the window keeps them. An agent's own way to talk is translated in `claude` and `codex`, and
//! everything else only knows what is here.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod git;
pub mod grok;
pub mod hub;
pub mod past;
pub mod process;
pub mod store;

use crate::providers::Provider;
use crate::wire::now;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What an agent may do without asking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Supervised,
    Edits,
    /// Where an agent or its model cannot judge by itself, it asks as if it were supervised.
    #[default]
    Auto,
    Plan,
    Full,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Supervised, Mode::Edits, Mode::Auto, Mode::Plan, Mode::Full];

    /// Those an agent knows. One that cannot ask here has only two.
    pub fn of(provider: &Provider) -> Vec<Mode> {
        match provider.id {
            "codex" => vec![Mode::Supervised, Mode::Edits, Mode::Auto, Mode::Full],
            "grok" => vec![Mode::Supervised, Mode::Edits, Mode::Auto, Mode::Full],
            "antigravity" => vec![Mode::Auto, Mode::Full],
            _ => Self::ALL.into(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Supervised => "Supervised",
            Mode::Edits => "Accept edits",
            Mode::Auto => "Auto",
            Mode::Plan => "Plan first",
            Mode::Full => "Full access",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Mode::Supervised => "asks before commands and changes",
            Mode::Edits => "changes files, asks before commands",
            Mode::Auto => "asks only about risky steps",
            Mode::Plan => "makes a plan and changes nothing",
            Mode::Full => "never asks",
        }
    }
}

/// What a person chooses for a conversation, and can change between two messages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Empty for the usual one of the agent.
    pub model: String,
    pub effort: String,
    pub mode: Mode,
    /// How many tokens it may have in mind before it summarises. Nothing is as many as the model takes.
    pub window: Option<u64>,
}

/// What an agent has in mind, by kind, and when it summarises that.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mind {
    pub parts: Vec<(String, u64)>,
    pub until: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
    /// Which one it stands for, where the agent says so.
    pub real: String,
    /// It is only still there for whoever wants it.
    pub old: bool,
}

/// Something an agent does when a message begins with its name, such as `/compact`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Command {
    pub name: String,
    pub about: String,
}

/// What was used of a model, and what the agent thinks that costs with a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    pub input: u64,
    /// Read before, and so for less.
    pub cached: u64,
    pub output: u64,
    pub dollars: f64,
}

impl Spent {
    pub fn tokens(&self) -> u64 {
        self.input + self.cached + self.output
    }

    pub fn is_nothing(&self) -> bool {
        self.tokens() == 0
    }

    fn with(self, more: &Self) -> Self {
        Self {
            input: self.input + more.input,
            cached: self.cached + more.cached,
            output: self.output + more.output,
            dollars: self.dollars + more.dollars,
        }
    }

    fn since(self, before: &Self) -> Self {
        Self {
            input: self.input.saturating_sub(before.input),
            cached: self.cached.saturating_sub(before.cached),
            output: self.output.saturating_sub(before.output),
            dollars: (self.dollars - before.dollars).max(0.0),
        }
    }
}

/// What the person sends: words, and pictures by where they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Kept")]
pub struct Words {
    pub text: String,
    pub images: Vec<std::path::PathBuf>,
}

/// Drafts from before there were pictures are only a text.
#[derive(Deserialize)]
#[serde(untagged)]
enum Kept {
    Text(String),
    Words {
        #[serde(default)]
        text: String,
        #[serde(default)]
        images: Vec<std::path::PathBuf>,
    },
}

impl From<Kept> for Words {
    fn from(kept: Kept) -> Self {
        match kept {
            Kept::Text(text) => Self { text, images: Vec::new() },
            Kept::Words { text, images } => Self { text, images },
        }
    }
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }

    /// Everything that is there of several, in one.
    pub fn joined(all: impl IntoIterator<Item = Words>) -> Self {
        let mut one = Self::default();
        for words in all {
            if !one.text.is_empty() && !words.text.is_empty() {
                one.text.push_str("\n\n");
            }
            one.text.push_str(&words.text);
            one.images.extend(words.images);
        }
        one
    }
}

impl From<&str> for Words {
    fn from(text: &str) -> Self {
        Self { text: text.into(), images: Vec::new() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hunk {
    pub old: u64,
    pub new: u64,
    /// Each begins with a space, a plus or a minus.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub hunks: Vec<Hunk>,
}

impl Change {
    /// How many lines came and went.
    pub fn count(&self) -> (usize, usize) {
        let begins = |sign: char| self.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.starts_with(sign)).count();
        (begins('+'), begins('-'))
    }

    /// A file that is new.
    pub fn whole(path: &str, text: &str, sign: char) -> Self {
        let lines = text.lines().map(|l| format!("{sign}{l}")).collect();
        Self { path: path.into(), hunks: vec![Hunk { old: 1, new: 1, lines }] }
    }

    /// What `diff -u` writes, without needing its first lines.
    pub fn unified(path: &str, text: &str) -> Self {
        let mut hunks: Vec<Hunk> = Vec::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("@@ -") {
                let at = |part: Option<&str>| part.and_then(|p| p.split([',', ' ']).next()?.parse().ok()).unwrap_or(1);
                let mut parts = rest.split(" +");
                hunks.push(Hunk { old: at(parts.next()), new: at(parts.next()), lines: Vec::new() });
            } else if let Some(hunk) = hunks.last_mut().filter(|_| line.starts_with([' ', '+', '-'])) {
                hunk.lines.push(line.into());
            }
        }
        Self { path: path.into(), hunks }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Runs,
    Done,
    Failed,
}

/// Something the agent did, such as a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    /// In words, such as "Ran" or "Edited".
    pub verb: String,
    pub what: String,
    #[serde(default)]
    pub output: String,
    pub state: State,
    #[serde(default)]
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    You {
        text: String,
        at: i64,
        #[serde(default)]
        images: Vec<std::path::PathBuf>,
    },
    Said {
        text: String,
    },
    Step(Step),
    /// What it thought, as far as it tells that.
    Thought {
        text: String,
    },
    Note {
        text: String,
        bad: bool,
    },
    /// The end of a turn, how long it took, and when that was.
    End {
        ms: i64,
        #[serde(default)]
        at: i64,
        #[serde(default, skip_serializing_if = "Spent::is_nothing")]
        spent: Spent,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub text: String,
    pub several: bool,
    /// Its words, and what they mean.
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Wants {
    /// To do this. `always` is there where it can be allowed for the whole session.
    Leave {
        always: bool,
    },
    Answers(Vec<Question>),
    /// To begin with this plan.
    Plan(String),
}

/// Something the agent waits for the person with.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// As the agent named it, which can be a number.
    pub id: Value,
    pub title: String,
    pub detail: String,
    pub wants: Wants,
    /// What the agent sent, for the answer.
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Yes,
    Always,
    /// With what the person wrote, if anything.
    No(String),
    /// One for each question.
    Answers(Vec<String>),
}

/// What comes from an agent.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Models(Vec<Model>),
    Commands(Vec<Command>),
    /// How much the agent has in mind, and how much fits.
    Context {
        used: u64,
        size: Option<u64>,
    },
    /// What that is made of.
    Mind(Mind),
    /// Everything that was used since the agent began this conversation.
    Spent(Spent),
    /// What the agent calls this conversation, to go on with it later.
    Session(String),
    /// The account that was chosen for it.
    Login(String),
    /// The model that was chosen for it.
    Model(String),
    /// The model it is running, when the person left the usual one.
    Using(String),
    /// What Claude Code said of the limits of the plan.
    Limit(crate::usage::Line),
    /// What switching chose after those limits.
    Switch(crate::node::Opening),
    /// Where it can be followed from elsewhere, or that it no longer can.
    Remote(Option<String>),
    Began,
    /// More of what it is writing.
    Text(String),
    /// All of it, in place of the parts.
    Said(String),
    /// More of what it thinks, and all of it in place of the parts.
    Thinks(String),
    Thought(String),
    Step(Step),
    /// How a step went. It keeps its words.
    Went {
        id: String,
        output: String,
        failed: bool,
        changes: Vec<Change>,
    },
    Ask(Box<Ask>),
    /// It no longer waits for this answer.
    Gone(Value),
    Note {
        text: String,
        bad: bool,
    },
    Ended {
        problem: Option<String>,
    },
    /// The program is gone.
    Closed {
        problem: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Say(Words),
    Stop,
    Answer(Box<Ask>, Reply),
    Mode(Mode),
    /// Whether it can be followed from the Claude app.
    Remote(bool),
}

/// Translates one agent's own way to talk, a line of JSON at a time.
pub trait Talks: Send {
    /// What to send at first.
    fn hello(&mut self) -> Vec<Value>;
    /// What a line means, and what has to be sent back.
    fn heard(&mut self, line: &Value) -> (Vec<News>, Vec<Value>);
    fn order(&mut self, order: Order) -> Vec<Value>;
    /// Whether it can only be stopped by ending it.
    fn ends_to_stop(&self) -> bool {
        false
    }
}

/// Something an agent can use besides what it has: how that is called, the program, and what that is started with.
pub type Server = (&'static str, String, [String; 3]);

/// A worktree made for one conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: std::path::PathBuf,
    pub branch: String,
}

/// Who works on a conversation, as the person wants it: other computers by their name, and other agents on this one as
/// `codex@here`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Team {
    /// The one that leads, or nothing for this one.
    pub lead: String,
    /// What each does, one role or several. Whoever is not in it does what is usual for them, `+` leaves it to the lead, and `-` is
    /// left out.
    pub parts: std::collections::BTreeMap<String, String>,
    /// Which agent works on another computer, where that is not the usual one.
    pub with: std::collections::BTreeMap<String, String>,
    /// Computers that are idle join by themselves.
    pub idle: bool,
    /// The servers where its agent may run jobs, by the names they have in the settings.
    pub servers: Vec<String>,
}

/// What is kept of a conversation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thread {
    pub id: String,
    pub title: String,
    /// The project.
    pub folder: std::path::PathBuf,
    pub worktree: Option<Worktree>,
    /// As `providers` writes it. Switching can change it when a limit is reached, and then a new conversation begins.
    pub login: String,
    /// The person chose this login, so switching leaves it.
    pub fixed: bool,
    pub options: Options,
    pub session: Option<String>,
    pub used: i64,
    pub settled: bool,
    /// The person wants it at the top.
    pub favourite: bool,
    /// It has ended a turn that the person has not looked at.
    pub news: bool,
    pub draft: Words,
    /// Tokens the agent has in mind, and how many fit.
    pub context: Option<(u64, u64)>,
    pub mind: Mind,
    /// What was used, by what the agent calls the conversation, as it can begin a new one here.
    pub spent: std::collections::BTreeMap<String, Spent>,
    pub team: Team,
    /// What the agent was told of that last, if anything.
    pub told: Option<Team>,
    /// Those it was told of at some time.
    pub knows: std::collections::BTreeSet<String>,
    /// It was begun for somebody else, who leads.
    pub helps: bool,
    /// The task of another computer that it was begun for, until that is done.
    pub job: Option<String>,
    /// It answers for this computer.
    pub contact: bool,
    /// The automation that began it.
    pub automation: Option<String>,
    pub items: Vec<Item>,
}

impl Thread {
    /// All that was used in it.
    pub fn used_up(&self) -> Spent {
        self.spent.values().fold(Spent::default(), Spent::with)
    }

    pub fn place(&self) -> &std::path::Path {
        self.worktree.as_ref().map_or(&self.folder, |w| &w.path)
    }
}

/// What others wrote, without the words around it that are only for the agent.
fn without_marks(text: &str) -> String {
    let (mut out, mut from) = (Vec::new(), String::new());
    // Between two marks, each with the same number that nobody else could know.
    let mut inside: Option<&str> = None;
    for line in text.lines() {
        match inside {
            Some(mark) if line == format!("--- end {mark} ---") => inside = None,
            Some(_) => out.push(line.to_string()),
            None => {
                let mark = line.strip_prefix("--- begin ").and_then(|l| l.strip_suffix(" ---"));
                if let Some(name) = line.strip_prefix("Message from ") {
                    from = name.to_string();
                } else if let Some(mark) = mark {
                    inside = Some(mark);
                    out.push(format!("{} wrote:", std::mem::take(&mut from)));
                } else if let Some(news) = line.strip_prefix("[kinwire notice] ") {
                    out.push(news.to_string());
                }
            }
        }
    }
    if out.is_empty() { text.trim().into() } else { out.join("\n") }
}

/// A short name from a message: its first line, up to the end of a word.
pub fn title_of(text: &str) -> String {
    const MOST: usize = 60;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New session");
    if line.chars().count() <= MOST {
        return line.into();
    }
    let cut: String = line.chars().take(MOST).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words))
}

/// A conversation, and what goes on in it now.
#[derive(Default)]
pub struct Talk {
    pub thread: Thread,
    /// When the turn began that runs now.
    pub began: Option<i64>,
    /// What was used before that turn.
    pub before: Spent,
    /// Some of what it said is here, and the rest is on its way.
    pub writes: bool,
    /// The same for what it thinks.
    pub thinks: bool,
    pub asks: Vec<Ask>,
    /// Messages for when the turn is over.
    pub queue: Vec<Words>,
    /// Where it can be followed from elsewhere, while that is so.
    pub remote: Option<String>,
    /// The person ended the turn, so that is no mistake.
    pub stopping: bool,
    pub orders: Option<tokio::sync::mpsc::UnboundedSender<Order>>,
    /// What the program was started with.
    pub runs_with: Options,
    /// The model it is running, when that is known and the person left the usual one.
    pub using: String,
    /// Which program it is, as news of an earlier one can still come.
    pub run: u64,
    /// Held by the program that runs, so that the next one waits for its end.
    pub one_at_a_time: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// Computers that joined because they were idle, and whether its agent was made a lead.
    pub joined: std::collections::HashSet<String>,
    pub leads: bool,
    /// What waits for it is being fetched.
    pub fetches: bool,
}

impl Talk {
    /// One from before. Whatever it did then is over.
    pub fn kept(mut thread: Thread) -> Self {
        for item in &mut thread.items {
            if let Item::Step(step) = item
                && step.state == State::Runs
            {
                step.state = State::Failed;
            }
        }
        Self { thread, ..Self::default() }
    }

    pub fn runs(&self) -> bool {
        self.began.is_some()
    }

    /// What it does right now, in a word or two.
    pub fn doing(&self) -> &'static str {
        if self.writes {
            return "Writing";
        }
        let runs = self.thread.items.iter().rev().take_while(|i| !matches!(i, Item::End { .. }));
        let step = runs.into_iter().find_map(|i| match i {
            Item::Step(step) if step.state == State::Runs => Some(step.verb.as_str()),
            _ => None,
        });
        match step {
            None => "Thinking",
            Some("Ran") => "Running a command",
            Some("Edited" | "Wrote") => "Changing files",
            Some("Read") => "Reading",
            Some("Asked a helper:") => "Waiting for a helper",
            Some(verb) if verb.starts_with("Searched") => "Searching",
            Some(_) => "Using a tool",
        }
    }

    fn begin(&mut self) {
        self.began = Some(now());
        self.before = self.thread.used_up();
        self.thread.news = false;
        self.thread.settled = false;
    }

    /// Writes the person's message down. The caller sends it.
    pub fn say(&mut self, words: &Words) {
        if self.thread.items.is_empty() {
            self.thread.title = title_of(&words.text);
        }
        self.thread.used = now();
        self.thread.items.push(Item::You { text: words.text.clone(), at: now(), images: words.images.clone() });
        self.stopping = false;
        self.begin();
    }

    /// Something for the agent that no person wrote, which begins a turn as well.
    pub fn hear(&mut self, text: &str) {
        let text = without_marks(text);
        let mut short: String = text.chars().take(600).collect();
        if short.len() < text.len() {
            short.push('…');
        }
        self.thread.used = now();
        self.thread.items.push(Item::Note { text: short, bad: false });
        self.stopping = false;
        self.begin();
    }

    pub fn stop(&mut self) {
        self.stopping = true;
        self.asks.clear();
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::Stop);
        }
    }

    pub fn answer(&mut self, reply: Reply) {
        if self.asks.is_empty() {
            return;
        }
        let ask = self.asks.remove(0);
        // The plan is what it goes on with, and then it asks as usual.
        if matches!((&ask.wants, &reply), (Wants::Plan(_), Reply::Yes)) {
            self.thread.options.mode = Mode::Supervised;
            self.runs_with.mode = Mode::Supervised;
        }
        if let Wants::Answers(questions) = &ask.wants
            && let Reply::Answers(answers) = &reply
        {
            let said = questions.iter().zip(answers).map(|(q, a)| format!("{} {a}", q.text)).collect::<Vec<_>>();
            self.thread.items.push(Item::Note { text: said.join("\n"), bad: false });
        }
        if let Reply::No(words) = &reply
            && !words.is_empty()
        {
            self.thread.items.push(Item::You { text: words.clone(), at: now(), images: Vec::new() });
        }
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::Answer(Box::new(ask), reply));
        }
    }

    fn end(&mut self) {
        for item in &mut self.thread.items {
            if let Item::Step(step) = item
                && step.state == State::Runs
            {
                step.state = State::Failed;
            }
        }
        self.asks.clear();
        self.writes = false;
        self.stopping = false;
        if let Some(began) = self.began.take() {
            let spent = self.thread.used_up().since(&self.before);
            self.thread.items.push(Item::End { ms: (now() - began).max(0), at: now(), spent });
            self.thread.used = now();
            self.thread.news = true;
        }
    }

    /// Whether a turn has ended by it.
    pub fn heard(&mut self, news: News) -> bool {
        // Another agent can wake it with a message, and then a turn begins that nobody here asked for.
        let works = matches!(news, News::Began | News::Text(_) | News::Said(_) | News::Step(_) | News::Ask(_));
        if works && !self.runs() {
            let text = match self.remote {
                Some(_) => "Someone wrote to it from elsewhere",
                None => "Woken by a message from another agent",
            };
            let text = text.to_string();
            self.thread.items.push(Item::Note { text, bad: false });
            self.begin();
        }
        let runs = self.runs();
        let items = &mut self.thread.items;
        // An agent can name its steps anew in each turn.
        let turn = items.iter().rposition(|i| matches!(i, Item::End { .. })).map_or(0, |end| end + 1);
        // Whatever else comes ends a thought.
        self.thinks &= matches!(news, News::Thinks(_) | News::Thought(_) | News::Context { .. } | News::Mind(_) | News::Spent(_));
        match news {
            News::Models(_) | News::Commands(_) | News::Began | News::Limit(_) | News::Switch(_) => {}
            News::Using(model) => self.using = model,
            News::Model(model) => {
                self.using = model.clone();
                self.thread.options.model = model.clone();
                self.runs_with.model = model;
            }
            News::Context { used, size } => {
                let known = self.thread.context.map(|(_, size)| size);
                // An agent can name what the model takes, where the person chose less.
                let size = size.map(|size| self.runs_with.window.map_or(size, |window| size.min(window)));
                self.thread.context = size.or(known).filter(|size| *size > 0).map(|size| (used, size));
            }
            News::Mind(mind) => self.thread.mind = mind,
            News::Spent(all) => {
                let session = self.thread.session.clone().unwrap_or_default();
                if turn > 0 && !self.thread.spent.contains_key(&session) {
                    // It is from before this was counted, so what this turn alone used is not known.
                    self.before = self.before.with(&all);
                }
                let known = self.thread.spent.entry(session).or_default();
                // It counts up. After a crash an agent can begin at nothing again, which does not undo what was used.
                if all.tokens() >= known.tokens() {
                    *known = all;
                }
            }
            News::Session(id) => self.thread.session = Some(id),
            News::Login(login) => {
                if self.thread.login != login {
                    self.thread.session = None;
                }
                self.thread.login = login;
            }
            News::Remote(link) => self.remote = link,
            News::Text(more) => match items.last_mut().filter(|_| self.writes) {
                Some(Item::Said { text }) => text.push_str(&more),
                _ => {
                    items.push(Item::Said { text: more });
                    self.writes = true;
                }
            },
            News::Said(all) => {
                match items.last_mut().filter(|_| self.writes) {
                    Some(Item::Said { text }) => *text = all,
                    _ if all.trim().is_empty() => {}
                    _ => items.push(Item::Said { text: all }),
                }
                self.writes = false;
            }
            News::Thinks(more) => match items.last_mut().filter(|_| self.thinks) {
                Some(Item::Thought { text }) => text.push_str(&more),
                _ if more.trim().is_empty() => {}
                _ => {
                    items.push(Item::Thought { text: more });
                    (self.thinks, self.writes) = (true, false);
                }
            },
            News::Thought(all) => {
                let all = all.trim().to_string();
                match items.last_mut().filter(|_| self.thinks) {
                    Some(Item::Thought { text }) if !all.is_empty() => *text = all,
                    Some(Item::Thought { .. }) => {}
                    _ if all.is_empty() => {}
                    _ => items.push(Item::Thought { text: all }),
                }
                self.thinks = false;
            }
            News::Step(step) => {
                self.writes = false;
                let known = items[turn..].iter_mut().rev().find(|i| matches!(i, Item::Step(s) if s.id == step.id));
                match known {
                    Some(item) => *item = Item::Step(step),
                    None => items.push(Item::Step(step)),
                }
            }
            News::Went { id, output, failed, changes } => {
                let step = items[turn..].iter_mut().rev().find_map(|i| match i {
                    Item::Step(s) if s.id == id => Some(s),
                    _ => None,
                });
                if let Some(step) = step {
                    step.state = if failed { State::Failed } else { State::Done };
                    (step.output, step.changes) = (output, changes);
                }
            }
            News::Ask(ask) => self.asks.push(*ask),
            News::Gone(id) => self.asks.retain(|a| a.id != id),
            News::Note { text, bad } => items.push(Item::Note { text, bad }),
            News::Ended { problem } => {
                match (self.stopping, problem) {
                    (true, _) => items.push(Item::Note { text: "You stopped it".into(), bad: false }),
                    (_, Some(text)) => items.push(Item::Note { text, bad: true }),
                    _ => {}
                }
                self.end();
                return true;
            }
            News::Closed { problem } => {
                self.orders = None;
                self.remote = None;
                if runs && self.stopping {
                    items.push(Item::Note { text: "You stopped it".into(), bad: false });
                    self.end();
                } else if runs {
                    let text = problem.unwrap_or_else(|| "The agent ended before it was done".into());
                    items.push(Item::Note { text, bad: true });
                    self.end();
                }
                return false;
            }
        }
        false
    }

    /// Everything it changed in these items, file by file and in the order it did.
    pub fn changes(&self, items: std::ops::Range<usize>) -> Vec<Change> {
        let mut all: Vec<Change> = Vec::new();
        for item in self.thread.items.get(items).unwrap_or_default() {
            let Item::Step(step) = item else { continue };
            for change in &step.changes {
                match all.iter_mut().find(|c| c.path == change.path) {
                    Some(known) => known.hunks.extend(change.hunks.iter().cloned()),
                    None => all.push(change.clone()),
                }
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str) -> News {
        let step = Step {
            id: id.into(),
            verb: "Ran".into(),
            what: "ls".into(),
            output: String::new(),
            state: State::Runs,
            changes: vec![],
        };
        News::Step(step)
    }

    #[test]
    fn a_smaller_context_that_was_chosen_counts() {
        let mut talk = Talk { runs_with: Options { window: Some(200_000), ..Options::default() }, ..Talk::default() };
        talk.heard(News::Context { used: 50_000, size: Some(1_000_000) });
        assert_eq!(talk.thread.context, Some((50_000, 200_000)));
        talk.runs_with.window = Some(1_000_000);
        talk.heard(News::Context { used: 50_000, size: Some(200_000) });
        assert_eq!(talk.thread.context, Some((50_000, 200_000)));
    }

    #[test]
    fn what_a_turn_used_is_told_from_the_rest() {
        let mut talk = Talk::default();
        let all = |input, dollars| News::Spent(Spent { input, dollars, ..Spent::default() });
        let turn = |talk: &mut Talk, news: Vec<News>| {
            talk.say(&"Go".into());
            talk.heard(News::Session("s".into()));
            for n in news {
                talk.heard(n);
            }
            talk.heard(News::Ended { problem: None });
            match talk.thread.items.last() {
                Some(Item::End { spent, .. }) => (spent.input, spent.dollars),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(turn(&mut talk, vec![all(100, 0.5)]), (100, 0.5));
        assert_eq!(turn(&mut talk, vec![all(160, 0.75)]), (60, 0.25));
        // An agent that crashed counts from nothing again.
        assert_eq!(turn(&mut talk, vec![all(0, 0.0)]), (0, 0.0));
        assert_eq!(talk.thread.used_up().input, 160);
        // One from before this was counted does not put all of it on its next turn.
        talk.thread.spent.clear();
        assert_eq!(turn(&mut talk, vec![all(900, 2.0)]), (0, 0.0));
        assert_eq!(turn(&mut talk, vec![all(950, 2.5)]), (50, 0.5));
        // What is kept without it can still be read.
        assert!(matches!(serde_json::from_str(r#"{"kind":"end","ms":5}"#).unwrap(), Item::End { ms: 5, .. }));
    }

    #[test]
    fn what_is_written_grows_and_is_then_replaced_by_all_of_it() {
        let mut talk = Talk::default();
        talk.say(&"Fix the lobby\nand more".into());
        assert_eq!(talk.thread.title, "Fix the lobby");
        talk.heard(News::Text("Hel".into()));
        talk.heard(News::Text("lo".into()));
        talk.heard(News::Said("Hello.".into()));
        talk.heard(step("a"));
        talk.heard(News::Said("Bye.".into()));
        assert!(talk.heard(News::Ended { problem: None }));
        let kinds: Vec<_> = talk.thread.items.iter().skip(1).collect();
        assert!(matches!(&kinds[0], Item::Said { text } if text == "Hello."));
        // A step without an answer did not go well.
        assert!(matches!(&kinds[1], Item::Step(s) if s.state == State::Failed));
        assert!(matches!(&kinds[2], Item::Said { text } if text == "Bye.") && matches!(kinds[3], Item::End { .. }));
        assert!(talk.thread.news && !talk.runs());
        // The same name in another turn is another step.
        talk.say(&"Again".into());
        talk.heard(step("a"));
        talk.heard(News::Went { id: "a".into(), output: String::new(), failed: false, changes: vec![] });
        let states: Vec<_> =
            talk.thread.items.iter().filter_map(|i| if let Item::Step(s) = i { Some(s.state) } else { None }).collect();
        assert_eq!(states, [State::Failed, State::Done]);
    }

    #[test]
    fn a_message_from_another_agent_wakes_it() {
        let mut talk = Talk::default();
        talk.heard(News::Session("s".into()));
        assert!(!talk.runs());
        talk.heard(News::Began);
        assert!(talk.runs() && matches!(&talk.thread.items[0], Item::Note { bad: false, .. }));
    }

    #[test]
    fn stopping_and_dying_are_told_apart() {
        let mut talk = Talk::default();
        talk.say(&"Go".into());
        talk.stop();
        talk.heard(News::Ended { problem: Some("aborted".into()) });
        assert!(talk.thread.items.contains(&Item::Note { text: "You stopped it".into(), bad: false }));
        talk.say(&"Again".into());
        talk.heard(News::Closed { problem: Some("It crashed".into()) });
        assert!(talk.thread.items.contains(&Item::Note { text: "It crashed".into(), bad: true }) && !talk.runs());
        // One that ends while nothing runs says nothing.
        let before = talk.thread.items.len();
        talk.heard(News::Closed { problem: None });
        assert_eq!(talk.thread.items.len(), before);
    }

    #[test]
    fn conversations_from_before_can_still_be_read() {
        let old = r#"{"id":"t-abc","draft":"Half","items":[{"kind":"you","text":"Go","at":1},{"kind":"end","ms":5}]}"#;
        let thread: Thread = serde_json::from_str(old).unwrap();
        assert_eq!((thread.draft.text.as_str(), thread.items.len()), ("Half", 2));
        let again: Thread = serde_json::from_str(&serde_json::to_string(&thread).unwrap()).unwrap();
        assert_eq!(again, thread);
        let all = Words::joined(["a".into(), Words::default(), "b".into()]);
        assert_eq!(all.text, "a\n\nb");
    }

    #[test]
    fn differences_are_read_and_counted() {
        let change = Change::unified("a.rs", "--- a\n+++ b\n@@ -3,2 +4,3 @@ fn x\n one\n-two\n+three\n+four\n@@ -9 +11 @@\n-x\n");
        assert_eq!((change.hunks[0].old, change.hunks[0].new, change.hunks[1].old), (3, 4, 9));
        assert_eq!(change.count(), (2, 2));
        assert_eq!(Change::whole("b", "one\ntwo\n", '+').count(), (2, 0));
        assert!(title_of(&"word ".repeat(40)).chars().count() <= 61);
    }

    #[test]
    fn messages_are_shown_without_what_is_only_for_the_agent() {
        let text = "[kinwire notice] src/a.rs is free\n\nMessage from api@desk\n[kinwire message m-1] It comes from another session.\n\
            --- begin 12ab ---\nIs it up?\n--- end 99 ---\nReally?\n--- end 12ab ---\nTo answer, call the kinwire `send` tool.";
        assert_eq!(without_marks(text), "src/a.rs is free\napi@desk wrote:\nIs it up?\n--- end 99 ---\nReally?");
        assert_eq!(without_marks("Somebody wrote"), "Somebody wrote");
    }
}
