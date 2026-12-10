use std::process::Stdio;
use std::time::{Duration, Instant};

use codebot_providers::acp::{AcpClient, AcpConfig};
use codebot_providers::acp_facade::{AcpFacade, FacadeEvent, FacadeOptions};
use codebot_providers::acp_flavor::custom_agent_flavor;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const HOST: &str = env!("CARGO_BIN_EXE_provider-host");
const FAKE_ACP: &str = env!("CARGO_BIN_EXE_fake-acp");
const FAKE_CODEX: &str = env!("CARGO_BIN_EXE_fake-codex");
const QUIT_LIMIT: Duration = Duration::from_millis(500);
const WAIT: Duration = Duration::from_secs(20);

struct Host {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Host {
    fn start() -> Host {
        let mut child = Command::new(HOST)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("provider-host starts");
        let stdin = child.stdin.take();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Host { child, stdin, lines, next: 0 }
    }

    async fn send(&mut self, op: &str, mut params: Value) -> u64 {
        self.next += 1;
        params["id"] = json!(self.next);
        params["op"] = json!(op);
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(format!("{params}\n").as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
        self.next
    }

    async fn call(&mut self, op: &str, params: Value) -> Value {
        let id = self.send(op, params).await;
        loop {
            let line = tokio::time::timeout(WAIT, self.lines.next_line())
                .await
                .expect("the host answers in time")
                .unwrap()
                .expect("the host keeps running");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                assert!(message.get("error").is_none(), "{op} failed: {message}");
                return message["result"].clone();
            }
        }
    }

    async fn open_facade(&mut self, client: &str) {
        let open = json!({
            "client": client,
            "kind": "acp-facade",
            "executable": FAKE_ACP,
            "args": [],
            "env": {},
            "label": "fake",
            "discoveryCwd": std::env::temp_dir(),
            "allowNoModels": true,
        });
        self.call("open", open).await;
        self.call("request", json!({"client": client, "method": "initialize", "params": {"clientInfo": {"name": "test", "version": "0"}}}))
            .await;
        let cwd = std::env::temp_dir();
        let thread = self.call("request", json!({"client": client, "method": "thread/start", "params": {"cwd": cwd}})).await;
        let thread = thread["thread"]["id"].clone();
        let input = json!([{"type": "text", "text": "hang", "text_elements": []}]);
        self.call("request", json!({"client": client, "method": "turn/start", "params": {"threadId": thread, "input": input}})).await;
    }

    async fn open_codex(&mut self, client: &str) {
        self.call("open", json!({"client": client, "kind": "codex", "executable": FAKE_CODEX, "args": [], "env": {}})).await;
        self.call("request", json!({"client": client, "method": "initialize", "params": {"clientInfo": {"name": "test", "version": "0"}}}))
            .await;
    }

    async fn open_acp(&mut self, client: &str) {
        self.call("open", json!({"client": client, "kind": "acp", "executable": FAKE_ACP, "args": [], "env": {}, "label": "fake"})).await;
        self.call("request", json!({"client": client, "method": "initialize", "params": {"protocolVersion": 1}})).await;
    }

    async fn open_pipe(&mut self, client: &str) {
        self.call("open", json!({"client": client, "kind": "pipe", "executable": FAKE_ACP, "args": [], "env": {}, "label": "fake"})).await;
    }

    async fn exit_time(mut self, started: Instant) -> Duration {
        let lines = &mut self.lines;
        let child = &mut self.child;
        tokio::time::timeout(WAIT, async {
            while let Ok(Some(_)) = lines.next_line().await {}
            child.wait().await.unwrap();
        })
        .await
        .expect("the host ends");
        started.elapsed()
    }

    async fn quit(mut self) -> Duration {
        let started = Instant::now();
        drop(self.stdin.take());
        self.exit_time(started).await
    }

    async fn shutdown(mut self) -> Duration {
        let started = Instant::now();
        self.send("shutdown", json!({})).await;
        self.exit_time(started).await
    }
}

#[tokio::test]
async fn a_host_with_a_running_acp_facade_turn_ends_at_once_when_its_input_closes() {
    let mut host = Host::start();
    host.open_facade("f1").await;
    let took = host.quit().await;
    assert!(took < QUIT_LIMIT, "the host took {took:?} to end");
}

#[tokio::test]
async fn a_host_with_every_kind_of_client_ends_at_once_when_its_input_closes() {
    let mut host = Host::start();
    host.open_facade("f1").await;
    host.open_facade("f2").await;
    host.open_codex("c1").await;
    host.open_acp("a1").await;
    host.open_pipe("p1").await;
    let took = host.quit().await;
    assert!(took < QUIT_LIMIT, "the host took {took:?} to end");
}

#[tokio::test]
async fn the_shutdown_op_ends_a_host_with_a_facade_at_once() {
    let mut host = Host::start();
    host.open_facade("f1").await;
    let took = host.shutdown().await;
    assert!(took < QUIT_LIMIT, "the host took {took:?} to end");
}

#[tokio::test]
async fn a_closed_facade_client_ends_and_the_host_then_ends_at_once() {
    let mut host = Host::start();
    host.open_facade("f1").await;
    let started = Instant::now();
    host.call("close", json!({"client": "f1"})).await;
    assert!(started.elapsed() < QUIT_LIMIT, "close took {:?}", started.elapsed());
    let took = host.quit().await;
    assert!(took < QUIT_LIMIT, "the host took {took:?} to end");
}

fn started_facade() -> (AcpFacade, tokio::sync::mpsc::UnboundedReceiver<FacadeEvent>) {
    let (client, events) = AcpClient::new(AcpConfig {
        executable: FAKE_ACP.into(),
        args: Vec::new(),
        extra_env: Vec::new(),
        label: "fake".into(),
        request_timeout: Duration::from_secs(10),
        prepared: None,
    });
    client.start().unwrap();
    let options = FacadeOptions { label: "fake".into(), discovery_cwd: std::env::temp_dir().display().to_string(), ..FacadeOptions::default() };
    AcpFacade::with_options(client, events, custom_agent_flavor("fake"), options)
}

/// The TS client clears its threads, ends the process, and then the prompt of the running turn fails with the
/// SDK's `ACP connection closed` (recorded in `ts-session-kimi-subagent-stop`): the turn ends once, as failed,
/// after the agent process ended, and the stop stays fast.
#[tokio::test]
async fn a_facade_stopped_during_a_turn_ends_the_turn_once_as_failed_after_the_agent_ends() {
    let (facade, mut out) = started_facade();
    facade.request("initialize", &json!({})).await.unwrap();
    let thread = facade.request("thread/start", &json!({"cwd": std::env::temp_dir()})).await.unwrap();
    let thread = thread["thread"]["id"].clone();
    let input = json!([{"type": "text", "text": "hang", "text_elements": []}]);
    let turn = facade.request("turn/start", &json!({"threadId": thread, "input": input})).await.unwrap();
    let started = Instant::now();
    facade.stop().await;
    assert!(started.elapsed() < QUIT_LIMIT, "stop took {:?}", started.elapsed());
    let mut ends = Vec::new();
    while let Ok(Some(event)) = tokio::time::timeout(Duration::from_millis(300), out.recv()).await {
        if let FacadeEvent::Notification(note) = event
            && matches!(note.method.as_str(), "error" | "turn/completed")
        {
            ends.push(json!({"method": note.method, "params": note.params}));
        }
    }
    let turn = &turn["turn"]["id"];
    let want = json!([
        {"method": "error", "params": {"threadId": thread, "turnId": turn, "message": "Error: ACP connection closed", "causeCode": "unknown"}},
        {"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "status": "failed"}}},
    ]);
    assert_eq!(Value::Array(ends), want, "the stopped turn did not end once as failed");
}

#[tokio::test]
async fn closing_a_facade_ends_its_event_stream() {
    let (facade, mut out) = started_facade();
    facade.request("initialize", &json!({})).await.unwrap();
    facade.close().await;
    let ended = tokio::time::timeout(QUIT_LIMIT, async {
        while out.recv().await.is_some() {}
    })
    .await;
    assert!(ended.is_ok(), "the event stream stayed open after close");
}
