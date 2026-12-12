//! The Antigravity flavor on the live facade: an in-process fake agent (the `agy acp` wire as the ACP
//! SDK shows it) is asked for a normal turn and for a turn that Google refuses.
//! The session carries the flavor's `_meta`, a refused request gets the Gemini text, and a lost session is found.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent, FacadeOptions};
use codebot_providers::acp_flavor::{Flavor, FlavorError, RequestError, failure_cause, flavor_flag, flavor_from_key, flavor_value, session_not_found, turn_failure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Starts a fake agent. `fail` is the error of `session/prompt` (none: it answers "Hello from Gemini").
async fn start(fail: Option<Value>, seen: Arc<Mutex<Vec<(String, Value)>>>) -> (AcpFacade, tokio::sync::mpsc::UnboundedReceiver<FacadeEvent>) {
    let (client_side, agent_side) = tokio::io::duplex(1 << 20);
    let (agent_read, mut agent_write) = tokio::io::split(agent_side);
    let (client_read, client_write) = tokio::io::split(client_side);
    tokio::spawn(async move {
        let mut lines = BufReader::new(agent_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let message: Value = serde_json::from_str(&line).unwrap();
            let id = message["id"].clone();
            let method = message["method"].as_str().unwrap_or("").to_string();
            seen.lock().unwrap().push((method.clone(), message["params"].clone()));
            let reply = match method.as_str() {
                "initialize" => json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": 1, "agentCapabilities": {}, "authMethods": [{"id": "oauth-personal", "name": "Google"}]}}),
                "session/new" => json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "11111111-2222-3333-4444-555555555555", "models": {"currentModelId": "gemini-3", "availableModels": [{"modelId": "gemini-3", "name": "Gemini 3"}]}}}),
                "session/prompt" => match &fail {
                    Some(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
                    None => {
                        let note = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "11111111-2222-3333-4444-555555555555", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hello from Gemini"}}}});
                        agent_write.write_all(format!("{note}\n").as_bytes()).await.unwrap();
                        json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": "end_turn"}})
                    }
                },
                _ if id.is_null() => continue,
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            };
            agent_write.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
        }
    });
    let (client, events) = AcpClient::new(AcpConfig {
        executable: String::new(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: "antigravity".into(),
        request_timeout: Duration::from_secs(10),
        prepared: None,
    });
    client.attach(client_read, client_write);
    let options = FacadeOptions {
        provider: "antigravity".into(),
        label: "antigravity".into(),
        account: Some(json!({"email": "a@b.c"})),
        session_meta: Some(json!({"antigravity": {"disabledTools": ["schedule", "run_workflow"]}})),
        ..FacadeOptions::default()
    };
    AcpFacade::with_options(client, events, flavor_from_key("antigravity"), options)
}

async fn completed(out: &mut tokio::sync::mpsc::UnboundedReceiver<FacadeEvent>) -> (String, Value, Option<Value>) {
    let mut answer = String::new();
    let mut error = None;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), out.recv()).await.expect("timed out").expect("closed");
        let FacadeEvent::Notification(note) = event else { continue };
        if note.method == "item/agentMessage/delta" {
            answer.push_str(note.params["delta"].as_str().unwrap_or(""));
        }
        if note.method == "error" {
            error = Some(note.params.clone());
        }
        if note.method == "turn/completed" {
            return (answer, note.params, error);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_answers_and_the_session_carries_the_flavor_meta() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (facade, mut out) = start(None, Arc::clone(&seen)).await;
    let thread = facade.thread_start("/tmp").await.unwrap();
    facade.turn_start(&thread, "Say hello").await.unwrap();
    let (answer, done, _) = completed(&mut out).await;
    assert_eq!(answer, "Hello from Gemini");
    assert_eq!(done["turn"]["status"], "completed", "{done}");
    let seen = seen.lock().unwrap();
    let new = seen.iter().find(|(method, params)| method == "session/new" && params.get("_meta").is_some()).expect("session/new with _meta");
    assert_eq!(new.1["_meta"], json!({"antigravity": {"disabledTools": ["schedule", "run_workflow"]}}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_request_shows_the_gemini_text() {
    let error = json!({"code": -32603, "message": "Internal error", "data": {"details": "Error 429, Message: Resource has been exhausted (e.g. check quota)., Status: RESOURCE_EXHAUSTED"}});
    let (facade, mut out) = start(Some(error), Arc::default()).await;
    let thread = facade.thread_start("/tmp").await.unwrap();
    facade.turn_start(&thread, "Say hello").await.unwrap();
    let (_, done, error) = completed(&mut out).await;
    assert_eq!(done["turn"]["status"], "failed", "{done}");
    let error = error.expect("an error notification");
    let shown = error["message"].as_str().unwrap_or_default();
    assert!(shown.starts_with("Gemini refused the request because a rate limit or the plan's quota is reached."), "{error}");
    assert_eq!(error["causeCode"], "rate_limit", "{error}");
}

#[test]
fn flavor_rules() {
    let flavor = flavor_from_key("antigravity");
    assert_eq!(flavor, Flavor::Antigravity);
    assert_eq!(flavor_flag(flavor, "authRequiredSignsOut"), json!(true));
    assert_eq!(flavor_flag(flavor, "relayStdioMcpServers"), json!("unconfined"));
    assert_eq!(flavor_value(flavor, "openToolStallMs"), json!(30 * 60_000));
    let session = "s-1";
    let lost = |code, message: &str, data: Option<Value>| RequestError::new(code, message, data);
    assert_eq!(session_not_found(flavor, &lost(-32603, "Failed to read session s-1; boom", None), session), Some(true));
    assert_eq!(session_not_found(flavor, &lost(-32602, "Session not found: s-1", None), session), Some(true));
    assert_eq!(session_not_found(flavor, &lost(-32002, "x", Some(json!({"uri": "session s-1"}))), session), Some(true));
    assert_eq!(session_not_found(flavor, &lost(-32603, "x", Some(json!({"details": "Session not found: other"}))), session), Some(false));
    assert_eq!(failure_cause(flavor, &FlavorError::Refusal, ""), Some("usage_limit"));
    let quota = lost(-32603, "Internal error", None);
    let text = turn_failure(flavor, &FlavorError::Request(&quota), "Internal error: Request had invalid authentication credentials", "antigravity").unwrap();
    assert!(text.starts_with("Google did not accept the Gemini sign-in"), "{text}");
    let text = turn_failure(flavor, &FlavorError::Request(&quota), "Verify your account to continue.", "antigravity").unwrap();
    assert!(text.starts_with("Google must verify your account"), "{text}");
    assert_eq!(turn_failure(flavor, &FlavorError::Request(&quota), "plain", "antigravity").as_deref(), Some("plain"));
}
