//! VOICE-B: the live voice engine (`codebot_agent_host::live_voice::engine`) against the recording of the TypeScript
//! engine (`tests/ts/record-live-voice.ts`, `tests/fixtures/ts-live-voice.json`): the same fake hooks, the same fake
//! Codex clients and the same steps. After each step the clients' calls, the hook calls, the live events and the ends
//! of start, stop and dispose must be the ones TypeScript gave, in the same order. A client's `stop` is compared
//! apart (TypeScript starts it before it emits the end, the Rust engine in a task), as a count per step.
use async_trait::async_trait;
use codebot_agent_host::live_voice::engine::{
    BoxFuture, LiveVoice, LiveVoiceHooks, LiveVoiceOwner, LiveVoiceRelay, LiveVoiceReply, Timers,
};
use codebot_agent_host::live_voice::js_text::speech_text_from_markdown;
use codebot_agent_host::providers::client::{ClientFailure, RuntimeClient, RuntimeEvent};
use codebot_runtime::agent_client::Capabilities;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn fixture() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ts-live-voice.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("the fixture exists")).expect("the fixture is JSON")
}

/// The trace of a case, with the session ids named `S1`, `S2`, ... in the order they appear.
#[derive(Default)]
struct Trace {
    entries: Mutex<Vec<Value>>,
    names: Mutex<HashMap<String, String>>,
}

impl Trace {
    fn push(&self, entry: Value) {
        lock(&self.entries).push(entry);
    }

    fn name(&self, id: &str) -> String {
        let mut names = lock(&self.names);
        let next = format!("S{}", names.len() + 1);
        names.entry(id.to_owned()).or_insert(next).clone()
    }

    fn id_of(&self, name: &str) -> Option<String> {
        lock(&self.names).iter().find(|(_, known)| *known == name).map(|(id, _)| id.clone())
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *lock(&self.entries))
    }
}

/// `normalize(params)`: the temporary folder becomes `$cwd`.
fn normalize(value: &Value) -> Value {
    match value {
        Value::String(text) if text.contains("codebot-profile-") => json!("$cwd"),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        Value::Object(record) => Value::Object(record.iter().map(|(key, item)| (key.clone(), normalize(item))).collect()),
        other => other.clone(),
    }
}

// ---------- the clock ----------

#[derive(Default)]
struct Clock {
    now: Mutex<u64>,
    serial: AtomicU64,
    timers: Mutex<BTreeMap<(u64, u64), oneshot::Sender<()>>>,
}

impl Timers for Clock {
    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        let (fire, fired) = oneshot::channel();
        let at = *lock(&self.now) + duration.as_millis() as u64;
        lock(&self.timers).insert((at, self.serial.fetch_add(1, Ordering::Relaxed)), fire);
        Box::pin(async move {
            let _ = fired.await;
        })
    }
}

async fn settle() {
    for _ in 0..400 {
        tokio::task::yield_now().await;
    }
}

async fn advance(clock: &Clock, ms: u64) {
    let target = *lock(&clock.now) + ms;
    loop {
        let next = {
            let mut timers = lock(&clock.timers);
            let key = timers.keys().next().copied().filter(|(at, _)| *at <= target);
            key.and_then(|key| timers.remove(&key).map(|fire| (key.0, fire)))
        };
        let Some((at, fire)) = next else { break };
        *lock(&clock.now) = at;
        let _ = fire.send(());
        settle().await;
    }
    *lock(&clock.now) = target;
}

// ---------- the fake client ----------

struct FakeClient {
    number: u64,
    trace: Arc<Trace>,
    setup: Value,
    hanging: Mutex<HashMap<String, oneshot::Sender<()>>>,
    sender: mpsc::UnboundedSender<RuntimeEvent>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<RuntimeEvent>>>,
    running: AtomicBool,
}

impl FakeClient {
    fn normal(&self, method: &str) -> Value {
        match method {
            "thread/start" => json!({ "thread": { "id": format!("T{}", self.number) } }),
            "initialize" => json!({ "userAgent": "codex" }),
            "config/read" => json!({ "config": { "model": "gpt-5" } }),
            _ => json!({}),
        }
    }

    fn release(&self, method: &str) {
        if let Some(release) = lock(&self.hanging).remove(method) {
            let _ = release.send(());
        }
    }
}

#[async_trait]
impl RuntimeClient for FakeClient {
    fn provider(&self) -> &str {
        "codex"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { provider: "codex".into(), ..Capabilities::default() }
    }
    fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
    fn start(&self) -> Result<(), String> {
        self.trace.push(json!(["start", self.number]));
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }
    async fn request(&self, method: &str, params: Value, _timeout: Option<Duration>) -> Result<Value, ClientFailure> {
        self.trace.push(json!(["request", self.number, method, normalize(&params)]));
        let scripted = self.setup.get("answers").and_then(|answers| answers.get(method)).cloned();
        if let Some(scripted) = scripted {
            if scripted.get("hang").is_some() {
                let (release, released) = oneshot::channel();
                lock(&self.hanging).insert(method.to_owned(), release);
                let _ = released.await;
                return Ok(self.normal(method));
            }
            if let Some(fail) = scripted.get("fail").and_then(Value::as_str) {
                return Err(ClientFailure::Other(fail.to_owned()));
            }
            if let Some(result) = scripted.get("result") {
                return Ok(result.clone());
            }
        }
        Ok(self.normal(method))
    }
    fn notify(&self, method: &str, _params: Option<Value>) {
        self.trace.push(json!(["notify", self.number, method]));
    }
    fn respond(&self, id: &Value, result: Value) {
        self.trace.push(json!(["respond", self.number, id, result]));
    }
    fn respond_error(&self, id: &Value, code: i64, message: &str, _data: Option<Value>) {
        self.trace.push(json!(["respondError", self.number, id, { "code": code, "message": message }]));
    }
    async fn stop(&self) {
        self.trace.push(json!(["stop", self.number]));
        self.running.store(false, Ordering::SeqCst);
    }
    fn take_events(&self) -> Option<mpsc::UnboundedReceiver<RuntimeEvent>> {
        lock(&self.receiver).take()
    }
}

// ---------- the fake hooks ----------

struct Hooks {
    trace: Arc<Trace>,
    setup: Value,
    clients: Mutex<Vec<Arc<FakeClient>>>,
    replies: Mutex<HashMap<String, Value>>,
    busy: AtomicBool,
    sends: AtomicU64,
    summary_release: Mutex<Option<oneshot::Sender<()>>>,
}

impl Hooks {
    fn client(&self, number: Option<u64>) -> Arc<FakeClient> {
        let clients = lock(&self.clients);
        let index = number.map_or(clients.len(), |number| number as usize) - 1;
        Arc::clone(&clients[index])
    }
}

#[async_trait]
impl LiveVoiceHooks for Hooks {
    fn agent(&self, agent_id: &str) -> Result<Value, String> {
        match self.setup.get("agents").and_then(|agents| agents.get(agent_id)).and_then(Value::as_str) {
            Some(name) => Ok(json!({ "id": agent_id, "name": name })),
            None => Err("The selected agent no longer exists.".into()),
        }
    }

    async fn relay(&self, agent: &Value) -> Result<LiveVoiceRelay, String> {
        self.trace.push(json!(["relay", agent["id"]]));
        if let Some(fail) = self.setup.get("relayFails").and_then(Value::as_str) {
            return Err(fail.to_owned());
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut clients = lock(&self.clients);
        let client = Arc::new(FakeClient {
            number: clients.len() as u64 + 1,
            trace: Arc::clone(&self.trace),
            setup: self.setup.clone(),
            hanging: Mutex::default(),
            sender,
            receiver: Mutex::new(Some(receiver)),
            running: AtomicBool::default(),
        });
        clients.push(Arc::clone(&client));
        Ok(LiveVoiceRelay { client, model: "gpt-5.4-mini".into(), effort: json!("low") })
    }

    async fn send(&self, agent_id: &str, relayed: Value, sender: Option<Value>) -> Result<String, String> {
        self.trace.push(json!(["send", agent_id, relayed, sender]));
        let index = self.sends.fetch_add(1, Ordering::SeqCst) as usize;
        let next = self.setup.get("sends").and_then(|sends| sends.get(index)).cloned();
        match next {
            Some(next) if next.get("fail").is_none() => Ok(next["id"].as_str().unwrap_or_default().to_owned()),
            Some(next) => Err(next["fail"].as_str().unwrap_or_default().to_owned()),
            None => Err("no delivery".into()),
        }
    }

    fn reply(&self, _agent_id: &str, delivery_id: &str) -> Option<LiveVoiceReply> {
        lock(&self.replies).get(delivery_id).and_then(LiveVoiceReply::from_value)
    }

    fn busy(&self, _agent_id: &str) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn answer(&self, agent_id: &str, thread_id: &str, turn_id: &str) -> Option<String> {
        if agent_id != "a1" || thread_id != "main-a1" {
            return None;
        }
        self.setup.get("turnAnswers").and_then(|answers| answers.get(turn_id)).and_then(Value::as_str).map(str::to_owned)
    }

    async fn summarize(&self, agent_id: &str, prompt: &str) -> Result<String, String> {
        self.trace.push(json!(["summarize", agent_id, prompt]));
        let summary = self.setup.get("summary").cloned().unwrap_or(json!({}));
        if summary.get("hang").is_some() {
            let (release, released) = oneshot::channel();
            *lock(&self.summary_release) = Some(release);
            let _ = released.await;
            return Ok("Waited summary.".into());
        }
        if let Some(fail) = summary.get("fail").and_then(Value::as_str) {
            return Err(fail.to_owned());
        }
        Ok(summary.get("text").and_then(Value::as_str).unwrap_or_default().to_owned())
    }

    fn emit(&self, event: Value, member_id: Option<&str>) {
        let mut event = event;
        let name = self.trace.name(event["sessionId"].as_str().unwrap_or_default());
        event["sessionId"] = json!(name);
        self.trace.push(json!(["emit", event, member_id]));
    }

    fn redact(&self, text: &str) -> String {
        text.replace("SECRET-123", "[redacted]")
    }

    fn other_accounts(&self, _agent_id: &str) -> bool {
        self.setup.get("otherAccounts").and_then(Value::as_bool).unwrap_or(false)
    }
}

// ---------- the replay ----------

fn split_stops(entries: Vec<Value>) -> (Vec<Value>, Vec<u64>) {
    let mut stops: Vec<u64> = Vec::new();
    let mut rest = Vec::new();
    for entry in entries {
        if entry[0] == "stop" {
            stops.push(entry[1].as_u64().unwrap_or_default());
        } else {
            rest.push(entry);
        }
    }
    stops.sort_unstable();
    (rest, stops)
}

async fn replay(case: &Value) -> Vec<String> {
    let name = case["name"].as_str().unwrap_or_default();
    let setup = case["setup"].clone();
    let trace = Arc::new(Trace::default());
    let clock = Arc::new(Clock::default());
    let hooks = Arc::new(Hooks {
        trace: Arc::clone(&trace),
        replies: Mutex::new(
            setup.get("replies").and_then(Value::as_object).map(|replies| {
                replies.iter().map(|(id, reply)| (id.clone(), reply.clone())).collect()
            })
            .unwrap_or_default(),
        ),
        busy: AtomicBool::new(setup.get("busy").and_then(Value::as_bool).unwrap_or(false)),
        setup,
        clients: Mutex::default(),
        sends: AtomicU64::default(),
        summary_release: Mutex::default(),
    });
    let engine = LiveVoice::new(Arc::clone(&hooks) as Arc<dyn LiveVoiceHooks>, Arc::clone(&clock) as Arc<dyn Timers>);
    let mut failures = Vec::new();
    for (index, recorded) in case["steps"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        let step = &recorded["step"];
        let client_number = step.get("client").and_then(Value::as_u64);
        match step["do"].as_str().unwrap_or_default() {
            "start" => {
                let engine = Arc::clone(&engine);
                let trace = Arc::clone(&trace);
                let input = step["input"].clone();
                let voice = step.get("voice").and_then(Value::as_str).map(str::to_owned);
                let owner = step.get("owner").and_then(LiveVoiceOwner::from_value);
                tokio::spawn(async move {
                    match engine.start(&input, voice.as_deref(), owner).await {
                        Ok(session) => {
                            let name = trace.name(session["sessionId"].as_str().unwrap_or_default());
                            trace.push(json!(["started", { "sessionId": name, "sdp": session["sdp"] }]));
                        }
                        Err(error) => trace.push(json!(["startFailed", error])),
                    }
                });
            }
            "stop" => {
                let id = match &step["session"] {
                    Value::Number(number) => trace.id_of(&format!("S{number}")),
                    Value::String(id) => Some(id.clone()),
                    _ => None,
                };
                let member = step.get("memberId").and_then(Value::as_str).map(str::to_owned);
                let engine = Arc::clone(&engine);
                let trace = Arc::clone(&trace);
                tokio::spawn(async move {
                    engine.stop(id.as_deref().unwrap_or("unknown"), member.as_deref()).await;
                    trace.push(json!(["stopped"]));
                });
            }
            "notify" => {
                let method = step["method"].as_str().unwrap_or_default().to_owned();
                let event = RuntimeEvent::Notification { method, params: step["params"].clone() };
                let _ = hooks.client(client_number).sender.send(event);
            }
            "request" => {
                let event = RuntimeEvent::Request {
                    id: step["id"].clone(),
                    method: step["method"].as_str().unwrap_or_default().to_owned(),
                    params: step["params"].clone(),
                };
                let _ = hooks.client(client_number).sender.send(event);
            }
            "abort" => {
                let event = RuntimeEvent::RequestCancelled { id: step["id"].clone(), provider_stopped_waiting: true };
                let _ = hooks.client(client_number).sender.send(event);
            }
            "exit" => {
                let event = RuntimeEvent::Exit { message: "codex exited".into(), detail: None, process_exit: true };
                let _ = hooks.client(client_number).sender.send(event);
            }
            "observe" => engine.observe(&step["event"]),
            "advance" => advance(&clock, step["ms"].as_u64().unwrap_or_default()).await,
            "reply" => {
                lock(&hooks.replies).insert(step["deliveryId"].as_str().unwrap_or_default().to_owned(), step["reply"].clone());
            }
            "busy" => hooks.busy.store(step["value"].as_bool().unwrap_or(false), Ordering::SeqCst),
            "release" => hooks.client(client_number).release(step["method"].as_str().unwrap_or_default()),
            "releaseSummary" => {
                if let Some(release) = lock(&hooks.summary_release).take() {
                    let _ = release.send(());
                }
            }
            "dispose" => {
                let engine = Arc::clone(&engine);
                let trace = Arc::clone(&trace);
                tokio::spawn(async move {
                    engine.dispose().await;
                    trace.push(json!(["disposed"]));
                });
            }
            other => panic!("unknown step {other}"),
        }
        settle().await;
        let (got, got_stops) = split_stops(trace.take());
        let (want, want_stops) = split_stops(recorded["trace"].as_array().cloned().unwrap_or_default());
        if got != want || got_stops != want_stops {
            failures.push(format!(
                "{name} step {index} {step}\n  want {}\n  got  {}\n  stops want {want_stops:?} got {got_stops:?}",
                serde_json::to_string_pretty(&want).unwrap_or_default(),
                serde_json::to_string_pretty(&got).unwrap_or_default(),
            ));
            break;
        }
    }
    failures
}

#[tokio::test(flavor = "current_thread")]
async fn the_engine_replays_the_typescript_cases() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().cloned().unwrap_or_default();
    assert!(cases.len() >= 50, "the fixture has its cases");
    let mut failures = Vec::new();
    for case in &cases {
        failures.extend(replay(case).await);
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n\n"));
}

#[test]
fn speech_text_matches_typescript() {
    let fixture = fixture();
    let cases = fixture["speech"].as_array().cloned().unwrap_or_default();
    assert!(cases.len() >= 20);
    for case in cases {
        let input = case[0].as_str().unwrap_or_default();
        assert_eq!(speech_text_from_markdown(input), case[1].as_str().unwrap_or_default(), "input {input:?}");
    }
}
