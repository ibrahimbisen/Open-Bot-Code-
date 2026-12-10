//! The local mock HTTP server of `tests/ts/record-server.ts`, for the Rust side of the same cases (VOICE-B): raw
//! HTTP/1.1 on 127.0.0.1, one request per connection, the answers of the fixture, and the requests recorded the same
//! way (method, path, the headers that matter, the body as JSON, form parts or text).
#![allow(dead_code)]
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const HEADERS: [&str; 4] = ["authorization", "accept", "content-type", "xi-api-key"];

pub struct Mock {
    pub origin: String,
    pub requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    held: Arc<Mutex<Vec<TcpStream>>>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.origin.trim_start_matches("http://"));
        self.held.lock().unwrap().clear();
    }
}

/// An origin where nothing listens.
pub fn closed_origin() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

/// Serves `routes` (`{"METHOD /path": { status, headers: [[name, value]], body | base64, hang }}`).
pub fn start(routes: &Value) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let requests: Arc<Mutex<Vec<Value>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let held: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
    let (routes, log, stopped, keep) = (routes.clone(), Arc::clone(&requests), Arc::clone(&stop), Arc::clone(&held));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok(stream) = stream else { continue };
            let (routes, log, keep) = (routes.clone(), Arc::clone(&log), Arc::clone(&keep));
            std::thread::spawn(move || serve(stream, &routes, &log, &keep));
        }
    });
    Mock { origin, requests, stop, held }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

fn serve(mut stream: TcpStream, routes: &Value, log: &Mutex<Vec<Value>>, held: &Mutex<Vec<TcpStream>>) {
    let mut received = Vec::new();
    let mut chunk = [0u8; 65_536];
    let (head_end, headers, method, path) = loop {
        let Ok(read) = stream.read(&mut chunk) else { return };
        if read == 0 {
            return;
        }
        received.extend_from_slice(&chunk[..read]);
        if let Some(end) = find(&received, b"\r\n\r\n") {
            let head = latin1(&received[..end]);
            let mut lines = head.split("\r\n");
            let first: Vec<String> = lines.next().unwrap_or_default().split(' ').map(str::to_owned).collect();
            let mut headers: Vec<(String, String)> = Vec::new();
            for line in lines {
                let colon = line.find(':').unwrap_or(line.len());
                let name = line[..colon].trim().to_lowercase();
                let value = line.get(colon + 1..).unwrap_or_default().trim().to_owned();
                headers.retain(|(known, _)| *known != name);
                headers.push((name, value));
            }
            break (end, headers, first.first().cloned().unwrap_or_default(), first.get(1).cloned().unwrap_or_default());
        }
    };
    let header = |name: &str| headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
    let length: usize = header("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    while received.len() < head_end + 4 + length {
        let Ok(read) = stream.read(&mut chunk) else { return };
        if read == 0 {
            break;
        }
        received.extend_from_slice(&chunk[..read]);
    }
    let body = &received[(head_end + 4).min(received.len())..(head_end + 4 + length).min(received.len())];
    let content_type = header("content-type").unwrap_or_default();
    let boundary = regex::Regex::new("boundary=.+$").expect("regex");
    let mut shown = Map::new();
    for name in HEADERS {
        if let Some(value) = header(name) {
            let value = if name == "content-type" {
                boundary.replace(&value, "boundary=<boundary>").into_owned()
            } else {
                value
            };
            shown.insert(name.to_owned(), json!(value));
        }
    }
    log.lock().unwrap().push(json!({
        "method": method,
        "path": path,
        "headers": shown,
        "body": shown_body(&content_type, body),
    }));
    let route = format!("{method} {}", path.split('?').next().unwrap_or_default());
    let missing = json!({ "status": 404, "body": "no route" });
    let answer = routes.get(&route).unwrap_or(&missing);
    if answer["hang"] == true {
        held.lock().unwrap().push(stream);
        return;
    }
    let payload = match (answer["base64"].as_str(), answer["body"].as_str()) {
        (Some(data), _) => STANDARD.decode(data).expect("base64 body"),
        (None, Some(text)) => text.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    let mut lines = vec![format!("HTTP/1.1 {} X", answer["status"].as_u64().unwrap_or(200))];
    let given: Vec<(String, String)> = answer["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| (pair[0].as_str().unwrap().to_owned(), pair[1].as_str().unwrap().to_owned()))
        .collect();
    for (name, value) in &given {
        lines.push(format!("{name}: {value}"));
    }
    if !given.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-length")) {
        lines.push(format!("Content-Length: {}", payload.len()));
    }
    lines.push("Connection: close".to_owned());
    let mut response = format!("{}\r\n\r\n", lines.join("\r\n")).into_bytes();
    response.extend_from_slice(&payload);
    let _ = stream.write_all(&response);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
}

/// `shownBody(contentType, body)` of the recorder.
fn shown_body(content_type: &str, body: &[u8]) -> Value {
    if body.is_empty() {
        return Value::Null;
    }
    let boundary = regex::Regex::new("boundary=(.+)$").expect("regex");
    if let Some(found) = boundary.captures(content_type) {
        let text = latin1(body);
        let delimiter = format!("--{}", &found[1]);
        let chunks: Vec<&str> = text.split(delimiter.as_str()).collect();
        let disposition = regex::Regex::new(r#"name="([^"]*)"(?:; filename="([^"]*)")?"#).expect("regex");
        let kind = regex::Regex::new("(?i)Content-Type: (.+)").expect("regex");
        let mut parts = Vec::new();
        for chunk in &chunks[1..chunks.len().saturating_sub(1)] {
            let chunk = chunk.get(2..).unwrap_or_default();
            let mut pieces = chunk.split("\r\n\r\n");
            let head = pieces.next().unwrap_or_default();
            let rest = pieces.collect::<Vec<_>>().join("\r\n\r\n");
            let data: Vec<u8> = rest.chars().take(rest.chars().count().saturating_sub(2)).map(|c| c as u8).collect();
            let named = disposition.captures(head);
            let content = kind.captures(head).map(|found| found[1].to_owned());
            parts.push(json!({
                "name": named.as_ref().and_then(|found| found.get(1)).map(|m| m.as_str()),
                "filename": named.as_ref().and_then(|found| found.get(2)).map(|m| m.as_str()),
                "contentType": content,
                "data": if content.is_some() {
                    json!({ "$base64": STANDARD.encode(&data) })
                } else {
                    json!(String::from_utf8_lossy(&data))
                },
            }));
        }
        return json!({ "$form": parts });
    }
    let text = String::from_utf8_lossy(body).into_owned();
    match serde_json::from_str::<Value>(&text) {
        Ok(parsed) => json!({ "$json": parsed }),
        Err(_) => json!(text),
    }
}

/// The fixture's view of a value: the mock origin as `http://{host}`, its host as `{host}`.
pub fn placeholders(value: &Value, origin: &str) -> Value {
    let host = origin.trim_start_matches("http://");
    let text = value.to_string().replace(origin, "http://{host}").replace(host, "{host}");
    serde_json::from_str(&text).expect("json")
}

/// The case's value with the real origin.
pub fn fill(value: &Value, origin: &str) -> Value {
    serde_json::from_str(&value.to_string().replace("http://{host}", origin)).expect("json")
}
