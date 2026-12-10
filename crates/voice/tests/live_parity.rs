//! Live voice against the TypeScript code (VOICE-B): `tests/fixtures/ts-live.json`, recorded by
//! `tests/ts/record-live.ts` from the live voice handlers of `voice-handlers.ts`, with a fake agent service, fake
//! remote servers and fake windows. The Rust `LiveVoice` runs the same steps with the same fakes installed in the
//! shared services; after each step the calls, the service and server calls and the `voice:live-event` events must be
//! the recorded ones. Windows: Electron's `destroyed` is [`LiveVoice::owner_destroyed`]; `render-process-gone` and a
//! main-frame, cross-document `did-start-navigation` are [`LiveVoice::release_owner`] (the shell filters the
//! navigations, as `watchLiveOwner` does).
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_app_services::{AgentService, AppServices, RemoteRequestInit, RemoteServers, ServiceError};
use codebot_voice::error::VoiceError;
use codebot_voice::events::{self, Events};
use codebot_voice::live::LiveVoice;
use codebot_voice::prefs::SpeechPreferenceStore;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const REMOTE_STOP: &str = "/v1/live-voice/stop";

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-live.json")).expect("fixture")
}

type Waiting = Arc<Mutex<Vec<Option<oneshot::Sender<Value>>>>>;

/// The scripted answers of the recorder: `{ value }`, `{ error: { message, reference? } }` or `{ wait: true }`.
struct Script {
    queue: Mutex<VecDeque<Value>>,
    waiting: Waiting,
}

impl Script {
    fn new(answers: &Value, waiting: &Waiting) -> Self {
        let queue = answers.as_array().cloned().unwrap_or_default().into();
        Self { queue: Mutex::new(queue), waiting: Arc::clone(waiting) }
    }

    /// The next answer, at once or when a `resolve` step gives it.
    async fn answer(&self, fallback: Value) -> Result<Value, ServiceError> {
        let next = self.queue.lock().unwrap().pop_front().unwrap_or(fallback);
        let given = if next["wait"] == true {
            let (sender, receiver) = oneshot::channel();
            self.waiting.lock().unwrap().push(Some(sender));
            receiver.await.expect("a resolve step")
        } else {
            next
        };
        match given.get("error") {
            Some(error) => {
                let message = error["message"].as_str().expect("message");
                Err(match error["reference"].as_str() {
                    Some(reference) => ServiceError::with_reference(message, reference),
                    None => ServiceError::new(message),
                })
            }
            None => Ok(given.get("value").cloned().unwrap_or(Value::Null)),
        }
    }
}

struct FakeAgents {
    log: Arc<Mutex<Vec<Value>>>,
    starts: Script,
    stops: Script,
    prepared: Script,
}

#[async_trait]
impl AgentService for FakeAgents {
    async fn start_live_voice(&self, input: Value, voice: Option<&str>, owner: Value) -> Result<Value, ServiceError> {
        // Electron passes `(input, voice)`: no owner.
        assert!(owner.is_null());
        self.log.lock().unwrap().push(json!({ "startLiveVoice": { "input": input, "voice": voice, "arguments": 2 } }));
        self.starts.answer(json!({ "error": { "message": "No scripted start." } })).await
    }

    async fn stop_live_voice(&self, session_id: &str, member_id: Option<&str>) -> Result<(), ServiceError> {
        // Electron passes `(sessionId)`: no member.
        assert!(member_id.is_none());
        self.log.lock().unwrap().push(json!({ "stopLiveVoice": { "sessionId": session_id, "arguments": 1 } }));
        self.stops.answer(json!({ "value": null })).await.map(drop)
    }

    async fn prepare_voice_recording(&self, audio: Vec<u8>) -> Result<Vec<Value>, ServiceError> {
        self.log.lock().unwrap().push(json!({ "prepareVoiceRecording": { "bytes": audio.len() } }));
        let drafts = self.prepared.answer(json!({ "error": { "message": "No scripted recording." } })).await?;
        Ok(drafts.as_array().cloned().expect("drafts"))
    }
}

struct FakeServers {
    log: Arc<Mutex<Vec<Value>>>,
    capabilities: Value,
    routes: Map<String, Value>,
    scripts: Mutex<Vec<(String, Arc<Script>)>>,
    waiting: Waiting,
}

impl FakeServers {
    fn script(&self, path: &str) -> Arc<Script> {
        let mut scripts = self.scripts.lock().unwrap();
        if let Some((_, script)) = scripts.iter().find(|(known, _)| known == path) {
            return Arc::clone(script);
        }
        let script = Arc::new(Script::new(self.routes.get(path).unwrap_or(&Value::Null), &self.waiting));
        scripts.push((path.to_owned(), Arc::clone(&script)));
        script
    }
}

#[async_trait]
impl RemoteServers for FakeServers {
    async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
        self.log.lock().unwrap().push(json!({ "supportsCapability": [server_id, capability] }));
        self.capabilities[server_id] == true
    }

    async fn request(&self, server_id: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
        let mut shown = Map::new();
        if let Some(method) = init.method {
            shown.insert("method".into(), json!(method));
        }
        if let Some(body) = init.body {
            shown.insert("body".into(), body);
        }
        if let Some(timeout) = init.timeout_ms {
            shown.insert("timeoutMs".into(), json!(timeout));
        }
        self.log.lock().unwrap().push(json!({ "request": { "serverId": server_id, "path": path, "init": shown } }));
        let fallback = if path == REMOTE_STOP {
            json!({ "value": {} })
        } else {
            json!({ "error": { "message": "No scripted request." } })
        };
        self.script(path).answer(fallback).await
    }
}

/// `{ $bytes: [..] }` of the fixture as the wire carries bytes (`{ $bytes: base64 }`).
fn to_wire(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(to_wire).collect()),
        Value::Object(record) => match record.get("$bytes").and_then(Value::as_array) {
            Some(bytes) => {
                let bytes: Vec<u8> = bytes.iter().map(|byte| byte.as_u64().expect("byte") as u8).collect();
                json!({ "$bytes": STANDARD.encode(bytes) })
            }
            None => Value::Object(record.iter().map(|(key, item)| (key.clone(), to_wire(item))).collect()),
        },
        other => other.clone(),
    }
}

/// The call as the shell sends it: the calling window in `sender` (only an object payload can carry it).
fn with_sender(payload: &Value, sender: &str) -> Value {
    let mut input = to_wire(payload);
    if let Value::Object(record) = &mut input {
        record.insert("sender".into(), json!(sender));
    }
    input
}

type Call = (Option<JoinHandle<Result<Value, VoiceError>>>, Option<Value>);

async fn state_of(call: &mut Call) -> Value {
    if let Some(settled) = &call.1 {
        return settled.clone();
    }
    match call.0.as_ref() {
        Some(task) if task.is_finished() => {
            let settled = match call.0.take().expect("task").await.expect("join") {
                Ok(value) => json!({ "state": "resolved", "value": value }),
                Err(error) => json!({ "state": "rejected", "error": error.message, "reference": error.reference }),
            };
            call.1 = Some(settled.clone());
            settled
        }
        _ => json!({ "state": "pending" }),
    }
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

async fn run_case(case: &Value) {
    let name = case["name"].as_str().expect("name");
    let folder = tempfile::tempdir().expect("temp folder");
    let path = folder.path().join("speech-preference.json");
    if !case["speech"].is_null() {
        std::fs::write(&path, format!("{}\n", case["speech"])).expect("speech file");
    }
    let speech = Arc::new(SpeechPreferenceStore::new(path));
    speech.load().expect("load speech");
    let waiting: Waiting = Arc::default();
    let service_log: Arc<Mutex<Vec<Value>>> = Arc::default();
    let remote_log: Arc<Mutex<Vec<Value>>> = Arc::default();
    let services = AppServices::not_ready();
    services.install_agents(Arc::new(FakeAgents {
        log: Arc::clone(&service_log),
        starts: Script::new(&case["starts"], &waiting),
        stops: Script::new(&case["stops"], &waiting),
        prepared: Script::new(&case["prepared"], &waiting),
    }));
    services.install_servers(Arc::new(FakeServers {
        log: Arc::clone(&remote_log),
        capabilities: case["capabilities"].clone(),
        routes: case["remote"].as_object().cloned().unwrap_or_default(),
        scripts: Mutex::default(),
        waiting: Arc::clone(&waiting),
    }));
    let emitted: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&emitted);
    let live = Arc::new(LiveVoice::new(
        services.clone(),
        speech,
        Events::to(Arc::new(move |event: &str, payload: Value| {
            assert_eq!(event, events::LIVE_EVENT);
            sink.lock().unwrap().push(payload);
        })),
    ));
    let mut calls: Vec<Call> = Vec::new();
    let (mut seen_service, mut seen_remote, mut seen_events) = (0, 0, 0);
    for (index, (step, expected)) in
        case["steps"].as_array().unwrap().iter().zip(case["after"].as_array().unwrap()).enumerate()
    {
        let first = calls.len();
        let sender = step["sender"].as_str().unwrap_or("main");
        if let Some(payload) = step.get("start") {
            let (live, input) = (Arc::clone(&live), with_sender(payload, sender));
            calls.push((Some(tokio::spawn(async move { live.start(&input).await })), None));
        }
        if let Some(payload) = step.get("stop") {
            let (live, input) = (Arc::clone(&live), with_sender(payload, sender));
            calls.push((Some(tokio::spawn(async move { live.stop(&input).await })), None));
        }
        if let Some(payload) = step.get("keep") {
            let (live, input) = (Arc::clone(&live), to_wire(payload));
            calls.push((Some(tokio::spawn(async move { live.keep_recording(&input).await })), None));
        }
        if let Some(at) = step["resolve"].as_u64() {
            let sender = waiting.lock().unwrap()[at as usize].take().expect("a waiting call");
            let _ = sender.send(step["with"].clone());
        }
        if let Some(window) = step["destroy"].as_str() {
            live.owner_destroyed(window);
        }
        if let Some(window) = step["gone"].as_str() {
            live.release_owner(window);
        }
        if let Some(window) = step["navigate"].as_str()
            && step["main"] == true
            && step["same"] == false
        {
            live.release_owner(window);
        }
        if let Some(args) = step.get("remoteEvent") {
            services.server_events().publish("liveVoice", args);
        }
        if let Some(servers) = step.get("changed") {
            services.server_events().publish("changed", &json!([servers]));
        }
        settle().await;
        let mut states = Vec::new();
        for (at, call) in calls.iter_mut().enumerate() {
            let state = state_of(call).await;
            states.push(if at >= first || state["state"] != "pending" { state } else { Value::Null });
        }
        let service: Vec<Value> = service_log.lock().unwrap()[seen_service..].to_vec();
        let remote: Vec<Value> = remote_log.lock().unwrap()[seen_remote..].to_vec();
        let live_events: Vec<Value> = emitted.lock().unwrap()[seen_events..].to_vec();
        seen_service += service.len();
        seen_remote += remote.len();
        seen_events += live_events.len();
        let actual = json!({ "calls": states, "service": service, "remote": remote, "events": live_events });
        assert_eq!(&actual, expected, "{name}: step {index} {step}");
    }
}

#[test]
fn live_voice_follows_typescript() {
    let all = fixture();
    let cases = all["cases"].as_array().expect("cases");
    assert!(cases.len() >= 20);
    for case in cases {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        runtime.block_on(run_case(case));
    }
}

/// `service.on("liveVoice", forwardVoiceLiveEvent)` with `forwardVoiceLiveEvent(event, memberId = null)`, which
/// returns when `memberId !== null`: only the sessions of this computer's user reach the windows.
#[test]
fn agent_live_events_reach_the_windows_only_for_this_user() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        let folder = tempfile::tempdir().expect("temp folder");
        let speech = Arc::new(SpeechPreferenceStore::new(folder.path().join("speech-preference.json")));
        let services = AppServices::not_ready();
        let emitted: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let sink = Arc::clone(&emitted);
        let _live = LiveVoice::new(
            services.clone(),
            speech,
            Events::to(Arc::new(move |event: &str, payload: Value| {
                sink.lock().unwrap().push((event.to_owned(), payload));
            })),
        );
        let event = json!({ "type": "transcript", "sessionId": "s1", "role": "user", "text": "Hi", "final": true });
        services.agent_events().publish("liveVoice", &json!([event]));
        services.agent_events().publish("liveVoice", &json!([event, null]));
        services.agent_events().publish("liveVoice", &json!([event, "member-1"]));
        services.agent_events().publish("event", &json!([event]));
        let ended = json!({ "type": "ended", "sessionId": "s1", "error": null });
        services.agent_events().publish("liveVoice", &json!([ended, null]));
        let expected = vec![
            (events::LIVE_EVENT.to_owned(), event.clone()),
            (events::LIVE_EVENT.to_owned(), event),
            (events::LIVE_EVENT.to_owned(), ended),
        ];
        assert_eq!(*emitted.lock().unwrap(), expected);
    });
}
