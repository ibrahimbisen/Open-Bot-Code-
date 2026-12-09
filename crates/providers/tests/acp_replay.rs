//! Replays the wire side of the TS ACP client traces (tests/fixtures/ts-acp-*.jsonl, recorded by
//! tests/ts/record-acp-trace.ts against the repo's fake Devin agent) with `AcpClient`. The TS
//! client turns ACP into Codex-shaped events (a large facade that is not ported here); what must
//! match is every byte the client writes and that every agent message surfaces as a raw event.
//! Request ids differ on purpose (TS starts at 0): the replay maps them.
use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig, AcpEvent};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn cfg() -> AcpConfig {
    AcpConfig {
        executable: "unused".into(),
        args: vec![],
        extra_env: vec![],
        label: "acp".into(),
        request_timeout: Duration::from_secs(5),
        prepared: None,
    }
}

async fn replay(trace: &str) -> Vec<Value> {
    // Only the second connection (the first one is the TS probe that checks the agent).
    let entries: Vec<Value> = trace.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
    let starts: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e["dir"] == "out" && e["msg"]["method"] == "initialize")
        .map(|(i, _)| i)
        .collect();
    let entries = &entries[*starts.last().unwrap()..];

    let (client, mut events) = AcpClient::new(cfg());
    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (server_read, mut server_write) = tokio::io::split(server_io);
    client.attach(client_read, client_write);
    let mut server = BufReader::new(server_read).lines();
    let mut seen = Vec::new();
    let mut handles = Vec::new();
    // TS id -> id used on the wire by this client
    let mut ids: std::collections::HashMap<String, Value> = Default::default();
    let mut last_request: Option<Value> = None;
    let mut session = String::new();

    for entry in entries {
        let msg = entry["msg"].clone();
        match entry["dir"].as_str().unwrap() {
            "out" => {
                let method = msg["method"].as_str().unwrap().to_owned();
                let params = msg["params"].clone();
                let c = client.clone();
                match (method.as_str(), msg.get("id").is_some()) {
                    ("initialize", _) => handles.push(tokio::spawn(async move {
                        c.initialize_as("codebot", "CodeBot", "0.1.0").await.map(|_| ())
                    })),
                    ("session/cancel", false) => client.cancel(params["sessionId"].as_str().unwrap()).unwrap(),
                    ("session/new", _) => {
                        let cwd = params["cwd"].as_str().unwrap().to_owned();
                        handles.push(tokio::spawn(async move { c.new_session(&cwd, json!([])).await.map(|_| ()) }));
                    }
                    ("session/prompt", _) => {
                        session = params["sessionId"].as_str().unwrap().to_owned();
                        let text = params["prompt"][0]["text"].as_str().unwrap().to_owned();
                        let s = session.clone();
                        handles.push(tokio::spawn(async move {
                            c.prompt(&s, &text, Duration::from_secs(5)).await.map(|_| ())
                        }));
                    }
                    (_, true) => {
                        handles.push(tokio::spawn(async move { c.request(&method, params).await.map(|_| ()) }));
                    }
                    _ => panic!("unhandled out {msg}"),
                }
                let wire = tokio::time::timeout(Duration::from_secs(2), server.next_line()).await.unwrap().unwrap().unwrap();
                let mut got: Value = serde_json::from_str(&wire).unwrap();
                let mut want = msg.clone();
                if let Some(id) = got.get("id").cloned() {
                    ids.insert(want["id"].to_string(), id);
                }
                got.as_object_mut().unwrap().remove("id");
                want.as_object_mut().unwrap().remove("id");
                // jsonrpc field is required by ACP; the trace has it too
                assert_eq!(got, want, "client wrote the wrong message");
            }
            "in" => {
                let mut out = msg.clone();
                if msg.get("method").is_none() {
                    out["id"] = ids.get(&msg["id"].to_string()).cloned().unwrap_or(msg["id"].clone());
                }
                server_write.write_all(format!("{out}\n").as_bytes()).await.unwrap();
                if msg.get("method").is_some() {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                    if let AcpEvent::Request { id, .. } = &event {
                        last_request = Some(id.clone());
                    }
                    seen.push(event.to_trace());
                }
            }
            "respond" => {
                let option = msg["result"]["outcome"]["optionId"].as_str();
                client.answer_permission(last_request.clone().unwrap(), option).unwrap();
                let wire = tokio::time::timeout(Duration::from_secs(2), server.next_line()).await.unwrap().unwrap().unwrap();
                assert_eq!(serde_json::from_str::<Value>(&wire).unwrap(), msg);
            }
            other => panic!("bad dir {other}"),
        }
    }
    for handle in handles {
        handle.await.unwrap().unwrap();
    }
    let _ = session;
    seen
}

#[tokio::test]
async fn acp_prompt_with_permission() {
    let seen = replay(include_str!("fixtures/ts-acp-prompt.jsonl")).await;
    let kinds: Vec<&str> = seen.iter().map(|e| e["event"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["update", "request", "update"]);
    assert_eq!(seen[1]["method"], "session/request_permission");
}

#[tokio::test]
async fn acp_interrupt() {
    let seen = replay(include_str!("fixtures/ts-acp-interrupt.jsonl")).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["update"]["sessionUpdate"], "tool_call");
}

#[tokio::test]
async fn acp_resume_session() {
    let seen = replay(include_str!("fixtures/ts-acp-resume.jsonl")).await;
    assert_eq!(seen[0]["update"]["content"]["text"], "ok");
}
