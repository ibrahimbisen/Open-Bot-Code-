//! Parity with the TypeScript `localModelServers`: `crates/core/tests/fixtures/client-b-local-model-servers.json`,
//! recorded by `crates/core/tests/ts/record-local-model-servers.ts` (the real parsers and `LocalModelServerMonitor`
//! over a local mock; every other address is refused, here too).
use super::contract::*;
use super::inputs::*;
use super::monitor::{Monitor, Options, Visibility};
use super::{Endpoints, LocalModelServers};
use codebot_services::model_server_http::HttpServerReader;
use codebot_services::model_servers::{Answer, ReadFailure, ReadRequest, ServerReader};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/client-b-local-model-servers.json")).unwrap()
}

fn outcome<T>(result: Result<T, String>, json: impl Fn(T) -> Value) -> Value {
    match result {
        Ok(value) => json!({ "ok": json(value) }),
        Err(error) => json!({ "error": error }),
    }
}

fn with_input(input: &Value, outcome: Value) -> Value {
    let mut out = json!({ "input": input });
    out.as_object_mut().unwrap().extend(outcome.as_object().unwrap().clone());
    out
}

#[test]
fn inputs_parse_like_ts() {
    let parsers = &fixture()["parsers"];
    let check = |name: &str, parse: &dyn Fn(&Value) -> Value| {
        for case in parsers[name].as_array().unwrap() {
            let input = case.get("input").cloned().unwrap_or(Value::Null);
            assert_eq!(with_input(&input, parse(&input)), *case, "{name} {input}");
        }
    };
    check("test", &|input| outcome(parse_test(input), |value| value.to_json()));
    check("save", &|input| outcome(parse_save(input), |(id, settings)| json!({ "id": id, "settings": settings })));
    check("scan", &|input| outcome(parse_scan(input), |host| json!({ "host": host })));
    check("refresh", &|input| outcome(parse_refresh(input), |id| json!({ "id": id })));
    check("watch", &|input| {
        outcome(parse_watch(input), |(id, mode)| {
            let mode = match mode {
                WatchMode::Visible => "visible",
                WatchMode::Hidden => "hidden",
                WatchMode::Off => "off",
            };
            json!({ "watchId": id, "mode": mode })
        })
    });
}

#[test]
fn helpers_match_ts() {
    let helpers = &fixture()["helpers"];
    let taken: HashSet<&str> = ["taken", "ollama", "ollama-2"].into();
    for case in helpers["suggest"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_eq!(suggest_server_id(name, &|id| taken.contains(id)), case["id"], "{name}");
    }
    for case in helpers["addresses"].as_array().unwrap() {
        let address = case["address"].as_str().unwrap();
        let actual = json!({
            "address": address,
            "local": is_local_network_address(address),
            "monitored": monitored(&json!({}), address),
            "monitoredOff": monitored(&json!({ "monitored": false }), address),
            "display": display_url(address),
            "key": endpoint_key(address),
        });
        assert_eq!(actual, *case, "{address}");
    }
}

// ---- the mock -------------------------------------------------------------------------------------------------

#[derive(Default)]
struct MockState {
    routes: HashMap<String, Value>,
    requests: Vec<String>,
}

async fn mock() -> (String, Arc<Mutex<MockState>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(MockState::default()));
    let shared = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let state = Arc::clone(&shared);
            tokio::spawn(async move {
                let mut received = Vec::new();
                let mut buffer = [0u8; 4096];
                let head = loop {
                    let Ok(read) = socket.read(&mut buffer).await else { return };
                    if read == 0 {
                        return;
                    }
                    received.extend_from_slice(&buffer[..read]);
                    if let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&received[..end]).into_owned();
                    }
                };
                let mut lines = head.split("\r\n");
                let first: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
                let route = format!("{} {}", first[0], first.get(1).copied().unwrap_or_default());
                let mut headers: Vec<(String, String)> = lines
                    .filter_map(|line| line.split_once(':'))
                    .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_owned()))
                    .collect();
                headers.sort();
                let accept = headers.iter().find(|(name, _)| name == "accept").map(|(_, value)| value.clone()).unwrap_or_default();
                let mut line = vec![route.clone(), format!("accept={accept}")];
                line.extend(
                    headers
                        .iter()
                        .filter(|(name, _)| name == "authorization" || name.starts_with("x-"))
                        .map(|(name, value)| format!("{name}={value}")),
                );
                let answer = {
                    let mut state = state.lock().unwrap();
                    state.requests.push(line.join(" "));
                    state.routes.get(&route).cloned().unwrap_or_else(|| json!({ "status": 404, "body": "not found" }))
                };
                let body = answer["body"].as_str().unwrap_or_default().to_owned();
                let status = answer["status"].as_u64().unwrap_or(200);
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (origin, state)
}

/// The mock only: every other address refuses the connection (as the recorder's `fetch`).
struct OnlyMock(String);

impl ServerReader for OnlyMock {
    fn read(&self, request: &ReadRequest) -> Result<Answer, ReadFailure> {
        if request.url.origin().ascii_serialization() != self.0 {
            return Err(ReadFailure::Refused);
        }
        HttpServerReader.read(request)
    }
}

fn fill(value: &Value, origin: &str, host: &str) -> Value {
    match value {
        Value::String(text) => json!(text.replace("{origin}", origin).replace("{host}", host)),
        Value::Array(items) => Value::Array(items.iter().map(|item| fill(item, origin, host)).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), fill(item, origin, host))).collect()),
        other => other.clone(),
    }
}

fn placeholders(value: &Value, origin: &str, host: &str, key: &str) -> Value {
    match value {
        Value::String(text) => json!(text.replace(origin, "{origin}").replace(host, "{host}")),
        Value::Number(_) if key == "responseMs" => json!(0),
        Value::Array(items) => Value::Array(items.iter().map(|item| placeholders(item, origin, host, "")).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(name, item)| (name.clone(), placeholders(item, origin, host, name))).collect())
        }
        other => other.clone(),
    }
}

struct Timer {
    run: Option<Box<dyn FnOnce() + Send>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_monitor_reads_like_ts() {
    let (origin, mock) = mock().await;
    let host = origin.trim_start_matches("http://").to_owned();
    for scenario in fixture()["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let entries: Arc<Mutex<Vec<Value>>> = Arc::default();
        let clock: Arc<Mutex<f64>> = Arc::default();
        let pending: Arc<Mutex<Option<Timer>>> = Arc::default();
        let scheduled: Arc<Mutex<Vec<f64>>> = Arc::default();
        let emitted: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (entries_of, now_of, timers, delays) = (Arc::clone(&entries), Arc::clone(&clock), Arc::clone(&pending), Arc::clone(&scheduled));
        let monitor = Monitor::new(Options {
            entries: Arc::new(move || entries_of.lock().unwrap().clone()),
            catalog: None,
            timing: super::monitor::DEFAULT_TIMING,
            now: Arc::new(move || *now_of.lock().unwrap()),
            schedule: Arc::new(move |delay, run| {
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                *timers.lock().unwrap() = Some(Timer { run: Some(run), cancelled: Arc::clone(&cancelled) });
                delays.lock().unwrap().push(delay);
                Box::new(move || cancelled.store(true, std::sync::atomic::Ordering::SeqCst))
            }),
            measure: super::monitor::measure_with(Arc::new(OnlyMock(origin.clone()))),
        });
        let mut subscriptions: HashMap<String, u64> = HashMap::new();
        for (index, expected) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            mock.lock().unwrap().requests.clear();
            scheduled.lock().unwrap().clear();
            emitted.lock().unwrap().clear();
            let step = fill(expected, &origin, &host);
            let mut result: Option<Value> = None;
            match step["do"].as_str().unwrap() {
                "routes" => mock.lock().unwrap().routes = step["routes"].as_object().unwrap().clone().into_iter().collect(),
                "entries" => *entries.lock().unwrap() = step["entries"].as_array().unwrap().clone(),
                "clock" => *clock.lock().unwrap() = step["now"].as_f64().unwrap(),
                "statuses" => result = Some(json!({ "ok": monitor.statuses() })),
                "subscribe" | "visibility" => {
                    let visibility = if step["visibility"] == "visible" { Visibility::Visible } else { Visibility::Hidden };
                    let key = step["name"].as_str().unwrap().to_owned();
                    if step["do"] == "subscribe" {
                        let sink = Arc::clone(&emitted);
                        subscriptions.insert(key, monitor.subscribe(Arc::new(move |statuses| sink.lock().unwrap().push(statuses)), visibility));
                    } else {
                        monitor.set_visibility(subscriptions[&key], visibility);
                    }
                }
                "unsubscribe" => monitor.unsubscribe(subscriptions[step["name"].as_str().unwrap()]),
                "refresh" => result = Some(json!({ "ok": monitor.refresh(step["id"].as_str()).await })),
                "test" => {
                    let input = parse_test(&step["input"]).unwrap();
                    result = Some(json!({ "ok": monitor.test(&input).await }));
                }
                "scanHost" => {
                    let host = parse_scan(&json!({ "host": step["host"] })).unwrap();
                    result = Some(outcome(monitor.scan_host(&host).await, |value| value));
                }
                "fire" => {
                    let timer = pending.lock().unwrap().take();
                    if let Some(mut timer) = timer
                        && !timer.cancelled.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        (timer.run.take().unwrap())();
                    }
                    monitor.settled().await;
                }
                "close" => monitor.close(),
                other => panic!("unknown step {other}"),
            }
            let mut requests = mock.lock().unwrap().requests.clone();
            requests.sort();
            let emitted = emitted.lock().unwrap().clone();
            let mut actual = expected.as_object().unwrap().clone();
            for key in ["result", "emitted", "lastEmitted", "scheduled", "armed", "subscribers", "requests"] {
                actual.remove(key);
            }
            if let Some(result) = result {
                actual.insert("result".into(), result);
            }
            actual.insert("emitted".into(), json!(emitted.len()));
            actual.insert("lastEmitted".into(), emitted.last().cloned().unwrap_or(Value::Null));
            actual.insert("scheduled".into(), Value::Array(scheduled.lock().unwrap().iter().map(|delay| number(*delay)).collect()));
            actual.insert("armed".into(), json!(monitor.timer_armed()));
            actual.insert("subscribers".into(), json!(monitor.subscriber_count()));
            actual.insert("requests".into(), json!(requests));
            let actual = placeholders(&Value::Object(actual), &origin, &host, "");
            assert_eq!(actual, *expected, "{name}: step {index}");
        }
        monitor.close();
    }
}

// ---- the handlers (logic of local-model-servers-handlers.ts) ---------------------------------------------------

struct FakeEndpoints(Mutex<Vec<Value>>);

impl Endpoints for FakeEndpoints {
    fn local_servers(&self) -> Vec<Value> {
        self.0.lock().unwrap().clone()
    }
    fn set_local_server_settings(&self, id: &str, settings: &Value) -> Result<(), String> {
        let mut entries = self.0.lock().unwrap();
        let entry = entries.iter_mut().find(|entry| entry["id"] == id).ok_or_else(|| {
            codebot_provider_admin::texts::text("error.provider.endpointNotSaved")
        })?;
        entry["settings"] = settings.clone();
        Ok(())
    }
}

fn handlers(entries: Vec<Value>) -> (LocalModelServers, Arc<Mutex<Vec<(String, Value)>>>) {
    let endpoints = Arc::new(FakeEndpoints(Mutex::new(entries)));
    let reader = Arc::clone(&endpoints);
    let monitor = Monitor::new(Options {
        entries: Arc::new(move || reader.local_servers()),
        catalog: None,
        timing: super::monitor::DEFAULT_TIMING,
        now: Arc::new(|| 5.0),
        schedule: Arc::new(|_, _| Box::new(|| {})),
        measure: super::monitor::measure_with(Arc::new(OnlyMock(String::new()))),
    });
    let sent: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let sink = Arc::clone(&sent);
    let servers = LocalModelServers::new(monitor, endpoints, Arc::new(move |window, statuses| sink.lock().unwrap().push((window.to_owned(), statuses))));
    (servers, sent)
}

#[tokio::test]
async fn watches_are_per_window_and_limited() {
    let entry = json!({ "id": "box", "name": "Box", "baseUrl": "http://127.0.0.1:9/v1", "apiKey": null, "headers": [], "settings": {} });
    let (servers, sent) = handlers(vec![entry]);
    let watch = |window: &str, id: &str, mode: &str| json!({ "watchId": id, "mode": mode, "subscriber": window });
    assert_eq!(servers.call("local-model-servers:watch", &watch("main", "w", "visible")).await, Ok(Value::Null));
    assert_eq!(servers.monitor.subscriber_count(), 1);
    // The same window and watch id: a visibility change, not a second subscription.
    servers.call("local-model-servers:watch", &watch("main", "w", "hidden")).await.unwrap();
    servers.call("local-model-servers:watch", &watch("chat-1", "w", "visible")).await.unwrap();
    assert_eq!(servers.monitor.subscriber_count(), 2);
    for index in 0..20 {
        servers.call("local-model-servers:watch", &watch("chat-2", &format!("w{index}"), "visible")).await.unwrap();
    }
    assert_eq!(servers.monitor.subscriber_count(), super::contract::LIMIT_WATCHES);
    servers.call("local-model-servers:watch", &watch("main", "w", "off")).await.unwrap();
    servers.call("local-model-servers:watch", &watch("main", "w", "off")).await.unwrap();
    assert_eq!(servers.monitor.subscriber_count(), super::contract::LIMIT_WATCHES - 1);
    servers.call(super::RELEASE, &json!({ "subscriber": "chat-2" })).await.unwrap();
    assert_eq!(servers.monitor.subscriber_count(), 1);
    // A reading goes to the window of the watch.
    servers.monitor.refresh(None).await;
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "chat-1");
    assert_eq!(sent[0].1[0]["state"], "offline");
    assert_eq!(
        servers.call("local-model-servers:watch", &json!({ "watchId": "w", "mode": "x" })).await,
        Err("Invalid watch request.".to_owned())
    );
}

#[tokio::test]
async fn save_settings_saves_then_reads_every_server() {
    let entry = json!({ "id": "box", "name": "Box", "baseUrl": "http://127.0.0.1:9/v1", "apiKey": null, "headers": [], "settings": {} });
    let (servers, _) = handlers(vec![entry]);
    let saved = servers.call("local-model-servers:save-settings", &json!({ "id": "box", "settings": { "monitored": false } })).await.unwrap();
    assert_eq!(saved[0]["state"], "off");
    assert_eq!(saved[0]["settings"], json!({ "monitored": false }));
    let missing = servers.call("local-model-servers:save-settings", &json!({ "id": "gone", "settings": {} })).await;
    assert_eq!(missing, Err("This endpoint is not saved. Refresh the list and try again.".to_owned()));
    let listed = servers.call("local-model-servers:list", &Value::Null).await.unwrap();
    assert_eq!(listed, saved);
}
