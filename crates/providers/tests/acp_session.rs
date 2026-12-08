//! The session level of the ACP facade against the TypeScript client: model discovery, resume and load,
//! history, MCP servers, steering by prompt and the stall clock. Each scenario of
//! `tests/ts/record-acp-session.ts` recorded the wire (`tests/fixtures/ts-session-<name>.jsonl`), the
//! events the TS client emitted and what each request answered (`ts-session-<name>.json`). Here the
//! facade runs the same operations against a task that plays the recorded agent: every line the facade
//! writes must equal the recorded one, and its events and answers must equal the recorded ones.

use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent, FacadeOptions};
use codebot_providers::acp_flavor::{Flavor, custom_agent_flavor};
use codebot_providers::acp_mcp::{McpForm, acp_mcp_servers};
use regex::Regex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedReceiver;

type Events = UnboundedReceiver<FacadeEvent>;

struct Run {
    facade: AcpFacade,
    events: Events,
    results: Vec<Value>,
    seen: Vec<Value>,
}

fn event_json(event: &FacadeEvent) -> Option<Value> {
    Some(match event {
        FacadeEvent::Notification(n) => json!({"event": "notification", "method": n.method, "params": n.params}),
        FacadeEvent::Diagnostic(message) => json!({"event": "diagnostic", "message": message}),
        FacadeEvent::Request { method, params, .. } => json!({"event": "request", "method": method, "params": params}),
        FacadeEvent::Exit { message, .. } => json!({"event": "exit", "message": message}),
    })
}

impl Run {
    async fn call(&mut self, method: &str, params: Value) -> Value {
        let answer = match self.facade.request(method, &params).await {
            Ok(result) => json!({"method": method, "ok": true, "result": result}),
            Err(error) => json!({"method": method, "ok": false, "error": error.to_string()}),
        };
        self.drain();
        self.results.push(answer.clone());
        answer
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.seen.extend(event_json(&event));
        }
    }

    /// Wait until an event matching `test` arrived (all events up to it are kept).
    async fn wait(&mut self, test: impl Fn(&Value) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            self.drain();
            if self.seen.iter().any(&test) {
                return;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let event = tokio::time::timeout(left, self.events.recv()).await.expect("timed out waiting for an event").expect("event stream closed");
            self.seen.extend(event_json(&event));
        }
    }

    fn completed(event: &Value) -> bool {
        event["event"] == "notification" && event["method"] == "turn/completed"
    }
}

fn normalize(value: &Value) -> Value {
    let uuid = Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    let millis = Regex::new(r"\d+ ms").unwrap();
    let text = value.to_string();
    let text = uuid.replace_all(&text, "<uuid>");
    let text = millis.replace_all(&text, "N ms");
    serde_json::from_str(&text).unwrap()
}

/// Plays the agent side of a recorded trace. Returns when the facade has written every recorded line.
async fn play(trace: &'static str, agent_io: tokio::io::DuplexStream, hide_mcp: bool) {
    let (read, mut write) = tokio::io::split(agent_io);
    let mut lines = BufReader::new(read).lines();
    let mut ids: std::collections::HashMap<String, Value> = Default::default();
    for line in trace.lines().filter(|l| !l.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap();
        let mut msg = entry["msg"].clone();
        match entry["dir"].as_str().unwrap() {
            "out" => {
                let wire = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
                    .await
                    .unwrap_or_else(|_| panic!("the facade did not write {msg}"))
                    .unwrap()
                    .unwrap_or_else(|| panic!("the facade closed before it wrote {msg}"));
                let mut got: Value = serde_json::from_str(&wire).unwrap();
                if let Some(id) = got.get("id").cloned() {
                    ids.insert(msg["id"].to_string(), id);
                }
                for message in [&mut got, &mut msg] {
                    message.as_object_mut().unwrap().remove("id");
                    if hide_mcp && message["method"] == "session/load" {
                        message["params"]["mcpServers"] = json!("<mcp>");
                    }
                }
                assert_eq!(normalize(&got), normalize(&msg), "the facade wrote another line than the TS client");
            }
            "in" => {
                if msg.get("method").is_none() {
                    msg["id"] = ids.get(&msg["id"].to_string()).cloned().unwrap_or_else(|| msg["id"].clone());
                }
                write.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
            }
            _ => {}
        }
    }
    // Nothing else may follow.
    if let Ok(Ok(Some(extra))) = tokio::time::timeout(Duration::from_millis(300), lines.next_line()).await {
        panic!("the facade wrote a line the TS client did not: {extra}");
    }
}

async fn scenario(name: &str, flavor: Flavor, options: FacadeOptions, hide_mcp: bool) -> (Run, tokio::task::JoinHandle<()>) {
    let trace: &'static str = Box::leak(std::fs::read_to_string(format!("{}/tests/fixtures/ts-session-{name}.jsonl", env!("CARGO_MANIFEST_DIR"))).unwrap().into_boxed_str());
    let (client_side, agent_side) = tokio::io::duplex(1 << 20);
    let (client_read, client_write) = tokio::io::split(client_side);
    let (client, events) = AcpClient::new(AcpConfig {
        executable: String::new(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: "fake".into(),
        request_timeout: Duration::from_secs(10),
    });
    client.attach(client_read, client_write);
    let (facade, out) = AcpFacade::with_options(client, events, flavor, FacadeOptions { label: "fake".into(), ..options });
    let agent = tokio::spawn(play(trace, agent_side, hide_mcp));
    (Run { facade, events: out, results: Vec::new(), seen: Vec::new() }, agent)
}

fn recorded(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{}/tests/fixtures/ts-session-{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
}

async fn finish(name: &str, mut run: Run, agent: tokio::task::JoinHandle<()>) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    run.drain();
    agent.await.expect("the recorded exchange did not complete");
    let want = recorded(name);
    assert_eq!(normalize(&Value::Array(run.results)), normalize(&want["results"]), "{name}: answers differ");
    assert_eq!(normalize(&Value::Array(run.seen)), normalize(&want["events"]), "{name}: events differ");
}

fn options() -> FacadeOptions {
    FacadeOptions { discovery_cwd: "/w/disc".into(), ..FacadeOptions::default() }
}

const INIT: &str = r#"{"clientInfo": {"name": "codebot", "title": "CodeBot", "version": "0.1.0"}}"#;

async fn discovery(name: &str) {
    let (mut run, agent) = scenario(name, custom_agent_flavor("fake"), options(), false).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    run.call("model/list", json!({"includeHidden": false})).await;
    finish(name, run, agent).await;
}

#[tokio::test]
async fn discovery_with_effort_sweep() {
    discovery("discover-config").await;
}

#[tokio::test]
async fn discovery_from_listed_models() {
    discovery("discover-listed").await;
}

#[tokio::test]
async fn discovery_without_models() {
    discovery("discover-empty").await;
}

async fn resume(name: &str, id: &str) {
    let (mut run, agent) = scenario(name, custom_agent_flavor("fake"), options(), false).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    run.call("thread/start", json!({"cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    run.call("thread/resume", json!({"threadId": id, "cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    finish(name, run, agent).await;
}

#[tokio::test]
async fn resume_by_load() {
    resume("resume-load", "old-1").await;
}

#[tokio::test]
async fn resume_by_resume_capability() {
    resume("resume-resume", "old-1").await;
}

#[tokio::test]
async fn resume_of_a_missing_session() {
    resume("resume-missing", "gone-1").await;
}

#[tokio::test]
async fn resume_when_the_agent_cannot() {
    resume("resume-unsupported", "old-1").await;
}

#[tokio::test]
async fn history_is_replayed_into_turns() {
    let (mut run, agent) = scenario("history", custom_agent_flavor("fake"), options(), true).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    run.call("thread/read", json!({"threadId": "old-1", "includeTurns": true, "cwd": "/w"})).await;
    finish("history", run, agent).await;
}

#[tokio::test]
async fn history_of_a_missing_session_is_empty() {
    let (mut run, agent) = scenario("history-missing", custom_agent_flavor("fake"), options(), true).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    run.call("thread/read", json!({"threadId": "gone-1", "includeTurns": true, "cwd": "/w"})).await;
    finish("history-missing", run, agent).await;
}

fn usable(name: &str, extra: Value, usable: Value) -> Value {
    let mut config = json!({"id": format!("id-{name}"), "name": name, "transport": "stdio", "command": "/BIN", "args": [], "workingDirectory": "",
        "env": [{"key": "PATH", "value": "/usr/bin:/bin"}, {"key": "A", "value": "1"}], "envPassthrough": [], "headers": [], "url": "", "enabled": true});
    config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let mut server = json!({"config": config, "command": "/BIN", "args": ["--flag"], "workingDirectory": "", "path": "/usr/bin:/bin", "url": "", "authorization": null, "proxied": false});
    server.as_object_mut().unwrap().extend(usable.as_object().unwrap().clone());
    server
}

#[tokio::test]
async fn mcp_servers_go_with_new_and_resumed_sessions() {
    let servers = [
        usable("alpha", json!({}), json!({})),
        usable("web server", json!({"transport": "http", "command": "", "args": [], "url": "https://x.example/mcp", "headers": [{"key": "X-K", "value": "v"}]}), json!({"command": "", "args": [], "url": "https://x.example/mcp", "path": null})),
        json!({"config": usable("nope", json!({"command": "/nonexistent/cmd"}), json!({}))["config"], "error": "Command not found: /nonexistent/cmd", "reason": "command_not_found"}),
    ];
    let handoff = acp_mcp_servers(&servers, &[], &McpForm::default());
    assert_eq!(handoff.dropped.len(), 1);
    let (mut run, agent) = scenario("mcp", custom_agent_flavor("fake"), FacadeOptions { mcp_servers: handoff.servers, ..options() }, false).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    run.call("thread/start", json!({"cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    run.call("thread/resume", json!({"threadId": "old-1", "cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    finish("mcp", run, agent).await;
}

#[tokio::test]
async fn silent_turn_is_ended_by_the_stall_clock() {
    let (mut run, agent) = scenario("stall", custom_agent_flavor("fake"), FacadeOptions { turn_stall: Some(Duration::from_millis(400)), ..options() }, false).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    let started = run.call("thread/start", json!({"cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    let thread = started["result"]["thread"]["id"].as_str().unwrap().to_string();
    run.call("turn/start", json!({"threadId": thread, "input": [{"type": "text", "text": "quiet", "text_elements": []}]})).await;
    run.wait(Run::completed).await;
    finish("stall", run, agent).await;
}

#[tokio::test]
async fn steering_by_prompt_ends_both_prompts_together() {
    let (mut run, agent) = scenario("steer", Flavor::Devin, options(), false).await;
    run.call("initialize", serde_json::from_str(INIT).unwrap()).await;
    let started = run.call("thread/start", json!({"cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
    let thread = started["result"]["thread"]["id"].as_str().unwrap().to_string();
    let turn = run.call("turn/start", json!({"threadId": thread, "input": [{"type": "text", "text": "work", "text_elements": []}]})).await;
    let turn = turn["result"]["turn"]["id"].as_str().unwrap().to_string();
    run.wait(|e| e["event"] == "notification" && e["method"] == "item/started").await;
    run.call("turn/steer", json!({"threadId": thread, "expectedTurnId": turn, "input": [{"type": "text", "text": "go left", "text_elements": []}]})).await;
    run.wait(Run::completed).await;
    run.call("turn/steer", json!({"threadId": thread, "expectedTurnId": turn, "input": [{"type": "text", "text": "late", "text_elements": []}]})).await;
    finish("steer", run, agent).await;
}
