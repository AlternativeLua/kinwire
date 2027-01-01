//! The program behind a conversation. It runs beside the window and ends when nobody has anything to order any more.

use super::{News, Order, Talks};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// How long it may take to end by itself, for example to write down what was said.
const LAST: Duration = Duration::from_secs(4);

/// Talks with the program until it ends or `orders` is dropped.
pub async fn run(
    command: std::process::Command,
    mut talks: Box<dyn Talks>,
    mut orders: UnboundedReceiver<Order>,
    tell: impl Fn(News) + Send + 'static,
) {
    let mut command = Command::from(command);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return tell(News::Closed { problem: Some(format!("The agent could not be started: {error}")) }),
    };
    let (Some(mut input), Some(output), Some(mut errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return tell(News::Closed { problem: Some("The agent cannot be talked to".into()) });
    };
    // Only the end of it is of use, and it must not fill up and hold the program.
    let complaints = tokio::spawn(async move {
        let (mut last, mut part) = (Vec::new(), [0; 4096]);
        while let Ok(count @ 1..) = errors.read(&mut part).await {
            last.extend_from_slice(&part[..count]);
            let much = last.len().saturating_sub(4000);
            last.drain(..much);
        }
        String::from_utf8_lossy(&last).trim().to_string()
    });
    // A line is read in a task of its own, as reading half of one must not be given up for an order.
    let (lines, mut heard) = unbounded_channel::<String>();
    tokio::spawn(async move {
        let mut output = BufReader::new(output);
        let mut line = Vec::new();
        while let Ok(1..) = output.read_until(b'\n', &mut line).await {
            if lines.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
            line.clear();
        }
    });
    let mut out = talks.hello();
    let left = loop {
        for value in out.drain(..) {
            let line = format!("{value}\n");
            if input.write_all(line.as_bytes()).await.and(input.flush().await).is_err() {
                break;
            }
        }
        tokio::select! {
            line = heard.recv() => {
                let Some(line) = line else { break false };
                // Anything else on that line is not for us.
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                let (news, back) = talks.heard(&value);
                news.into_iter().for_each(&tell);
                out = back;
            }
            order = orders.recv() => match order {
                Some(Order::Stop) if talks.ends_to_stop() => {
                    let _ = child.kill().await;
                    break true;
                }
                Some(order) => out = talks.order(order),
                None => break true,
            },
        }
    };
    drop(input);
    let ended = tokio::time::timeout(LAST, child.wait()).await;
    if ended.is_err() {
        let _ = child.kill().await;
    }
    let failed = !left && !matches!(ended, Ok(Ok(status)) if status.success());
    let words = tokio::time::timeout(Duration::from_secs(1), complaints).await.ok().and_then(Result::ok).unwrap_or_default();
    let words = if words.is_empty() { "The agent ended with an error".into() } else { words };
    tell(News::Closed { problem: failed.then_some(words) });
}

/// Orders for a program, and where it takes them.
pub fn orders() -> (UnboundedSender<Order>, UnboundedReceiver<Order>) {
    unbounded_channel()
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Mode, Options, Reply, State, Talk, antigravity, claude, grok};
    use super::*;
    use std::path::Path;

    /// One turn with the real program, answering everything with yes.
    async fn turn(talk: &mut Talk, folder: &Path, text: &str, mode: Mode, stop: bool) {
        let options = Options { model: "haiku".into(), effort: "low".into(), mode, window: None };
        let mut command = std::process::Command::new("claude");
        command.args(claude::arguments(&options, talk.thread.session.as_deref()));
        // Without the settings, hooks and plugins of whoever runs this.
        command.args(["--setting-sources", "", "--strict-mcp-config"]).current_dir(folder);
        for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("CLAUDE")) {
            command.env_remove(name);
        }
        let (orders, received) = orders();
        let (news, mut heard) = unbounded_channel();
        let talks = Box::new(claude::Claude::new(folder.to_path_buf()));
        let running = tokio::spawn(run(command, talks, received, move |n| drop(news.send(n))));
        talk.orders = Some(orders.clone());
        talk.say(&text.into());
        orders.send(Order::Say(text.into())).unwrap();
        while let Some(news) = tokio::time::timeout(Duration::from_secs(60), heard.recv()).await.unwrap() {
            let begins = matches!(news, News::Text(_));
            if talk.heard(news) {
                break;
            }
            if stop && begins {
                talk.stop();
            }
            while !talk.asks.is_empty() {
                talk.answer(Reply::Yes);
            }
        }
        talk.orders = None;
        drop(orders);
        tokio::time::timeout(Duration::from_secs(10), running).await.expect("it did not end").unwrap();
    }

    /// `cargo test --features gui-preview --lib real_claude -- --ignored`
    #[tokio::test]
    #[ignore = "talks with the real Claude Code, which uses a little of the plan"]
    async fn a_real_claude_works_goes_on_later_and_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let mut talk = Talk::default();
        let first = "Use the Write tool to create note.txt with the single word lobster. Then say done.";
        turn(&mut talk, &folder, first, Mode::Supervised, false).await;
        assert_eq!(std::fs::read_to_string(folder.join("note.txt")).unwrap().trim(), "lobster");
        let wrote = |i: &Item| matches!(i, Item::Step(s) if s.what == "note.txt" && s.state == State::Done);
        assert!(talk.thread.items.iter().any(wrote), "{:?}", talk.thread.items);
        assert_eq!(talk.changes(0..talk.thread.items.len())[0].count(), (1, 0));

        // Another program goes on with the same conversation, and with another mode.
        let id = talk.thread.session.clone();
        turn(&mut talk, &folder, "Which animal did you write? One word, no tools.", Mode::Edits, false).await;
        let last = talk.thread.items.iter().rev().find_map(|i| match i {
            Item::Said { text } => Some(text.to_lowercase()),
            _ => None,
        });
        assert!(last.unwrap().contains("lobster") && talk.thread.session == id);

        turn(&mut talk, &folder, "Count from 1 to 400 in words, without tools.", Mode::Supervised, true).await;
        assert!(talk.thread.items.contains(&Item::Note { text: "You stopped it".into(), bad: false }));
    }

    #[tokio::test]
    async fn a_program_that_fails_says_why_and_one_that_is_missing_too() {
        for (program, words) in [("echo 'no such login' >&2; exit 1", "no such login"), ("", "could not be started")] {
            let mut command = std::process::Command::new(if program.is_empty() { "/no/such/program" } else { "/bin/sh" });
            command.args(["-c", program]);
            let (_orders, received) = orders();
            let (news, mut heard) = unbounded_channel();
            run(command, Box::new(claude::Claude::new("/".into())), received, move |n| drop(news.send(n))).await;
            let Some(News::Closed { problem: Some(problem) }) = heard.recv().await else { panic!("it said nothing") };
            assert!(problem.contains(words), "{problem}");
        }
    }

    /// One message to a stand-in for an agent, which is a script that answers with what the documentation says.
    async fn with(script: &str, talks: Box<dyn Talks>, talk: &mut Talk, stop: bool) {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        let (orders, received) = orders();
        let (news, mut heard) = unbounded_channel();
        let running = tokio::spawn(run(command, talks, received, move |n| drop(news.send(n))));
        talk.orders = Some(orders.clone());
        talk.say(&"Go".into());
        orders.send(Order::Say("Go".into())).unwrap();
        while talk.runs() {
            let news = tokio::time::timeout(Duration::from_secs(10), heard.recv()).await.unwrap().expect("it ended early");
            let begins = matches!(news, News::Text(_));
            talk.heard(news);
            if stop && begins {
                talk.stop();
            }
        }
        talk.orders = None;
        drop(orders);
        tokio::time::timeout(Duration::from_secs(10), running).await.expect("it did not end").unwrap();
    }

    #[tokio::test]
    async fn antigravity_is_ended_to_stop_it_and_goes_on_later() {
        let script = r#"read -r said
            echo '{"event":"init","conversation_id":"c-1","init":{}}'
            echo '{"event":"step_update","step_update":{"step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"I begin"}}'
            exec sleep 60"#;
        let mut talk = Talk::default();
        with(script, Box::new(antigravity::Antigravity::new("/".into())), &mut talk, true).await;
        assert!(talk.thread.items.contains(&Item::Note { text: "You stopped it".into(), bad: false }), "{:?}", talk.thread.items);
        let args = antigravity::arguments(&talk.thread.options, talk.thread.session.as_deref());
        assert!(args.ends_with(&["--conversation".into(), "c-1".into()]));
    }

    #[tokio::test]
    async fn grok_is_opened_and_answers() {
        // It answers only what it was asked, so a wrong or missing request would hold it up.
        let script = r#"read -r a; case "$a" in *initialize*) echo '{"id":1,"result":{"authMethods":[{"id":"cached_token"}]}}';; esac
            read -r a; case "$a" in *authenticate*) echo '{"id":2,"result":{}}';; esac
            read -r a; case "$a" in *session/new*) echo '{"id":3,"result":{"sessionId":"s-1"}}';; esac
            read -r a; case "$a" in *session/prompt*)
            echo '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"Done"}}}}'
            echo '{"id":11,"result":{"stopReason":"end_turn"}}';; esac
            read -r a"#;
        let mut talk = Talk::default();
        with(script, Box::new(grok::Grok::new("/".into(), Options::default(), None)), &mut talk, false).await;
        assert_eq!(talk.thread.session.as_deref(), Some("s-1"));
        assert!(talk.thread.items.iter().any(|i| matches!(i, Item::Said { text } if text == "Done")), "{:?}", talk.thread.items);
    }
}
