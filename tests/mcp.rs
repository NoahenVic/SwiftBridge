//! Starts `swiftbridge mcp` as a client would and talks to it over its
//! standard input and output.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn the_server_speaks_the_protocol_over_its_pipes_and_leaves_when_they_close() {
    let folder = std::env::temp_dir().join(format!("swiftbridge-mcp-pipes-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_swiftbridge"))
        .arg("mcp")
        .current_dir(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let messages = [
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            },
        }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "sim_status", "arguments": {} },
        }),
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "build", "arguments": {}, "_meta": { "progressToken": "p1" } },
        }),
    ];
    {
        let mut input = server.stdin.take().unwrap();
        for message in &messages {
            writeln!(input, "{message}").unwrap();
        }
        // Dropping it closes the pipe, which is how a client says goodbye.
    }

    // Every line it writes is one message; anything else would break a client.
    let answers: Vec<Value> = BufReader::new(server.stdout.take().unwrap())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).expect("every line is JSON"))
        .collect();
    assert!(server.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&folder);

    let answer = |id: u64| {
        answers
            .iter()
            .find(|answer| answer["id"] == id)
            .unwrap_or_else(|| panic!("no answer to request {id}"))
    };
    assert_eq!(
        answers.len(),
        4,
        "one answer for each request, none for the notification"
    );
    assert!(answers.iter().all(|answer| answer["jsonrpc"] == "2.0"));

    assert_eq!(answer(1)["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answer(1)["result"]["serverInfo"]["name"], "swiftbridge");
    assert!(answer(1)["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("sim_start"));

    let tools = answer(2)["result"]["tools"].as_array().unwrap();
    for name in [
        "doctor",
        "build",
        "sim_start",
        "sim_screenshot",
        "sim_elements",
        "sim_wait",
        "sim_logs",
        "sim_tap",
        "sim_reload",
        "sim_end",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == name),
            "{name} is missing"
        );
    }

    assert_eq!(answer(3)["result"]["isError"], false);

    // A folder without a project: the tool says so, and nothing is started.
    assert_eq!(answer(4)["result"]["isError"], true);
    let text = answer(4)["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("no SwiftBridge project"), "{text}");
}
