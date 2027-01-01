//! Agents other than Claude Code, as far as Kinwire sees them: a process with their name whose hooks call it.

use kinwire::home::Home;
use kinwire::ipc::{self, Request};
use kinwire::node::{Caller, Overview};
use kinwire::store::Store;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// A shell that goes by the name of an agent, so that what it starts has that agent as its parent.
struct Fake {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: &'static str,
}

impl Fake {
    fn open(dir: &Path, home: &Home, id: &'static str, program: &str, vars: &[(&str, PathBuf)]) -> Self {
        let path = dir.join(program);
        std::os::unix::fs::symlink("/bin/bash", &path).unwrap();
        let mut command = Command::new(path);
        command.arg("--norc").env("KINWIRE_HOME", home.path()).env("HOME", dir);
        for key in ["CODEX_HOME", "GROK_HOME", "CLAUDE_CONFIG_DIR"] {
            command.env_remove(key);
        }
        // Left over from Claude Code, had the agent been started there. It must not count.
        command.env("CLAUDE_CODE_SESSION_ID", "s-of-claude").envs(vars.iter().map(|(k, v)| (k, v)));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (input, output) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Self { child, input, output, id }
    }

    fn hook(&mut self, event: &str, input: Value) -> Value {
        let program = env!("CARGO_BIN_EXE_kinwire");
        writeln!(self.input, "'{program}' hook {event} --from {} <<'KINWIRE'\n{input}\nKINWIRE", self.id).unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn place() -> (tempfile::TempDir, Home, PathBuf) {
    let dir = tempfile::Builder::new().prefix("kw").tempdir_in("/tmp").unwrap();
    let home = Home::at(dir.path().join("home")).unwrap();
    let project = dir.path().join("game");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let store = Store::open(&home.database()).unwrap();
    store.set("network", "direct").unwrap();
    store.save_room("game", &project).unwrap();
    (dir, home, project)
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_grok_and_antigravity_work_side_by_side() {
    let (dir, home, project) = place();
    let mut codex = Fake::open(dir.path(), &home, "codex", "codex", &[("CODEX_HOME", dir.path().join(".codex-work"))]);
    let mut grok = Fake::open(dir.path(), &home, "grok", "grok", &[]);
    let mut agy = Fake::open(dir.path(), &home, "antigravity", "agy", &[]);

    let said = codex.hook("start", json!({ "session_id": "c-1", "cwd": project, "source": "startup" }));
    let context = said["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(context.starts_with("Kinwire: this session is game@") && context.contains("in room #game"), "{said}");
    assert!(said.get("systemMessage").is_none(), "{said}");
    grok.hook("start", json!({ "sessionId": "g-1", "cwd": project, "hookEventName": "session_start" }));
    let said = agy.hook("start", json!({ "conversationId": "a-1", "cwd": project }));
    assert!(said["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("#game"), "{said}");

    let all: Overview = ipc::call(&home, &Request::Overview).await.unwrap();
    let programs: Vec<_> = all.agents.iter().map(|a| (a.agent.name.as_str(), a.agent.program.as_str())).collect();
    assert_eq!(programs, [("game", "codex"), ("game-2", "grok"), ("game-3", "antigravity")]);

    // A file that one of them edits is locked for the others, each of which hears it in its own words.
    let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** Add File: b.rs\n+z\n*** End Patch";
    let edit = json!({ "session_id": "c-1", "cwd": project, "tool_name": "apply_patch", "tool_input": { "command": patch } });
    assert_eq!(codex.hook("edit", edit.clone()), json!({}));
    let no = grok.hook("edit", json!({ "sessionId": "g-1", "cwd": project, "toolInput": { "file_path": project.join("b.rs") } }));
    assert_eq!(no["hookSpecificOutput"]["permissionDecision"], "deny", "{no}");
    let no = agy.hook(
        "edit",
        json!({ "conversationId": "a-1", "cwd": project, "toolCall": { "name": "edit_file", "args": { "Path": "a.rs" } } }),
    );
    assert!(no["decision"] == "deny" && no["reason"].as_str().unwrap().contains("a.rs"), "{no}");
    let free = json!({ "sessionId": "g-1", "cwd": project, "toolInput": { "file_path": "c.rs" } });
    assert_eq!(grok.hook("edit", free), json!({}));

    // Messages come once, when a turn begins or ends.
    let caller = |session: &str| Caller { session: session.into(), ..Caller::default() };
    let send = |to: &str, text: &str| Request::Send {
        caller: caller("c-1"),
        to: Some(to.into()),
        text: text.into(),
        reply_to: None,
        urgent: false,
    };
    let _: ipc::Receipts = ipc::call(&home, &send("game-2", "to grok")).await.unwrap();
    let _: ipc::Receipts = ipc::call(&home, &send("game-3", "to antigravity")).await.unwrap();
    assert_eq!(grok.hook("prompt", json!({ "sessionId": "g-1", "cwd": project })), json!({}), "it would be lost there");
    assert_eq!(grok.hook("turn", json!({ "sessionId": "g-1", "cwd": project, "reason": "shutdown" })), json!({}));
    let on = grok.hook("turn", json!({ "sessionId": "g-1", "cwd": project, "reason": "end_turn" }));
    assert!(on["decision"] == "block" && on["reason"].as_str().unwrap().contains("to grok"), "{on}");
    assert_eq!(grok.hook("turn", json!({ "sessionId": "g-1", "cwd": project, "reason": "end_turn" })), json!({}));
    let on = agy.hook("prompt", json!({ "conversationId": "a-1", "cwd": project }));
    assert!(on["injectSteps"][0]["systemMessage"]["systemMessage"].as_str().unwrap().contains("to antigravity"), "{on}");
    let status =
        |all: &Overview, name: &str| all.agents.iter().find(|a| a.agent.name == name).unwrap().agent.status.state.clone();
    let all: Overview = ipc::call(&home, &Request::Overview).await.unwrap();
    // The file it was refused is still taken, and that is what it waits for.
    assert_eq!((status(&all, "game-2").as_str(), status(&all, "game-3").as_str()), ("waits", "works"));
    assert!(all.letters.iter().all(|l| l.read_at > 0), "{:?}", all.letters);

    // A helper is part of its session, and the end of it is not the end of that one.
    grok.hook("end", json!({ "sessionId": "g-9", "cwd": project, "subagentType": "explore" }));
    codex.hook("end", json!({ "session_id": "c-1", "cwd": project, "reason": "other" }));
    let all: Overview = ipc::call(&home, &Request::Overview).await.unwrap();
    assert_eq!(all.agents.len(), 2);
    assert!(all.locks.iter().all(|l| !l.path.ends_with("a.rs")), "locks end with the session");
    ipc::stop(&home).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_or_account_than_chosen_is_pointed_out() {
    let (dir, home, project) = place();
    let mut codex = Fake::open(dir.path(), &home, "codex", "codex", &[("CODEX_HOME", dir.path().join(".codex-work"))]);
    let start = json!({ "session_id": "c-1", "cwd": project, "source": "startup" });
    assert!(codex.hook("start", start.clone()).get("systemMessage").is_none());
    let choose = |value: &str| Request::ConfigureRoom { room: "game".into(), key: "account".into(), value: Some(value.into()) };
    for (account, warns) in [("codex/work", false), ("codex", true), ("work", true), ("ollama/qwen3:8b", true)] {
        ipc::call::<()>(&home, &choose(account)).await.unwrap();
        let said = codex.hook("start", start.clone());
        assert_eq!(said.get("systemMessage").is_some(), warns, "{account}: {said}");
    }
    let said = codex.hook("start", start);
    let text = said["systemMessage"].as_str().unwrap();
    assert!(
        text.contains("qwen3:8b on Ollama") && text.contains("the Codex account “work”") && text.contains("kinwire open"),
        "{text}"
    );
    for bad in ["antigravity/work", "gpt/x", "codex/../x"] {
        assert!(ipc::call::<()>(&home, &choose(bad)).await.is_err(), "{bad}");
    }

    // After an update, the background program starts anew and still knows the session, because its process is there.
    ipc::stop(&home).await.unwrap();
    let mut grok = Fake::open(dir.path(), &home, "grok", "grok", &[]);
    grok.hook("start", json!({ "sessionId": "g-1", "cwd": project }));
    let all: Overview = ipc::call(&home, &Request::Overview).await.unwrap();
    assert!(all.agents.iter().any(|a| a.agent.program == "codex"), "{:?}", all.agents);
    ipc::stop(&home).await.unwrap();
}

/// A hook that some other program runs, such as a desktop app with many sessions, changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_hook_from_nowhere_does_nothing() {
    let (_dir, home, project) = place();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kinwire"))
        .args(["hook", "start", "--from", "antigravity"])
        .env("KINWIRE_HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({ "conversationId": "a-1", "cwd": project }).to_string();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    assert_eq!(child.wait_with_output().unwrap().stdout, b"{}\n");
    assert!(!ipc::running(&home).await);
}

/// What the next test runs by itself, as it needs a home of its own.
#[test]
#[ignore = "the next one runs it"]
fn sets_up_grok() {
    let login = kinwire::providers::parse("grok").unwrap();
    kinwire::setup::steps(&login).iter().for_each(|step| println!("step: {step}"));
    if let Err(error) = kinwire::setup::run(&login) {
        println!("failed: {error:#}");
    }
}

/// Sets it up for someone with an empty home, and with a `curl` that brings this installer and nothing from outside.
fn set_up(dir: &Path, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(dir.join("installer"), script).unwrap();
    std::fs::write(bin.join("curl"), "#!/bin/sh\necho \"$@\" >> \"$HOME/asked\"\ncat \"$HOME/installer\"\n").unwrap();
    std::fs::set_permissions(bin.join("curl"), PermissionsExt::from_mode(0o755)).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "sets_up_grok", "--ignored", "--nocapture"]).env("HOME", dir);
    command.env("PATH", format!("{}:/usr/bin:/bin", bin.display())).env_remove("GROK_HOME").env_remove("XAI_API_KEY");
    String::from_utf8_lossy(&command.stdin(Stdio::null()).output().unwrap().stdout).into_owned()
}

#[test]
fn an_agent_is_set_up_in_one_go() {
    // Whoever has the real one installed for everybody would have that found here.
    if ["/opt/homebrew/bin/grok", "/usr/local/bin/grok"].iter().any(|p| Path::new(p).exists()) {
        return;
    }
    let (dir, ..) = place();
    let dir = dir.path();
    // It writes down what it is called with, and signing in leaves what the real one leaves.
    let good = r#"#!/bin/bash
mkdir -p "$HOME/.grok/bin"
cat > "$HOME/.grok/bin/grok" <<'X'
#!/bin/sh
echo "$@" >> "$HOME/calls"
if [ "$1" = login ]; then echo '{"kept":1}' > "$HOME/.grok/auth.json"; fi
X
chmod +x "$HOME/.grok/bin/grok"
"#;
    let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();

    // A page that says something else is never run.
    let said = set_up(dir, "<html>Sorry</html>");
    assert!(said.contains("failed: the installer could not be loaded") && !dir.join(".grok").exists(), "{said}");

    let said = set_up(dir, good);
    assert!(said.contains("step: Get the command grok") && said.contains("Grok Build is ready"), "{said}");
    assert!(calls().contains("mcp add kinwire") && calls().trim_end().ends_with("login"), "{}", calls());
    assert!(std::fs::read_to_string(dir.join("asked")).unwrap().contains("=https https://x.ai/cli/install.sh"));

    // Once more, and there is nothing left to do.
    std::fs::remove_file(dir.join("calls")).unwrap();
    std::fs::remove_file(dir.join("asked")).unwrap();
    let said = set_up(dir, good);
    assert!(said.contains("ready") && !said.contains("step: Get") && !said.contains("step: Add"), "{said}");
    assert!(calls().is_empty() && !dir.join("asked").exists(), "{}", calls());
}
