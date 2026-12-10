//! CLIENT: the Rust stdio MCP relay (`codebot_mcp::stdio_relay`) against the TS relay on the SDK's server transport.
//! `tests/ts/record-stdio-relay.ts` (run under Node) recorded `fixtures/stdio-relay.cases.json`: the same steps
//! (raw HTTP requests, the app's tool calls, waits, `close`) against the same mock server
//! (`tests/ts/relay-mock-server.cjs`, run with `node`). Each answer must match: status, content type, session
//! header, JSON body or SSE events, the GET stream's events, the launch count and the abandoned initializes.
#![cfg(feature = "stdio-relay")]
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use codebot_mcp::stdio_relay::{RelayTimings, RelayedToolOutcome, StdioMcpLaunch, StdioMcpRelay};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Mutex;

fn cases() -> Vec<Value> {
    let path = format!("{}/tests/fixtures/stdio-relay.cases.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("recorded cases")).expect("cases parse")
}

fn sse_events(text: &str) -> Vec<Value> {
    text.split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .map(|block| {
            let data: Vec<&str> = block.lines().filter_map(|line| line.strip_prefix("data: ")).collect();
            if data.is_empty() { json!({ "comment": block }) } else { serde_json::from_str(&data.join("\n")).expect("event data") }
        })
        .collect()
}

struct OpenStream {
    events: Arc<Mutex<Vec<Value>>>,
    done: tokio::task::JoinHandle<()>,
}

async fn run(case: &Value) -> Vec<Value> {
    let folder = tempfile::tempdir().expect("temp folder");
    let launches = folder.path().join("launches");
    std::fs::write(&launches, "").expect("launch file");
    let abandoned = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&abandoned);
    let script = format!("{}/tests/ts/relay-mock-server.cjs", env!("CARGO_MANIFEST_DIR"));
    let relay = StdioMcpRelay::start(
        StdioMcpLaunch {
            command: "node".into(),
            args: vec![script, case["mode"].as_str().expect("mode").into()],
            windows_verbatim: false,
            env: vec![
                ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
                ("RELAY_LAUNCHES".into(), launches.to_string_lossy().into_owned()),
            ],
            cwd: folder.path().to_string_lossy().into_owned(),
            on_start_abandoned: Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
        },
        RelayTimings::default(),
    )
    .await
    .expect("relay starts");
    // Plain HTTP to 127.0.0.1; the crate's reqwest has no default TLS provider, so it gets ring here.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder().no_proxy().build().expect("http client");
    let mut session: Option<String> = None;
    let mut streams: HashMap<String, OpenStream> = HashMap::new();
    let mut results = Vec::new();
    for step in case["steps"].as_array().expect("steps") {
        match step["op"].as_str().expect("op") {
            "wait" => {
                tokio::time::sleep(Duration::from_millis(step["ms"].as_u64().expect("ms"))).await;
                results.push(Value::Null);
            }
            "launches" => {
                let count = std::fs::read_to_string(&launches).expect("launches").lines().filter(|line| !line.is_empty()).count();
                results.push(json!({ "launches": count }));
            }
            "abandoned" => results.push(json!({ "abandoned": abandoned.load(Ordering::SeqCst) })),
            "close" => {
                relay.close().await;
                results.push(json!({ "closed": true }));
            }
            "events" => {
                let stream = streams.get_mut(step["stream"].as_str().expect("stream")).expect("open stream");
                let _ = tokio::time::timeout(Duration::from_millis(200), &mut stream.done).await;
                results.push(json!({ "events": stream.events.lock().await.clone() }));
            }
            "call" => {
                let outcome = relay.call_tool(step["name"].as_str().expect("name"), &step["arguments"]).await;
                let call = match outcome {
                    None => Value::Null,
                    Some(RelayedToolOutcome::Result(result)) => json!({ "result": result }),
                    Some(RelayedToolOutcome::Error(error)) => json!({ "error": error }),
                };
                results.push(json!({ "call": call }));
            }
            "http" => {
                let method = reqwest::Method::from_bytes(step["method"].as_str().expect("method").as_bytes()).expect("method");
                let mut request = http.request(method, &relay.url);
                for (name, value) in step["headers"].as_object().into_iter().flatten() {
                    let value = value.as_str().expect("header");
                    let value = if value == "$session" { session.clone().unwrap_or_default() } else { value.to_string() };
                    request = request.header(name.as_str(), value);
                }
                match step["token"].as_str().unwrap_or("right") {
                    "none" => {}
                    "right" => request = request.header("authorization", format!("Bearer {}", relay.token)),
                    _ => request = request.header("authorization", "Bearer wrong"),
                }
                match &step["body"] {
                    Value::Null => {}
                    Value::String(raw) => request = request.body(raw.clone()),
                    body => request = request.body(body.to_string()),
                }
                let started = tokio::time::Instant::now();
                let response = match request.send().await {
                    Ok(response) => response,
                    Err(_) => {
                        results.push(json!({ "failed": "refused" }));
                        continue;
                    }
                };
                let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_string);
                let session_header = header("mcp-session-id");
                if let Some(id) = &session_header {
                    session = Some(id.clone());
                }
                let content_type = header("content-type");
                let mut result = json!({
                    "status": response.status().as_u16(),
                    "contentType": content_type,
                    "session": session_header.as_ref().map(|_| "$session"),
                });
                if let Some(allow) = header("allow") {
                    result["allow"] = json!(allow);
                }
                match step["read"].as_str() {
                    Some("abort") => {
                        let left = Duration::from_millis(step["abortMs"].as_u64().expect("abortMs")).saturating_sub(started.elapsed());
                        result["body"] = json!(if tokio::time::timeout(left, response.text()).await.is_ok() { "finished" } else { "aborted" });
                    }
                    Some("open") => {
                        let events = Arc::new(Mutex::new(Vec::new()));
                        let sink = Arc::clone(&events);
                        let done = tokio::spawn(async move {
                            let mut body = response.bytes_stream();
                            let mut text = String::new();
                            loop {
                                match body.next().await {
                                    Some(Ok(chunk)) => {
                                        text.push_str(&String::from_utf8_lossy(&chunk));
                                        while let Some(at) = text.find("\n\n") {
                                            let block: String = text.drain(..at + 2).collect();
                                            sink.lock().await.extend(sse_events(&block));
                                        }
                                    }
                                    Some(Err(_)) => {
                                        sink.lock().await.push(json!({ "ended": "error" }));
                                        return;
                                    }
                                    None => {
                                        sink.lock().await.push(json!({ "ended": true }));
                                        return;
                                    }
                                }
                            }
                        });
                        streams.insert(step["stream"].as_str().expect("stream").to_string(), OpenStream { events, done });
                    }
                    _ if content_type.as_deref() == Some("text/event-stream") => {
                        result["events"] = json!(sse_events(&response.text().await.expect("sse body")));
                    }
                    _ => {
                        let text = response.text().await.expect("body");
                        result["body"] = if text.is_empty() { json!("") } else { serde_json::from_str(&text).expect("json body") };
                    }
                }
                results.push(result);
            }
            other => panic!("unknown step {other}"),
        }
    }
    relay.close().await;
    results
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_relay_answers_like_the_ts_relay_on_the_sdk_transport() {
    for case in cases() {
        let name = case["name"].as_str().expect("name").to_string();
        let results = run(&case).await;
        let want = case["results"].as_array().expect("results");
        assert_eq!(results.len(), want.len(), "{name}: result count");
        for (index, (got, want)) in results.iter().zip(want).enumerate() {
            assert_eq!(got, want, "{name}: step {index} ({})", case["steps"][index]);
        }
    }
}
