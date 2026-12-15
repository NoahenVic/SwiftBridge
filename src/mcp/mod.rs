//! `swiftbridge mcp`: SwiftBridge as a Model Context Protocol server.
//!
//! An AI client starts this command and talks to it over standard input and
//! output, one JSON-RPC message a line. Through it an agent can do what a
//! person does with the other commands: build the app, open a live simulator,
//! look at its screen, touch it, and rebuild the app after a change.
//!
//! Standard output carries the protocol and nothing else, so nothing in here
//! prints. The other commands, which do print, are run as separate copies of
//! this program (see `job`).

mod job;
mod picture;
mod session;
mod tools;

use crate::{proc, ui};
use anyhow::{Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tools::{Answer, Call, Tools};

/// The versions of the protocol this server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// How long calls that are still running get to answer once the client has
/// closed its end.
const LAST_ANSWERS: Duration = Duration::from_secs(3);

pub fn run() -> Result<()> {
    proc::run_without_windows();
    if std::io::stdin().is_terminal() {
        eprintln!();
        eprintln!("  This is SwiftBridge's MCP server. An AI client starts it and talks to it;");
        eprintln!("  there is nothing to type here. To add it to Claude Code, for example:");
        eprintln!();
        eprintln!("    claude mcp add swiftbridge -- swiftbridge mcp");
        eprintln!();
        eprintln!("  Press Ctrl+C to leave.");
        eprintln!();
    }

    let program = std::env::current_exe().context("cannot find this program's own file")?;
    let home = std::env::current_dir().context("cannot read the current folder")?;
    let server = Arc::new(Server::new(
        Tools::new(program, home),
        Box::new(std::io::stdout()),
    ));
    {
        // Ctrl+C must not leave a Mac running either.
        let server = Arc::clone(&server);
        ui::set_interrupt_hook(Some(Box::new(move || server.tools.shut_down())));
    }

    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    let mut calls: Vec<JoinHandle<()>> = Vec::new();
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                calls.retain(|call| !call.is_finished());
                calls.extend(server.take(&String::from_utf8_lossy(&line)));
            }
        }
    }

    // The client has closed its end. A call that is about to answer gets the
    // moment it needs, as one sent just before the end deserves.
    let until = Instant::now() + LAST_ANSWERS;
    while calls.iter().any(|call| !call.is_finished()) && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    // Nothing may be left running for a client that has gone.
    ui::set_interrupt_hook(None);
    server.tools.shut_down();
    // Held until the program ends, so that no call is cut off in the middle
    // of a line.
    let mut out = server
        .out
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = out.flush();
    std::mem::forget(out);
    Ok(())
}

struct Server {
    tools: Tools,
    out: Mutex<Box<dyn Write + Send>>,
    /// The tool calls that are running, by request id, each with the flag
    /// that tells it the client no longer wants its answer.
    calls: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

fn success(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// What a client is told when it introduces itself.
fn introduction(params: &Value) -> Value {
    // The client's version when this server speaks it, or else the newest
    // one it does; the client then decides whether that will do.
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    let version = VERSIONS
        .iter()
        .find(|version| **version == asked)
        .unwrap_or(&VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "swiftbridge",
            "title": "SwiftBridge",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": tools::INSTRUCTIONS,
    })
}

/// A tool's answer, as the protocol carries it.
fn result_of(answer: Answer) -> Value {
    let mut content = vec![json!({ "type": "text", "text": answer.text })];
    if let Some(picture) = answer.picture {
        content.push(json!({
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(&picture.data),
            "mimeType": picture.kind,
        }));
    }
    json!({ "content": content, "isError": answer.failed })
}

impl Server {
    fn new(tools: Tools, out: Box<dyn Write + Send>) -> Server {
        Server {
            tools,
            out: Mutex::new(out),
            calls: Mutex::new(HashMap::new()),
        }
    }

    /// Writes one message to the client, on a line of its own.
    fn send(&self, message: &Value) {
        // Written in one piece: a client must never see part of a line.
        let line = format!("{message}\n");
        let mut out = self
            .out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }

    /// Takes one line from the client and acts on it. A tool call runs on a
    /// thread of its own, which is handed back, so a slow tool never keeps
    /// the next message waiting.
    fn take(self: &Arc<Self>, line: &str) -> Option<JoinHandle<()>> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            self.send(&failure(&Value::Null, PARSE_ERROR, "Parse error"));
            return None;
        };
        if !message.is_object() {
            self.send(&failure(&Value::Null, INVALID_REQUEST, "Invalid Request"));
            return None;
        }
        // A message without an id is a notification, and gets no answer.
        let id = message.get("id").filter(|id| !id.is_null());
        // One without a method answers something, and nothing is ever asked.
        let method = message["method"].as_str()?;
        let params = &message["params"];

        match (method, id) {
            ("notifications/cancelled", _) => {
                let calls = self
                    .calls
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(cancelled) = calls.get(&params["requestId"].to_string()) {
                    cancelled.store(true, Ordering::Relaxed);
                }
            }
            (_, None) => {}
            ("initialize", Some(id)) => self.send(&success(id, introduction(params))),
            ("ping", Some(id)) => self.send(&success(id, json!({}))),
            ("tools/list", Some(id)) => self.send(&success(id, json!({ "tools": tools::list() }))),
            ("tools/call", Some(id)) => return self.call(id, params),
            (_, Some(id)) => self.send(&failure(id, METHOD_NOT_FOUND, "Method not found")),
        }
        None
    }

    /// Runs a tool and sends its answer when it has one.
    fn call(self: &Arc<Self>, id: &Value, params: &Value) -> Option<JoinHandle<()>> {
        let name = params["name"].as_str().unwrap_or_default().to_string();
        if !tools::has(&name) {
            self.send(&failure(
                id,
                INVALID_PARAMS,
                &format!("Unknown tool: {name}"),
            ));
            return None;
        }
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let token = params["_meta"]["progressToken"].clone();
        let id = id.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.to_string(), Arc::clone(&cancelled));

        let server = Arc::clone(self);
        Some(thread::spawn(move || {
            let steps = AtomicU64::new(0);
            let progress = |text: &str| {
                // Only a client that asked to be kept posted is.
                if token.is_null() {
                    return;
                }
                server.send(&json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/progress",
                    "params": {
                        "progressToken": token,
                        "progress": steps.fetch_add(1, Ordering::Relaxed) + 1,
                        "message": text,
                    },
                }));
            };
            let call = Call {
                cancelled: &cancelled,
                progress: &progress,
            };
            let answer = server.tools.call(&name, &args, &call);
            server
                .calls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&id.to_string());
            // A call that was cancelled is not answered.
            if !cancelled.load(Ordering::Relaxed) {
                server.send(&success(&id, result_of(answer)));
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// What the server wrote, kept where a test can read it.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Write for Written {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Written {
        fn messages(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    fn server() -> (Arc<Server>, Written) {
        let written = Written::default();
        let tools = Tools::new(PathBuf::from("no-such-program-here"), std::env::temp_dir());
        (
            Arc::new(Server::new(tools, Box::new(written.clone()))),
            written,
        )
    }

    /// Sends one message and gives back everything written in answer.
    fn ask(message: Value) -> Vec<Value> {
        let (server, written) = server();
        if let Some(call) = server.take(&message.to_string()) {
            call.join().unwrap();
        }
        written.messages()
    }

    #[test]
    fn a_client_is_answered_in_the_version_it_speaks() {
        for version in VERSIONS {
            let answer = ask(json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } },
            }));
            assert_eq!(answer.len(), 1);
            assert_eq!(answer[0]["id"], 1);
            assert_eq!(answer[0]["result"]["protocolVersion"], version);
            assert!(answer[0]["result"]["capabilities"]["tools"].is_object());
            assert_eq!(answer[0]["result"]["serverInfo"]["name"], "swiftbridge");
            assert_eq!(
                answer[0]["result"]["serverInfo"]["version"],
                env!("CARGO_PKG_VERSION")
            );
        }
    }

    #[test]
    fn a_version_this_server_does_not_speak_is_answered_with_its_newest() {
        let answer = ask(json!({
            "jsonrpc": "2.0", "id": "a", "method": "initialize",
            "params": { "protocolVersion": "2099-01-01" },
        }));
        assert_eq!(answer[0]["id"], "a");
        assert_eq!(answer[0]["result"]["protocolVersion"], VERSIONS[0]);
    }

    #[test]
    fn the_tools_are_listed() {
        let answer = ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
        let listed = answer[0]["result"]["tools"].as_array().unwrap();
        assert!(listed.iter().any(|tool| tool["name"] == "sim_start"));
        assert!(listed.iter().any(|tool| tool["name"] == "build"));
    }

    #[test]
    fn a_tool_answers_with_text_and_whether_it_failed() {
        let answer = ask(json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "sim_status", "arguments": {} },
        }));
        assert_eq!(answer.len(), 1);
        assert_eq!(answer[0]["id"], 3);
        let result = &answer[0]["result"];
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["type"], "text");
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No session"));

        // What a tool cannot do is an answer for the agent, not a protocol error.
        let answer = ask(json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "sim_tap", "arguments": { "x": 10, "y": 20 } },
        }));
        assert_eq!(answer[0]["result"]["isError"], true);
        assert!(answer[0].get("error").is_none());
    }

    #[test]
    fn a_tool_that_does_not_exist_is_an_error() {
        let answer = ask(json!({
            "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "sim_fly", "arguments": {} },
        }));
        assert_eq!(answer[0]["error"]["code"], INVALID_PARAMS);
        assert_eq!(answer[0]["id"], 5);
    }

    #[test]
    fn a_picture_is_sent_as_an_image() {
        let answer = Answer {
            text: "Tapped.".to_string(),
            picture: Some(picture::Picture {
                kind: "image/jpeg".to_string(),
                data: vec![0xFF, 0xD8, 0xFF],
            }),
            failed: false,
        };
        let result = result_of(answer);
        assert_eq!(result["content"][0]["text"], "Tapped.");
        assert_eq!(result["content"][1]["type"], "image");
        assert_eq!(result["content"][1]["mimeType"], "image/jpeg");
        assert_eq!(result["content"][1]["data"], "/9j/");
    }

    #[test]
    fn notifications_get_no_answer() {
        assert!(ask(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_empty());
        assert!(
            ask(json!({ "jsonrpc": "2.0", "method": "notifications/something_new" })).is_empty()
        );
        assert!(ask(json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 99 },
        }))
        .is_empty());
        // Nor does an answer to something this server never asked.
        assert!(ask(json!({ "jsonrpc": "2.0", "id": 7, "result": {} })).is_empty());
    }

    #[test]
    fn what_is_not_understood_is_refused_by_the_rules() {
        let answer = ask(json!({ "jsonrpc": "2.0", "id": 8, "method": "resources/list" }));
        assert_eq!(answer[0]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(answer[0]["id"], 8);

        assert_eq!(
            ask(json!({ "jsonrpc": "2.0", "id": 9, "method": "ping" }))[0]["result"],
            json!({})
        );

        let (server, written) = server();
        server.take("{ this is not JSON");
        server.take("[1, 2, 3]");
        server.take("   ");
        let answers = written.messages();
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0]["error"]["code"], PARSE_ERROR);
        assert_eq!(answers[1]["error"]["code"], INVALID_REQUEST);
    }

    #[test]
    fn every_message_is_one_line() {
        let (server, written) = server();
        let call = server.take(
            &json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "build", "arguments": { "project": "no\nsuch\nfolder" } },
            })
            .to_string(),
        );
        call.unwrap().join().unwrap();
        let text = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.matches('\n').count(), 1);
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn a_call_is_told_when_the_client_no_longer_wants_it() {
        let (server, written) = server();
        let cancelled = Arc::new(AtomicBool::new(false));
        server
            .calls
            .lock()
            .unwrap()
            .insert(json!(11).to_string(), Arc::clone(&cancelled));
        server.take(
            &json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 11 } })
                .to_string(),
        );
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(written.messages().is_empty());
    }
}
