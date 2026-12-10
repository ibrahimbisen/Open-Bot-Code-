//! End to end: the drain scheduler's delivery starts over the real sidecar protocol (`runtime:drain.*`).
//!
//! The bridge server runs the `runtime:*` endpoints on in-memory pipes. A fake app answers every port call of scope
//! `drain` (`runtime:host.call`) from `tests/fixtures/start-delivery.json`: the real TypeScript `DrainScheduler` running a
//! lane with a queued delivery, start errors (sent as the JSON `{kind, message, ...}` text), busy-session retries,
//! unconfirmed starts and routine start retries (`tools/record-start-delivery.ts`).
//!
//! What must hold for each operation of each scenario:
//! - the app receives exactly the recorded calls, in order, except `timers.*`: the engine runs those sleeps on tokio, so
//!   the recorded `fire` operations become `runtime:drain.fireTimer` with the engine's handle;
//! - each request runs the lanes it scheduled before it answers (the TS microtasks);
//! - the final conversation snapshots equal the TS ones.
#![cfg(feature = "rpc")]

use codebot_bridge::server::{Registry, ServerConfig, serve};
use codebot_runtime::host_ports::remote::{CURRENT_SNAPSHOT, PUT_SNAPSHOT};
use codebot_runtime::service::RuntimeService;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Client {
    out: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next: Arc<AtomicU64>,
}

impl Client {
    async fn request(&self, method: &str, params: Value) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.out.send(json!({ "id": id, "method": method, "params": params }).to_string()).unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(20), rx).await.expect("reply in time").unwrap();
        if let Some(error) = reply.get("error") {
            panic!("{method} failed: {error}");
        }
        reply["result"].clone()
    }
}

fn public(thread: &str) -> String {
    match thread {
        "ext-a1" => "pub-a1".into(),
        "ext-a2" => "pub-a2".into(),
        other => other.into(),
    }
}

/// The app side for one scenario: answers from the recording of the current operation, in order.
#[derive(Default)]
struct FakeApp {
    blobs: Arc<Vec<Value>>,
    expected: Vec<Value>,
    at: usize,
    label: String,
    snapshots: HashMap<String, Value>,
    /// The first difference, if any (the test fails with it after the request).
    problem: Option<String>,
    /// Recorded timer handle -> engine handle, in the order of `timers.set`.
    timers: HashMap<String, Value>,
    engine_timers: u64,
    /// A timer that fired by itself runs at the real clock where the recording ran at its fake clock: then a number equal
    /// to the recorded clock (`.0`) matches a real time from `.1` (ms) to the call.
    clock: Option<(i64, i64)>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// `value` with each number that `is_clock` accepts replaced by the text `<now>`.
fn mask_clock(value: &Value, is_clock: &dyn Fn(i64) -> bool) -> Value {
    match value {
        Value::Number(n) if n.as_i64().is_some_and(is_clock) => json!("<now>"),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), mask_clock(v, is_clock))).collect()),
        Value::Array(items) => Value::Array(items.iter().map(|v| mask_clock(v, is_clock)).collect()),
        other => other.clone(),
    }
}

impl FakeApp {
    fn resolve(&self, value: &Value) -> Value {
        match value {
            Value::Object(map) if map.len() == 1 && map.contains_key("$snap") => {
                self.blobs[map["$snap"].as_u64().unwrap() as usize].clone()
            }
            Value::Object(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), self.resolve(v))).collect::<Map<_, _>>())
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| self.resolve(v)).collect()),
            other => other.clone(),
        }
    }

    /// Skip the recorded `timers.*` calls at the cursor (the engine answered them), mapping the handles `timers.set` gave.
    fn skip_timers(&mut self) {
        while let Some(call) = self.expected.get(self.at) {
            match call["k"].as_str() {
                Some("timers.set") => {
                    self.engine_timers += 1;
                    self.timers.insert(call["r"].to_string(), json!({ "$timer": self.engine_timers }));
                }
                Some("timers.clear") => {}
                _ => return,
            }
            self.at += 1;
        }
    }

    fn answer(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        // Ports that only the Rust runtime has: the TS code reads the project template and file map directly.
        match name {
            "scaffold.workingFolderParams" => return Ok(json!({})),
            "scaffold.refreshAgentFileMap" => return Ok(Value::Null),
            _ => {}
        }
        let list = args.as_array().cloned().unwrap_or_default();
        let text = |i: usize| list.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        if name == PUT_SNAPSHOT {
            self.snapshots.insert(format!("{}|{}", text(0), public(&text(1))), list[2].clone());
            return Ok(Value::Null);
        }
        if name == CURRENT_SNAPSHOT {
            return Ok(self
                .snapshots
                .get(&format!("{}|{}", text(0), public(&text(1))))
                .cloned()
                .unwrap_or(Value::Null));
        }
        self.skip_timers();
        let Some(want) = self.expected.get(self.at).cloned() else {
            let problem = format!("{}: extra call #{}: {name} {args}", self.label, self.at);
            self.problem.get_or_insert(problem.clone());
            return Err(problem);
        };
        let mut want_args = self.resolve(&want["a"]);
        let mut args = args.clone();
        if let Some((recorded, from)) = self.clock {
            let to = now_ms();
            want_args = mask_clock(&want_args, &|n| n == recorded);
            args = mask_clock(&args, &|n| (from..=to).contains(&n));
        }
        if want["k"] != json!(name) || want_args != args {
            let problem = format!(
                "{}: call #{} differs\n  want {} {want_args}\n  got  {name} {args}",
                self.label, self.at, want["k"]
            );
            self.problem.get_or_insert(problem.clone());
            return Err(problem);
        }
        self.at += 1;
        if let Some(error) = want.get("e").and_then(Value::as_str) {
            return Err(error.to_string());
        }
        let answer = self.resolve(want.get("r").unwrap_or(&Value::Null));
        if name == "conversation.ensureSnapshot" {
            let key = format!("{}|{}", text(0), public(&text(1)));
            return Ok(self.snapshots.entry(key).or_insert(answer).clone());
        }
        Ok(answer)
    }
}

struct Wire {
    client: Client,
    app: Arc<Mutex<FakeApp>>,
    changed: Arc<Mutex<Vec<Value>>>,
    stop: CancellationToken,
}

async fn start(app: FakeApp) -> Wire {
    let (client_io, server_io) = duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_io);
    let (client_read, mut client_write) = tokio::io::split(client_io);
    let mut registry = Registry::with_builtin();
    codebot_runtime::rpc::register(&mut registry, Arc::new(RuntimeService::new()));
    let stop = CancellationToken::new();
    tokio::spawn(serve(BufReader::new(server_read), server_write, registry, ServerConfig::default(), stop.clone()));
    let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            client_write.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        }
    });
    let client = Client { out, pending: Arc::default(), next: Arc::new(AtomicU64::new(1)) };
    let app = Arc::new(Mutex::new(app));
    let changed: Arc<Mutex<Vec<Value>>> = Arc::default();
    {
        let client = client.clone();
        let app = app.clone();
        let changed = changed.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(client_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                match message.get("event").and_then(Value::as_str) {
                    Some("runtime:host.call") => {
                        let call = message["payload"].clone();
                        assert_eq!(call["scope"], json!("drain"), "{call}");
                        let answer = app.lock().unwrap().answer(call["name"].as_str().unwrap(), &call["args"]);
                        let reply = match answer {
                            Ok(result) => json!({ "id": call["id"], "result": result }),
                            Err(message) => json!({ "id": call["id"], "error": { "message": message } }),
                        };
                        let client = client.clone();
                        tokio::spawn(async move { client.request("runtime:host.reply", reply).await });
                    }
                    Some("runtime:drain.changed") => changed.lock().unwrap().push(message["payload"].clone()),
                    Some(_) => {}
                    None => {
                        let id = message["id"].as_u64().unwrap();
                        if let Some(tx) = client.pending.lock().unwrap().remove(&id) {
                            let _ = tx.send(message);
                        }
                    }
                }
            }
        });
    }
    // The recording's plan chains were answered by a fake, so the plan ports go to the app here.
    let init = client.request("runtime:drain.init", json!({ "nativePlan": false })).await;
    assert_eq!(init["result"], json!({ "nativePlan": false, "nativeThreads": false }), "{init}");
    Wire { client, app, changed, stop }
}

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/start-delivery.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The engine request for one recorded operation.
fn request_for(op: &Value, app: &FakeApp) -> (String, Value) {
    let now = op["now"].clone();
    let agent = op["op"]["agent"].clone();
    match op["op"]["op"].as_str().unwrap() {
        "drainAgent" => ("drainAgent".into(), json!({ "agentId": agent, "now": now })),
        "scheduleDrain" => ("scheduleDrain".into(), json!({ "agentId": agent, "followUsageLimit": true, "now": now })),
        "settleUnconfirmedStart" => {
            ("settleUnconfirmedStart".into(), json!({ "deliveryId": op["op"]["delivery"], "now": now }))
        }
        "fire" => {
            let handle = app.timers.get(&op["op"]["handle"].to_string()).cloned();
            let handle = handle.unwrap_or_else(|| panic!("{}: no engine timer for {}", app.label, op["op"]["handle"]));
            ("fireTimer".into(), json!({ "handle": handle, "now": now }))
        }
        "providerResumed" => ("providerResumed".into(), json!({ "provider": op["op"]["provider"], "now": now })),
        other => panic!("unknown op {other}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delivery_starts_run_over_the_wire_like_the_typescript_scheduler() {
    let all = fixture();
    let blobs = Arc::new(all["blobs"].as_array().unwrap().clone());
    let (mut scenarios, mut calls, mut fired, mut start_errors) = (0, 0, 0, 0);
    for scenario in all["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        assert!(scenario["error"].is_null(), "{name}: the recorder failed");
        let mut app = FakeApp { blobs: Arc::clone(&blobs), ..FakeApp::default() };
        for (key, snap) in scenario["setup"]["snapshots"].as_object().unwrap() {
            let snap = app.resolve(snap);
            app.snapshots.insert(key.clone(), snap);
        }
        let wire = start(app).await;
        for (index, op) in scenario["ops"].as_array().unwrap().iter().enumerate() {
            let (method, params) = {
                let mut app = wire.app.lock().unwrap();
                app.expected = op["calls"].as_array().unwrap().clone();
                app.at = 0;
                app.label = format!("{name} op {index} {}", op["op"]["op"]);
                start_errors +=
                    app.expected.iter().filter(|c| c["e"].as_str().is_some_and(|e| e.starts_with("{\"kind\""))).count();
                request_for(op, &app)
            };
            fired += usize::from(method == "fireTimer");
            let reply = wire.client.request(&format!("runtime:drain.{method}"), params).await;
            let mut app = wire.app.lock().unwrap();
            app.skip_timers();
            if let Some(problem) = &app.problem {
                panic!("{problem}");
            }
            assert_eq!(reply["status"], json!("ok"), "{}: {reply}", app.label);
            assert!(reply["actions"].is_array(), "{}: {reply}", app.label);
            let next = app.expected.get(app.at).cloned().unwrap_or(Value::Null);
            assert_eq!(
                app.at,
                app.expected.len(),
                "{}: fewer calls than the TS scheduler made; next: {next}",
                app.label
            );
            calls += app.at;
        }
        let app = wire.app.lock().unwrap();
        for (key, snap) in scenario["final"].as_object().unwrap() {
            let want = app.resolve(snap);
            let got = app.snapshots.get(key).unwrap_or_else(|| panic!("{name}: no final snapshot {key}"));
            assert_eq!(got, &want, "{name}: final snapshot {key}");
        }
        // No recorded delay is shorter than 15 s: no timer fired by itself during the scenario.
        assert!(wire.changed.lock().unwrap().is_empty(), "{name}: a drain timer fired by itself");
        wire.stop.cancel();
        scenarios += 1;
    }
    assert!(scenarios >= 45, "only {scenarios} scenarios");
    assert!(calls >= 5000, "only {calls} calls");
    assert!(fired >= 8 && start_errors >= 30, "only {fired} timers fired and {start_errors} start errors");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_drain_timer_fires_on_tokio_and_reports_to_the_app() {
    let all = fixture();
    let blobs = Arc::new(all["blobs"].as_array().unwrap().clone());
    let scenario = all["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == json!("session-busy-retries"))
        .unwrap()
        .clone();
    let mut app = FakeApp { blobs, ..FakeApp::default() };
    for (key, snap) in scenario["setup"]["snapshots"].as_object().unwrap() {
        let snap = app.resolve(snap);
        app.snapshots.insert(key.clone(), snap);
    }
    let wire = start(app).await;
    let ops = scenario["ops"].as_array().unwrap();
    let first = &ops[0];
    let (method, params) = {
        let mut app = wire.app.lock().unwrap();
        app.expected = first["calls"].as_array().unwrap().clone();
        app.label = "busy start".into();
        request_for(first, &app)
    };
    let reply = wire.client.request(&format!("runtime:drain.{method}"), params).await;
    assert_eq!(reply["status"], json!("ok"), "{reply}");
    let stats = wire.client.request("runtime:drain.stats", json!({})).await;
    assert_eq!(stats["result"]["timers"], json!(1), "the busy-session retry is armed: {stats}");
    // The recorded `fire` operation, but driven by the real clock: the retry is due 15 s after the refused start (the
    // shortest delay of the scheduler, so this test takes that long).
    let fire = ops.iter().find(|op| op["op"]["op"] == json!("fire")).unwrap();
    {
        let mut app = wire.app.lock().unwrap();
        app.skip_timers();
        assert!(app.problem.is_none(), "{:?}", app.problem);
        app.expected = fire["calls"].as_array().unwrap().clone();
        app.at = 0;
        app.label = "busy retry".into();
        app.clock = Some((fire["now"].as_i64().unwrap(), now_ms()));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while wire.changed.lock().unwrap().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "the timer did not report");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let changed = wire.changed.lock().unwrap()[0].clone();
    assert_eq!(changed["cause"], json!("timer"), "{changed}");
    assert_eq!(changed["reply"]["status"], json!("ok"), "{changed}");
    {
        let mut app = wire.app.lock().unwrap();
        app.skip_timers();
        assert!(app.problem.is_none(), "{:?}", app.problem);
        assert_eq!(app.at, app.expected.len(), "the timer ran the recorded retry");
    }
    let stats = wire.client.request("runtime:drain.stats", json!({})).await;
    assert_eq!(stats["result"]["timersFired"], json!(1), "{stats}");
    // The second start is busy again: like the recording (`timers.set [30000]`), the next retry is armed.
    let armed = fire["calls"].as_array().unwrap().iter().filter(|c| c["k"] == json!("timers.set")).count();
    assert_eq!((armed, stats["result"]["timers"].clone()), (1, json!(1)), "{stats}");
    wire.stop.cancel();
}
