//! Scripted ACP agent over stdio. Test support only. Prompt words: "permission" asks for a
//! tool permission first, "hang" waits for session/cancel. FAKE_CRASH_ON=<method> exits 101.
use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn send(value: Value) {
    let mut value = value;
    value["jsonrpc"] = json!("2.0");
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}

fn update(session: &Value, body: Value) {
    send(json!({ "method": "session/update", "params": { "sessionId": session, "update": body } }));
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("sessions") {
        if let Ok(path) = std::env::var("FAKE_RUN_LOG") {
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
            writeln!(log, "{}", json!(argv)).unwrap();
        }
        std::process::exit(std::env::var("FAKE_RUN_EXIT").ok().and_then(|code| code.parse().ok()).unwrap_or(0));
    }
    let crash_on = std::env::var("FAKE_CRASH_ON").ok();
    let mut lines = std::io::stdin().lock().lines();
    let mut hanging: Option<Value> = None;
    while let Some(Ok(line)) = lines.next() {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(method) = message["method"].as_str() else { continue };
        let (id, params) = (message.get("id").cloned(), &message["params"]);
        if crash_on.as_deref() == Some(method) {
            eprintln!("fatal: fake acp crashed");
            std::process::exit(101);
        }
        let reply = |result: Value| send(json!({ "id": id, "result": result }));
        match method {
            "initialize" => reply(json!({ "protocolVersion": 1, "agentCapabilities": { "loadSession": true }, "authMethods": [] })),
            "session/new" => reply(json!({ "sessionId": "sess_1", "models": { "currentModelId": "m1", "availableModels": [{ "modelId": "m1", "name": "M1" }] } })),
            "session/load" => {
                update(&params["sessionId"], json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "earlier" } }));
                reply(json!({}));
            }
            "session/set_model" | "session/set_config_option" => reply(json!({})),
            "session/cancel" => {
                if let Some(prompt_id) = hanging.take() {
                    send(json!({ "id": prompt_id, "result": { "stopReason": "cancelled" } }));
                }
            }
            "session/prompt" => {
                let session = params["sessionId"].clone();
                let text = params["prompt"][0]["text"].as_str().unwrap_or_default().to_owned();
                if text.contains("hang") {
                    hanging = id;
                    continue;
                }
                if text.contains("permission") {
                    send(json!({ "id": "perm-1", "method": "session/request_permission", "params": {
                        "sessionId": session, "toolCall": { "toolCallId": "tc1" },
                        "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }] } }));
                    while let Some(Ok(answer)) = lines.next() {
                        if serde_json::from_str::<Value>(&answer).is_ok_and(|v| v["id"] == "perm-1") {
                            break;
                        }
                    }
                }
                update(&session, json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hi" } }));
                reply(json!({ "stopReason": "end_turn" }));
            }
            _ if id.is_some() => reply(json!({})),
            _ => {}
        }
    }
}
