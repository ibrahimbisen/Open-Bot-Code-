//! The ACP facade, live: scripted `session/update` streams go through an in-process fake agent,
//! the whole `AcpClient` + pump + barrier + `TurnMapper` path runs, and the events must equal what
//! the TypeScript client emitted (`tests/fixtures/acp-updates.cases.json`).

use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent};
use codebot_providers::acp_flavor::custom_agent_flavor;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

async fn run(case: &Value) -> Vec<Value> {
    let (client_side, agent_side) = tokio::io::duplex(1 << 20);
    let (agent_read, mut agent_write) = tokio::io::split(agent_side);
    let (client_read, client_write) = tokio::io::split(client_side);
    let case_agent = case.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(agent_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let message: Value = serde_json::from_str(&line).unwrap();
            let id = message["id"].clone();
            let reply = match message["method"].as_str() {
                Some("session/new") => json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "s1"}}),
                Some("session/prompt") => {
                    for update in case_agent["updates"].as_array().unwrap() {
                        let note = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": update}});
                        agent_write.write_all(format!("{note}\n").as_bytes()).await.unwrap();
                    }
                    match case_agent["error"].as_object() {
                        Some(error) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": error["code"], "message": error["message"], "data": error.get("data")}}),
                        None => json!({"jsonrpc": "2.0", "id": id, "result": case_agent["result"]}),
                    }
                }
                _ => continue,
            };
            agent_write.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
        }
    });
    let label = case["label"].as_str().unwrap();
    let (client, events) = AcpClient::new(AcpConfig {
        executable: String::new(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: label.into(),
        request_timeout: Duration::from_secs(10),
        prepared: None,
    });
    client.attach(client_read, client_write);
    let (facade, mut out) = AcpFacade::new(client, events, custom_agent_flavor(case["command"].as_str().unwrap()), label);
    let thread = facade.thread_start(case["cwd"].as_str().unwrap()).await.unwrap();
    let turn = facade.turn_start(&thread, "hi").await.unwrap();
    let mut got = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), out.recv()).await.expect("timed out").expect("closed");
        let FacadeEvent::Notification(note) = event else { continue };
        let done = note.method == "turn/completed";
        let mut params = note.params;
        if let Some(map) = params.as_object_mut()
            && map.contains_key("promptId")
        {
            map.insert("promptId".into(), json!("<id>"));
        }
        let text = json!({"event": "notification", "method": note.method, "params": params})
            .to_string()
            .replace(&turn, "<turn>")
            .replace(&thread, "<thread>");
        got.push(serde_json::from_str(&text).unwrap());
        if done {
            return got;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_facade_matches_the_ts_client() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-updates.cases.json")).unwrap();
    let mut failures = Vec::new();
    let mut count = 0;
    for case in cases.iter().filter(|c| !c["updates"].to_string().contains("$ask")) {
        count += 1;
        let got = run(case).await;
        let want = case["events"].as_array().unwrap();
        if &got != want {
            failures.push(format!("{}\n  want: {}\n  got:  {}", case["name"], Value::Array(want.clone()), Value::Array(got)));
        }
    }
    assert!(failures.is_empty(), "{} of {count} cases differ:\n{}", failures.len(), failures.join("\n"));
}
