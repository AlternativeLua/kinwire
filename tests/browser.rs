//! The browser as tools for an agent: what it wants goes to the window, and what comes of it goes back.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

#[test]
fn an_agent_reaches_the_window_and_hears_when_it_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("b.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // Stands in for the window, once.
    let window = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        writeln!(&stream, "{}", json!({ "text": "Here it is", "picture": "QUJD" })).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    });
    let mut agent = Command::new(env!("CARGO_BIN_EXE_kinwire"))
        .args(["browser", socket.to_str().unwrap(), "t-1"])
        .env("KINWIRE_HOME", dir.path().join("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut input, mut output) = (agent.stdin.take().unwrap(), BufReader::new(agent.stdout.take().unwrap()));
    let mut ask = |id: u64, method: &str, params: Value| {
        writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        if id == 1 {
            writeln!(input, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap();
        }
        answer["result"].clone()
    };
    let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } });
    let hello = ask(1, "initialize", hello);
    assert!(hello["instructions"].as_str().unwrap().contains("never ask them for a password"), "{hello}");
    let tools = ask(2, "tools/list", json!({}));
    let mut names: Vec<&str> = tools["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["click", "console", "open", "picture", "press", "read", "script", "scroll", "size", "type", "wait"]);

    let said = ask(3, "tools/call", json!({ "name": "click", "arguments": { "number": 4, "what": "Order" } }));
    assert_eq!((&said["content"][0]["type"], &said["content"][0]["data"]), (&json!("image"), &json!("QUJD")));
    assert_eq!(said["content"][1]["text"], "Here it is");
    let wanted = window.join().unwrap();
    assert_eq!((&wanted["talk"], &wanted["tool"], &wanted["with"]["number"]), (&json!("t-1"), &json!("click"), &json!(4)));

    let gone = ask(4, "tools/call", json!({ "name": "read", "arguments": {} }));
    assert!(gone["isError"] == true && gone["content"][0]["text"].as_str().unwrap().contains("closed"), "{gone}");
    drop(ask);
    drop(input);
    assert!(agent.wait().unwrap().success());
}
