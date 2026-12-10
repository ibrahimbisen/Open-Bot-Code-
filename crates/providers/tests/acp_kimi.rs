use std::collections::{HashMap, HashSet};
use std::time::Duration;

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent, FacadeOptions};
use codebot_providers::acp_flavor::custom_agent_flavor;
use regex::{Captures, Regex};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

const INIT: &str = r#"{"clientInfo": {"name": "codebot", "title": "CodeBot", "version": "0.1.0"}}"#;
const TS_REPLAY_FAILURE: &str = "ACP background replay failed: ProviderClientOperationError";
const REPLAY_FAILURE: &str = "ACP background replay failed: RequestError: Internal error: disk busy";

#[derive(Clone, Copy, Default)]
struct Served {
    loads: usize,
    lists_since_load: usize,
}

struct Agent {
    updated_at: &'static [&'static str],
    allowed: watch::Receiver<usize>,
    served: watch::Sender<Served>,
}

impl Agent {
    fn sessions(&self) -> Value {
        let served = *self.served.borrow();
        let allowed = *self.allowed.borrow();
        let index = if served.loads < allowed { Some(served.loads) } else { served.loads.checked_sub(1) };
        let updated_at = index.map_or(Value::Null, |at| json!(self.updated_at[at.min(self.updated_at.len() - 1)]));
        self.served.send_modify(|served| served.lists_since_load += 1);
        json!({"sessions": [
            {"sessionId": "s-1", "cwd": "/w/disc", "title": null, "updatedAt": updated_at},
            {"sessionId": "s-2", "cwd": "/w", "title": null, "updatedAt": updated_at},
        ]})
    }
}

struct Gate {
    allowed: watch::Sender<usize>,
    served: watch::Receiver<Served>,
    stop: oneshot::Sender<()>,
    agent: JoinHandle<()>,
}

impl Gate {
    fn allow(&self, loads: usize) {
        self.allowed.send_replace(loads);
    }

    async fn until(&mut self, test: impl Fn(&Served) -> bool) {
        tokio::time::timeout(Duration::from_secs(20), self.served.wait_for(test))
            .await
            .expect("timed out waiting for the agent")
            .expect("the agent stopped");
    }
}

struct Run {
    facade: AcpFacade,
    events: UnboundedReceiver<FacadeEvent>,
    results: Vec<Value>,
    seen: Vec<Value>,
}

fn event_json(event: &FacadeEvent) -> Value {
    match event {
        FacadeEvent::Notification(note) => json!({"event": "notification", "method": note.method, "params": note.params}),
        FacadeEvent::Diagnostic(message) => json!({"event": "diagnostic", "message": message}),
        FacadeEvent::Request { method, params, .. } => json!({"event": "request", "method": method, "params": params}),
        FacadeEvent::Exit { message, .. } => json!({"event": "exit", "message": message}),
    }
}

fn completed(event: &Value) -> bool {
    event["event"] == "notification" && event["method"] == "turn/completed"
}

fn unprompted_started(event: &Value) -> bool {
    event["event"] == "notification" && event["method"] == "turn/started" && event["params"]["unprompted"] == true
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
            self.seen.push(event_json(&event));
        }
    }

    async fn until(&mut self, test: impl Fn(&[Value]) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            self.drain();
            if test(&self.seen) {
                return;
            }
            let event = tokio::time::timeout_at(deadline, self.events.recv())
                .await
                .expect("timed out waiting for an event")
                .expect("the event stream closed");
            self.seen.push(event_json(&event));
        }
    }

    async fn wait(&mut self, test: impl Fn(&Value) -> bool) -> Value {
        self.until(|seen| seen.iter().any(&test)).await;
        self.seen.iter().find(|event| test(event)).cloned().unwrap()
    }

    async fn turns_completed(&mut self, count: usize) {
        self.until(|seen| seen.iter().filter(|event| completed(event)).count() >= count).await;
    }

    async fn start(&mut self) -> String {
        self.call("initialize", serde_json::from_str(INIT).unwrap()).await;
        let started = self.call("thread/start", json!({"cwd": "/w", "runtimeWorkspaceRoots": ["/w"]})).await;
        started["result"]["thread"]["id"].as_str().unwrap().to_string()
    }

    async fn prompt(&mut self, thread: &str, text: &str) -> Value {
        self.call("turn/start", json!({"threadId": thread, "input": [{"type": "text", "text": text, "text_elements": []}]})).await
    }
}

fn fixture(name: &str, extension: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/ts-session-{name}.{extension}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn script(name: &str) -> (Vec<(bool, Value)>, Option<Value>) {
    let mut lists = HashSet::new();
    let mut list_params = None;
    let mut steps = Vec::new();
    for line in fixture(name, "jsonl").lines().filter(|line| !line.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap();
        let message = entry["msg"].clone();
        let out = match entry["dir"].as_str() {
            Some("out") => true,
            Some("in") => false,
            other => panic!("unexpected trace direction {other:?}"),
        };
        if out && message["method"] == "session/list" {
            lists.insert(message["id"].to_string());
            list_params = Some(message["params"].clone());
            continue;
        }
        if !out && message.get("method").is_none() && lists.contains(&message["id"].to_string()) {
            continue;
        }
        steps.push((out, message));
    }
    (steps, list_params)
}

async fn play(name: &'static str, agent: Agent, io: DuplexStream, mut stop: oneshot::Receiver<()>) {
    let (steps, list_params) = script(name);
    let (read, mut write) = tokio::io::split(io);
    let mut lines = BufReader::new(read).lines();
    let mut ids: HashMap<String, Value> = HashMap::new();
    let mut steps = steps.into_iter().peekable();
    loop {
        while let Some((false, _)) = steps.peek() {
            let (_, mut message) = steps.next().unwrap();
            if message.get("method").is_none() {
                message["id"] = ids.get(&message["id"].to_string()).cloned().unwrap_or_else(|| message["id"].clone());
            }
            write.write_all(format!("{message}\n").as_bytes()).await.unwrap();
        }
        let line = match steps.peek() {
            Some((_, want)) => tokio::time::timeout(Duration::from_secs(20), lines.next_line())
                .await
                .unwrap_or_else(|_| panic!("the facade did not write {want}"))
                .unwrap(),
            None => tokio::select! {
                _ = &mut stop => return,
                line = lines.next_line() => line.unwrap(),
            },
        };
        let line = line.unwrap_or_else(|| panic!("the facade closed the connection"));
        let mut got: Value = serde_json::from_str(&line).unwrap();
        if got["method"] == "session/list" {
            let recorded = list_params.as_ref().unwrap_or_else(|| panic!("the facade listed sessions, the TS client did not: {line}"));
            assert_eq!(&got["params"], recorded, "the facade listed sessions with other parameters");
            let answer = json!({"jsonrpc": "2.0", "id": got["id"], "result": agent.sessions()});
            write.write_all(format!("{answer}\n").as_bytes()).await.unwrap();
            continue;
        }
        let Some((_, mut want)) = steps.next() else { panic!("the facade wrote a line the TS client did not: {line}") };
        if let Some(id) = got.get("id").cloned() {
            ids.insert(want["id"].to_string(), id);
        }
        for message in [&mut got, &mut want] {
            message.as_object_mut().unwrap().remove("id");
        }
        assert_eq!(got, want, "the facade wrote another line than the TS client");
        if want["method"] == "session/load" {
            agent.served.send_modify(|served| *served = Served { loads: served.loads + 1, lists_since_load: 0 });
        }
    }
}

fn options() -> FacadeOptions {
    FacadeOptions {
        label: "fake".into(),
        discovery_cwd: "/w/disc".into(),
        allow_no_models: true,
        sign_in_message: "sign in".into(),
        background_poll: Duration::from_millis(50),
        background_quiet: Duration::from_secs(3),
        ..FacadeOptions::default()
    }
}

fn scenario(name: &'static str, updated_at: &'static [&'static str], allowed: usize) -> (Run, Gate) {
    let (client_side, agent_side) = tokio::io::duplex(1 << 20);
    let (client_read, client_write) = tokio::io::split(client_side);
    let (client, events) = AcpClient::new(AcpConfig {
        executable: String::new(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: "fake".into(),
        request_timeout: Duration::from_secs(10),
        prepared: None,
    });
    client.attach(client_read, client_write);
    let (facade, out) = AcpFacade::with_options(client, events, custom_agent_flavor("kimi"), options());
    let (allowed_tx, allowed_rx) = watch::channel(allowed);
    let (served_tx, served_rx) = watch::channel(Served::default());
    let (stop_tx, stop_rx) = oneshot::channel();
    let agent = Agent { updated_at, allowed: allowed_rx, served: served_tx };
    let handle = tokio::spawn(play(name, agent, agent_side, stop_rx));
    let run = Run { facade, events: out, results: Vec::new(), seen: Vec::new() };
    (run, Gate { allowed: allowed_tx, served: served_rx, stop: stop_tx, agent: handle })
}

fn normalize(value: &Value) -> Value {
    let uuid = Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    let mut known: Vec<String> = Vec::new();
    let serialized = value.to_string();
    let text = uuid.replace_all(&serialized, |found: &Captures| {
        let id = found[0].to_string();
        let at = known.iter().position(|seen| *seen == id).unwrap_or_else(|| {
            known.push(id);
            known.len() - 1
        });
        format!("<uuid-{at}>")
    });
    serde_json::from_str(&text).unwrap()
}

async fn finish(name: &str, mut run: Run, gate: Gate) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    run.drain();
    let _ = gate.stop.send(());
    gate.agent.await.expect("the recorded exchange did not complete");
    let recorded = fixture(name, "json").replace(TS_REPLAY_FAILURE, REPLAY_FAILURE);
    let recorded: Value = serde_json::from_str(&recorded).unwrap();
    let want = normalize(&json!({"events": recorded["events"], "results": recorded["results"]}));
    let got = normalize(&json!({"events": run.seen, "results": run.results}));
    assert_eq!(got["results"], want["results"], "{name}: answers differ");
    assert_eq!(got["events"], want["events"], "{name}: events differ");
}

#[tokio::test]
async fn a_background_task_that_ends_later_shows_as_an_unprompted_turn() {
    let (mut run, gate) = scenario("background-task", &["u1", "u2", "u3"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "start task").await;
    run.turns_completed(1).await;
    run.wait(unprompted_started).await;
    run.prompt(&thread, "while it works").await;
    run.turns_completed(2).await;
    finish("background-task", run, gate).await;
}

#[tokio::test]
async fn an_interrupted_unprompted_turn_ends_and_late_output_is_skipped() {
    let (mut run, mut gate) = scenario("background-interrupt", &["u1", "u2", "u3"], 2);
    let thread = run.start().await;
    run.prompt(&thread, "start task").await;
    run.turns_completed(1).await;
    let begun = run.wait(unprompted_started).await;
    run.wait(|event| event["method"] == "item/started" && event["params"]["item"]["id"] == "4:long").await;
    let turn = begun["params"]["turn"]["id"].clone();
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.turns_completed(2).await;
    gate.allow(3);
    gate.until(|served| served.loads >= 3 && served.lists_since_load >= 1).await;
    run.call("turn/interrupt", json!({"threadId": thread, "turnId": turn})).await;
    run.call("turn/interrupt", json!({"threadId": thread})).await;
    run.call("turn/interrupt", json!({"threadId": "missing", "turnId": "t"})).await;
    finish("background-interrupt", run, gate).await;
}

#[tokio::test]
async fn a_failed_background_replay_is_reported_and_tried_again() {
    let (mut run, gate) = scenario("background-replay-error", &["u1", "u2"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "start server").await;
    run.turns_completed(2).await;
    finish("background-replay-error", run, gate).await;
}

async fn stale(name: &'static str) {
    let (mut run, gate) = scenario(name, &["u1"], usize::MAX);
    let thread = run.start().await;
    run.prompt(&thread, "hi").await;
    run.turns_completed(1).await;
    finish(name, run, gate).await;
}

#[tokio::test]
async fn a_stale_session_is_closed_resumed_and_prompted_again() {
    stale("stale-session-reopened").await;
}

#[tokio::test]
async fn a_session_that_stays_stale_fails_the_turn_with_the_stale_text() {
    stale("stale-session-again").await;
}

#[tokio::test]
async fn a_stale_session_that_cannot_be_resumed_fails_the_turn() {
    stale("stale-session-resume-fails").await;
}

#[tokio::test]
async fn without_session_resume_the_stale_error_ends_the_turn() {
    stale("stale-session-no-resume").await;
}
