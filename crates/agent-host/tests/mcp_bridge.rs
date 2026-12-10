//! The CodeBot MCP bridge (`providers::mcp_bridge`) against the TS `LocalMcpBridge`: replays
//! `tests/fixtures/mcp-bridge.json` (written by `tools/record-mcp-bridge.ts` from the real TS bridge) and compares
//! every HTTP answer (status, content type, `allow`, body, SSE messages), every call that reached the tool caller and
//! every session answer.
//!
//! Owner: AGENT-PROV.
use codebot_agent_host::providers::mcp_bridge::{
    ActiveTurn, BridgeCall, BridgeSession, CallSignal, McpBridge, ToolCaller, ToolNamespace,
};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FIXTURE: &str = include_str!("fixtures/mcp-bridge.json");

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The stand-in of the facade's `#callTool`: answers by tool name, keeps what it was given.
fn caller(calls: Arc<Mutex<Vec<Value>>>) -> ToolCaller {
    Arc::new(move |call: BridgeCall, _signal: CallSignal, detach: Option<u64>, subagent: bool| {
        let mut record = call.to_value();
        if let Some(fields) = record.as_object_mut() {
            fields.insert("detachAfterMs".into(), json!(detach));
            fields.insert("subagent".into(), json!(subagent));
        }
        lock(&calls).push(record);
        Box::pin(async move {
            match call.tool.as_str() {
                "echo" => Ok(json!({
                    "success": true,
                    "contentItems": [{ "type": "inputText", "text": call.arguments.to_string() }],
                })),
                "picture" => Ok(json!({
                    "success": true,
                    "contentItems": [
                        { "type": "inputText", "text": "Here:" },
                        { "type": "inputImage", "imageUrl": "data:image/png;base64,iVBORw0KGgo=" },
                        { "type": "inputImage", "imageUrl": "https://example.test/not-inline.png" },
                    ],
                })),
                "refuse" => Ok(json!({ "success": false, "contentItems": [{ "type": "inputText", "text": "Not allowed." }] })),
                tool => Err(format!("The {tool} tool broke.")),
            }
        })
    })
}

/// Ports, tokens (in order of first sight) and uuids, as the recorder writes them.
struct Normalizer {
    port: Regex,
    token: Regex,
    uuid: Regex,
    tokens: Vec<String>,
}

impl Normalizer {
    fn new() -> Self {
        Self {
            port: Regex::new(r"http://127\.0\.0\.1:\d+/").expect("regex"),
            token: Regex::new(r"Bearer ([A-Za-z0-9_-]{43})").expect("regex"),
            uuid: Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").expect("regex"),
            tokens: Vec::new(),
        }
    }

    fn normalize(&mut self, value: &Value) -> Value {
        let text = value.to_string();
        let text = self.port.replace_all(&text, "http://127.0.0.1:<port>/").into_owned();
        let mut out = String::new();
        let mut last = 0;
        for found in self.token.captures_iter(&text) {
            let (whole, token) = (found.get(0).expect("match"), found[1].to_string());
            if !self.tokens.contains(&token) {
                self.tokens.push(token.clone());
            }
            let index = self.tokens.iter().position(|known| *known == token).unwrap_or_default() + 1;
            out.push_str(&text[last..whole.start()]);
            out.push_str(&format!("Bearer <token:{index}>"));
            last = whole.end();
        }
        out.push_str(&text[last..]);
        let text = self.uuid.replace_all(&out, "<uuid>").into_owned();
        serde_json::from_str(&text).expect("normalized JSON")
    }
}

struct Answer {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// One HTTP/1.1 request (`Connection: close`), the whole answer read back.
async fn send(url: &str, method: &str, headers: &[(String, String)], body: Option<&str>) -> Answer {
    let address = url.trim_start_matches("http://").split('/').next().expect("an address").to_string();
    let mut stream = tokio::net::TcpStream::connect(&address).await.expect("the bridge listens");
    let mut request = format!("{method} /mcp HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
    } else {
        request.push_str("\r\n");
    }
    stream.write_all(request.as_bytes()).await.expect("the request is sent");
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut raw))
        .await
        .expect("the bridge answers within 10 s")
        .expect("the answer is read");
    let split = raw.windows(4).position(|window| window == b"\r\n\r\n").expect("an HTTP head");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|line| line.split(' ').nth(1)).and_then(|code| code.parse().ok()).expect("a status");
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let mut rest = raw[split + 4..].to_vec();
    if headers.get("transfer-encoding").is_some_and(|value| value.contains("chunked")) {
        let mut body = Vec::new();
        loop {
            let line_end = rest.windows(2).position(|window| window == b"\r\n").expect("a chunk size");
            let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..line_end]).trim(), 16).expect("a hex size");
            if size == 0 {
                break;
            }
            body.extend_from_slice(&rest[line_end + 2..line_end + 2 + size]);
            rest = rest[line_end + 2 + size + 2..].to_vec();
        }
        rest = body;
    }
    Answer { status, headers, body: rest }
}

/// The recorder's view of an answer: an SSE stream as its messages, JSON as itself, else the text.
fn outcome(answer: &Answer) -> Value {
    let content_type = answer.headers.get("content-type").cloned();
    let text = String::from_utf8_lossy(&answer.body).into_owned();
    let body = if content_type.as_deref().is_some_and(|kind| kind.starts_with("text/event-stream")) {
        Value::Array(
            text.split("\n\n")
                .filter(|chunk| !chunk.trim().is_empty())
                .map(|chunk| {
                    let lines: Vec<&str> = chunk.split('\n').collect();
                    let event = lines.iter().find_map(|line| line.strip_prefix("event: ")).map(str::to_string);
                    let data: Vec<&str> = lines.iter().filter_map(|line| line.strip_prefix("data: ")).collect();
                    let data = if data.is_empty() { Value::Null } else { serde_json::from_str(&data.join("\n")).expect("SSE data") };
                    json!({ "event": event, "data": data })
                })
                .collect(),
        )
    } else if content_type.as_deref().is_some_and(|kind| kind.contains("json")) && !text.is_empty() {
        serde_json::from_str(&text).expect("a JSON body")
    } else {
        json!(text)
    };
    json!({
        "status": answer.status,
        "contentType": content_type,
        "allow": answer.headers.get("allow"),
        "answer": body,
    })
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_millis() as i64).unwrap_or_default()
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

async fn replay(scenario: &Value) -> Vec<String> {
    let name = str_of(scenario, "name");
    let bridge = McpBridge::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut sessions: HashMap<String, BridgeSession> = HashMap::new();
    let mut first_servers: HashMap<String, Vec<Value>> = HashMap::new();
    let mut created = Vec::new();
    for spec in scenario["sessions"].as_array().expect("sessions") {
        let turn = spec.get("turn").and_then(Value::as_str).map(str::to_string);
        let active: ActiveTurn = Arc::new(move || turn.clone());
        let namespaces = spec["namespaces"].as_array().expect("namespaces").iter().filter_map(ToolNamespace::from_value).collect();
        let session = bridge
            .create_session(str_of(spec, "thread"), namespaces, active, caller(Arc::clone(&calls)), spec.get("directory").and_then(Value::as_str))
            .await
            .expect("the session starts");
        let key = str_of(spec, "name").to_string();
        first_servers.insert(key.clone(), session.servers());
        created.push(json!({ "session": key, "servers": session.servers() }));
        sessions.insert(key, session);
    }
    let mut normalizer = Normalizer::new();
    let mut differences = Vec::new();
    let created = normalizer.normalize(&Value::Array(created));
    if created != scenario["created"] {
        differences.push(format!("{name} / created\n  expected: {}\n  actual:   {created}", scenario["created"]));
    }
    for (index, step) in scenario["steps"].as_array().expect("steps").iter().enumerate() {
        lock(&calls).clear();
        let session = &sessions[str_of(step, "session")];
        let op = str_of(step, "op");
        let mut actual = Map::new();
        let keys: &[&str] = if op == "http" { &["status", "contentType", "allow", "answer", "calls"] } else { &["result", "calls"] };
        if op == "http" {
            let auth = step.get("auth").and_then(Value::as_str).unwrap_or("token");
            let servers = if auth == "first" { first_servers[str_of(step, "session")].clone() } else { session.servers() };
            let server = &servers[0];
            let mut headers: Vec<(String, String)> = step
                .get("headers")
                .and_then(Value::as_object)
                .map(|headers| headers.iter().map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_string())).collect())
                .unwrap_or_default();
            match auth {
                "none" => {}
                "wrong" => headers.push(("authorization".into(), format!("Bearer {}", "x".repeat(43)))),
                _ => headers.push(("authorization".into(), str_of(&server["headers"][0], "value").to_string())),
            }
            let method = step.get("method").and_then(Value::as_str).unwrap_or("POST");
            let body = if method == "GET" { None } else { step.get("body").and_then(Value::as_str) };
            let answer = send(str_of(server, "url"), method, &headers, body).await;
            if let Some(fields) = outcome(&answer).as_object() {
                actual.extend(fields.clone());
            }
        } else {
            let args = step.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
            let number = |at: usize| match args.get(at) {
                Some(Value::String(word)) if word == "now" => now_ms() - 1,
                Some(value) => value.as_i64().unwrap_or_default(),
                None => 0,
            };
            let result = match op {
                "reached" => json!(session.reached()),
                "listedWithin" => json!(session.listed_within(number(0), number(1))),
                "dropped" => json!(session.dropped(number(0), number(1))),
                "renew" => Value::Array(session.renew()),
                "close" => {
                    session.close();
                    Value::Null
                }
                "setThreadId" => {
                    session.set_thread_id(args.first().and_then(Value::as_str).unwrap_or_default());
                    Value::Null
                }
                other => panic!("an unknown step: {other}"),
            };
            actual.insert("result".into(), result);
        }
        actual.insert("calls".into(), Value::Array(lock(&calls).clone()));
        let actual = normalizer.normalize(&Value::Object(actual));
        for key in keys {
            if actual[key] != step[key] {
                differences.push(format!(
                    "{name} / step {index} {}: {key}\n  expected: {}\n  actual:   {}",
                    str_of(step, "note"),
                    step[key],
                    actual[key]
                ));
            }
        }
    }
    bridge.close().await;
    differences
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bridge_answers_like_the_electron_app() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("the fixture");
    let mut differences = Vec::new();
    let mut steps = 0;
    for scenario in fixture["scenarios"].as_array().expect("scenarios") {
        steps += scenario["steps"].as_array().map_or(0, Vec::len);
        differences.extend(replay(scenario).await);
    }
    assert!(steps >= 40, "the fixture has its steps");
    assert!(differences.is_empty(), "{} differences:\n{}", differences.len(), differences.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_call_stops_waiting_and_a_closed_bridge_listens_again() {
    let bridge = McpBridge::new();
    let (started, mut started_rx) = tokio::sync::mpsc::unbounded_channel::<CallSignal>();
    let call: ToolCaller = Arc::new(move |_call, signal: CallSignal, _detach, _subagent| {
        let started = started.clone();
        Box::pin(async move {
            let _ = started.send(signal.clone());
            signal.aborted().await;
            Err("stopped".to_string())
        })
    });
    let namespace = ToolNamespace { name: "codebot".into(), description: None, tools: vec![json!({ "type": "function", "name": "wait", "inputSchema": { "type": "object" } })] };
    let session = bridge.create_session("thread-1", vec![namespace], Arc::new(|| Some("turn-1".into())), call, None).await.expect("a session");
    let server = session.servers()[0].clone();
    let url = str_of(&server, "url").to_string();
    let headers = vec![
        ("accept".to_string(), "application/json, text/event-stream".to_string()),
        ("content-type".to_string(), "application/json".to_string()),
        ("authorization".to_string(), str_of(&server["headers"][0], "value").to_string()),
    ];
    let waiting = {
        let (url, headers) = (url.clone(), headers.clone());
        tokio::spawn(async move {
            let body = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "wait", "arguments": {} } }).to_string();
            outcome(&send(&url, "POST", &headers, Some(&body)).await)
        })
    };
    let signal = tokio::time::timeout(Duration::from_secs(10), started_rx.recv()).await.expect("the call starts").expect("a signal");
    assert!(!signal.is_aborted());
    let cancel = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 7 } }).to_string();
    let answer = outcome(&send(&url, "POST", &headers, Some(&cancel)).await);
    assert_eq!(answer["status"], json!(202));
    assert!(signal.is_aborted() && signal.provider_stopped_waiting(), "the agent stopped waiting");
    let answer = tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("the call ends").expect("the request task");
    assert_eq!(answer["answer"][0]["data"]["error"]["message"], json!("stopped"));

    bridge.close().await;
    let again = bridge
        .create_session("thread-2", Vec::new(), Arc::new(|| None), Arc::new(|_, _, _, _| Box::pin(async { Ok(json!({})) })), None)
        .await;
    assert!(again.is_ok(), "a closed bridge listens again for a new session");
}
