//! `provider-probe codex|acp <executable> [args...]`: runs the scripted conversation (initialize,
//! model list, thread start, prompt with approval, interrupt, resume) against a CLI and prints
//! one JSON trace line per client event on stdout. Used to compare with TS client traces.
use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig, AcpEvent};
use codebot_providers::codex::{CodexClient, CodexConfig, Event};
use serde_json::json;

fn print(value: serde_json::Value) {
    println!("{value}");
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(kind), Some(executable)) = (args.first(), args.get(1)) else {
        eprintln!("usage: provider-probe codex|acp <executable> [args...]");
        std::process::exit(2);
    };
    let result = match kind.as_str() {
        "codex" => codex(executable).await,
        "acp" => acp(executable, args[2..].to_vec()).await,
        _ => Err("unknown kind".to_string()),
    };
    if let Err(error) = result {
        eprintln!("probe failed: {error}");
        std::process::exit(1);
    }
}

async fn codex(executable: &str) -> Result<(), String> {
    let (client, mut events) = CodexClient::new(CodexConfig::new(executable));
    client.start().map_err(|e| e.to_string())?;
    let e = |x: codebot_providers::codex::ClientError| x.to_string();
    client.initialize("provider-probe", "0").await.map_err(e)?;
    let models = client.model_list().await.map_err(e)?;
    print(json!({ "step": "model/list", "count": models.len() }));
    let thread = client.request("thread/start", json!({})).await.map_err(e)?;
    let thread_id = thread["thread"]["id"].as_str().unwrap_or_default().to_owned();
    client.request("turn/start", json!({ "threadId": thread_id, "input": [{ "type": "text", "text": "approve please" }] })).await.map_err(e)?;
    drain(&client, &mut events, true).await;
    let turn = client.request("turn/start", json!({ "threadId": thread_id, "input": [{ "type": "text", "text": "hang" }] })).await.map_err(e)?;
    let turn_id = turn["turn"]["id"].as_str().unwrap_or_default().to_owned();
    client.request("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id })).await.map_err(e)?;
    drain(&client, &mut events, false).await;
    client.request("thread/resume", json!({ "threadId": thread_id })).await.map_err(e)?;
    client.stop().await;
    Ok(())
}

async fn drain(client: &CodexClient, events: &mut tokio::sync::mpsc::UnboundedReceiver<Event>, approve: bool) {
    while let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(2), events.recv()).await {
        print(event.to_trace());
        let done = matches!(&event, Event::Notification { method, .. } if method == "turn/completed");
        if let (Event::Request { id, .. }, true) = (&event, approve) {
            let _ = client.respond(id, json!({ "decision": "accept" }));
        }
        if done {
            return;
        }
    }
}

async fn acp(executable: &str, args: Vec<String>) -> Result<(), String> {
    let config = AcpConfig {
        executable: executable.into(), args, extra_env: vec![], label: "ACP agent".into(),
        request_timeout: Duration::from_secs(30),
        prepared: None,
    };
    let (client, mut events) = AcpClient::new(config);
    client.start().map_err(|e| e.to_string())?;
    client.initialize("provider-probe", "0").await.map_err(|e| e.to_string())?;
    let session = client.new_session(".", json!([])).await.map_err(|e| e.to_string())?;
    let c2 = client.clone();
    let prompt = tokio::spawn(async move { c2.prompt("sess_1", "permission", Duration::from_secs(10)).await });
    while let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(2), events.recv()).await {
        print(event.to_trace());
        if let AcpEvent::Request { id, .. } = &event {
            let _ = client.answer_permission(id.clone(), Some("allow"));
        }
        if prompt.is_finished() {
            break;
        }
    }
    print(json!({ "step": "prompt", "session": session, "stopReason": prompt.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())? }));
    client.stop().await;
    Ok(())
}
