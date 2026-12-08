//! Replays a recorded wire trace against `CodexClient` over an in-memory stream and compares
//! the bytes the client writes and the events it emits. Fixture format (JSONL):
//! `dir: out` = the client must write `msg` (when `call` is present the client is driven with
//! that method/params, so wire rewriting is visible); `dir: in` = the server sends `msg`;
//! `dir: respond` = the client answers the last server request with `result`.
use std::time::Duration;

use codebot_providers::codex::{CodexClient, CodexConfig, Event};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn replay(trace: &str, expected: &str) {
    let (client, mut events) = CodexClient::new(CodexConfig::new("unused"));
    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);
    client.attach(client_read, client_write);
    let mut server = BufReader::new(server_read).lines();
    let mut seen: Vec<Value> = Vec::new();
    let mut last_request: Option<String> = None;
    let mut calls = Vec::new();

    for line in trace.lines().filter(|l| !l.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap();
        let msg = entry["msg"].clone();
        match entry["dir"].as_str().unwrap() {
            "out" => {
                let has_id = msg.get("id").is_some();
                let (method, params) = match entry.get("call") {
                    Some(call) => (call["method"].as_str().unwrap().to_owned(), call["params"].clone()),
                    None => (msg["method"].as_str().unwrap().to_owned(), msg["params"].clone()),
                };
                if has_id {
                    let c = client.clone();
                    calls.push(tokio::spawn(async move { c.request(&method, params).await }));
                } else if method == "initialized" {
                    client.notify(&method, params).unwrap();
                }
                let wire = tokio::time::timeout(Duration::from_secs(2), server.next_line()).await.unwrap().unwrap().unwrap();
                assert_eq!(serde_json::from_str::<Value>(&wire).unwrap(), msg, "client wrote the wrong message");
            }
            "in" => {
                server_write.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
                if msg.get("method").is_some() {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                    if let Event::Request { id, .. } = &event {
                        last_request = Some(id.clone());
                    }
                    seen.push(event.to_trace());
                }
            }
            "respond" => {
                client.respond(last_request.as_deref().unwrap(), entry["result"].clone()).unwrap();
                let wire = tokio::time::timeout(Duration::from_secs(2), server.next_line()).await.unwrap().unwrap().unwrap();
                assert_eq!(serde_json::from_str::<Value>(&wire).unwrap(), msg);
            }
            other => panic!("bad dir {other}"),
        }
    }
    for call in calls {
        call.await.unwrap().unwrap();
    }
    assert_eq!(Value::Array(seen), serde_json::from_str::<Value>(expected).unwrap());
    let _ = json!(null);
}

#[tokio::test]
async fn codex_basic_trace() {
    replay(include_str!("fixtures/codex-basic.jsonl"), include_str!("fixtures/codex-basic.events.json")).await;
}

#[tokio::test]
async fn ts_prompt_trace() {
    replay(include_str!("fixtures/ts-prompt.jsonl"), include_str!("fixtures/ts-prompt.events.json")).await;
}

#[tokio::test]
async fn ts_interrupt_trace() {
    replay(include_str!("fixtures/ts-interrupt.jsonl"), include_str!("fixtures/ts-interrupt.events.json")).await;
}

#[tokio::test]
async fn ts_resume_trace() {
    replay(include_str!("fixtures/ts-resume.jsonl"), include_str!("fixtures/ts-resume.events.json")).await;
}
