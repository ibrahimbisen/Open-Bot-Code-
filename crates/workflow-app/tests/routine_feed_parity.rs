//! Replays the routine feed fixtures of the Electron app (`src/main/rust-bridge/routine-feed-parity.test.ts`):
//! the iCalendar text of fixed calendars, the feed documents of an agent service double, and the feed server behind
//! its channels (answers, errors, the feed file, raw HTTP exchanges). Ports and tokens are named as the recorder names
//! them (first seen, first named).
#![cfg(unix)]

use codebot_workflow_app::fail::{Failure, Outcome};
use codebot_workflow_app::routine_feed::calendar::{DocumentFailure, FeedSource, feed_document};
use codebot_workflow_app::routine_feed::ics::{FeedText, routine_feed_ics};
use codebot_workflow_app::routine_feed::server::{FeedCipher, FeedDocument, RoutineFeedServer, node_base64};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SEALED: &str = "sealed:";
const FIXED_TOKEN: &str = "fixed_Token-0123456789";

fn fixtures() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/routine_feed/fixtures.json"))
        .expect("the fixtures (CODEBOT_WRITE_ROUTINE_FEED_FIXTURES=1 vitest run src/main/rust-bridge/routine-feed-parity.test.ts)");
    serde_json::from_str(&text).expect("the fixtures are JSON")
}

fn millis(iso: &str) -> i64 {
    codebot_db::schema::parse_iso_millis(iso).expect("an ISO time")
}

#[test]
fn the_ics_text_is_the_electron_text() {
    let fixtures = fixtures();
    for case in fixtures["ics"].as_array().expect("ics cases") {
        let descriptions = &case["descriptions"];
        let describe = |routine_id: &str| descriptions[routine_id].as_str().unwrap_or_default().to_owned();
        let text = FeedText { calendar_name: case["calendarName"].as_str().unwrap().to_owned(), description: &describe };
        let made = routine_feed_ics(&case["calendar"], &text, millis(case["now"].as_str().unwrap()));
        assert_eq!(made, case["ics"].as_str().unwrap(), "ics of {}", case["calendarName"]);
    }
}

struct Source(Value);

impl FeedSource for Source {
    fn agents(&self) -> Outcome<Vec<Value>> {
        Ok(self.0["agents"].as_array().cloned().unwrap_or_default())
    }
    fn open_channel_ids(&self) -> Outcome<Vec<String>> {
        Ok(self.0["channels"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|channel| channel["archived"] != true)
            .map(|channel| channel["id"].as_str().unwrap().to_owned())
            .collect())
    }
    fn channel_name(&self, channel_id: &str) -> Outcome<String> {
        let channel = self.0["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|channel| channel["id"] == channel_id)
            .ok_or_else(|| Failure::text("Channel not found."))?;
        let title = channel["title"].as_str().unwrap().trim();
        Ok(if title.is_empty() { channel["name"].as_str().unwrap().to_owned() } else { title.to_owned() })
    }
    fn agent_routines(&self, agent_id: &str) -> Outcome<Vec<Value>> {
        Ok(self.0["agentRoutines"][agent_id].as_array().cloned().unwrap_or_default())
    }
    fn channel_routines(&self, channel_id: &str) -> Outcome<Vec<Value>> {
        Ok(self.0["channelRoutines"][channel_id].as_array().cloned().unwrap_or_default())
    }
}

#[test]
fn the_feed_documents_are_the_electron_documents() {
    let fixtures = fixtures();
    let source = Source(fixtures["source"].clone());
    for case in fixtures["documents"].as_array().expect("document cases") {
        let agent_id = case["agentId"].as_str();
        let made = feed_document(&source, agent_id, millis(case["now"].as_str().unwrap()));
        match made {
            Ok(document) => {
                let expected = case["document"].as_str().unwrap_or_else(|| panic!("a failure for {case}"));
                if document != expected {
                    let made: Vec<&str> = document.split("\r\n").collect();
                    let wanted: Vec<&str> = expected.split("\r\n").collect();
                    let first = made.iter().zip(&wanted).position(|(left, right)| left != right);
                    panic!(
                        "the document at {} for {:?} differs at line {first:?}: {:?} / {:?} ({} / {} lines)",
                        case["now"],
                        agent_id,
                        first.map(|line| made[line]),
                        first.map(|line| wanted[line]),
                        made.len(),
                        wanted.len()
                    );
                }
            }
            Err(DocumentFailure::AgentNotFound) => assert_eq!(case["failure"], "RoutineFeedAgentNotFound", "{case}"),
            Err(DocumentFailure::Failed(failure)) => panic!("the document failed: {failure:?} for {case}"),
        }
    }
}

struct TestCipher;

impl FeedCipher for TestCipher {
    fn encrypt(&self, plain: &str) -> Outcome<Vec<u8>> {
        Ok(format!("{SEALED}{plain}").into_bytes())
    }
    fn decrypt(&self, sealed: &[u8]) -> Outcome<String> {
        let text = String::from_utf8_lossy(sealed);
        text.strip_prefix(SEALED).map(str::to_owned).ok_or_else(|| Failure::text("The test cipher cannot read this value."))
    }
}

fn test_document(asked: Arc<Mutex<Vec<Value>>>) -> FeedDocument {
    Arc::new(move |agent_id: Option<String>| {
        asked.lock().unwrap().push(agent_id.clone().map_or(Value::Null, Value::String));
        match agent_id.as_deref() {
            None => Ok("BEGIN:VCALENDAR\r\nALL\r\nEND:VCALENDAR\r\n".to_owned()),
            Some("a1") => Ok("BEGIN:VCALENDAR\r\nAGENT:Ännä 🙂\r\nEND:VCALENDAR\r\n".to_owned()),
            Some("boom") => Err(DocumentFailure::Failed(Failure::text("The document failed."))),
            Some(_) => Err(DocumentFailure::AgentNotFound),
        }
    })
}

fn parse_response(raw: &[u8]) -> Value {
    let Some(split) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
        return json!({ "incomplete": String::from_utf8_lossy(raw) });
    };
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').unwrap();
        headers.entry(name.trim().to_lowercase()).or_insert_with(|| value.trim().to_owned());
    }
    let mut body = raw[split + 4..].to_vec();
    if headers.get("transfer-encoding").map(String::as_str) == Some("chunked") {
        let mut parts = Vec::new();
        let mut rest = body.as_slice();
        loop {
            let end = rest.windows(2).position(|window| window == b"\r\n").unwrap();
            let size = usize::from_str_radix(std::str::from_utf8(&rest[..end]).unwrap(), 16).unwrap();
            if size == 0 {
                break;
            }
            parts.extend_from_slice(&rest[end + 2..end + 2 + size]);
            rest = &rest[end + 2 + size + 2..];
        }
        body = parts;
    }
    let mut out = json!({
        "status": status,
        "contentType": headers.get("content-type"),
        "cacheControl": headers.get("cache-control"),
        "body": String::from_utf8_lossy(&body),
    });
    if status == 200 {
        out["contentLength"] = json!(headers.get("content-length"));
    }
    out
}

async fn exchange(port: u16, raw: &str) -> Value {
    let mut stream = match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return json!({ "refused": true }),
        Err(error) => panic!("no connection: {error}"),
    };
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let read = tokio::time::timeout(std::time::Duration::from_secs(10), stream.read_to_end(&mut answer)).await;
    read.expect("the feed answers in time").ok();
    parse_response(&answer)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Replay {
    root: PathBuf,
    path: PathBuf,
    server: Arc<RoutineFeedServer>,
    asked: Arc<Mutex<Vec<Value>>>,
    ports: Vec<(u16, String)>,
    tokens: Vec<(String, String)>,
}

impl Replay {
    fn port_label(&mut self, port: u16) -> String {
        if let Some((_, label)) = self.ports.iter().find(|(known, _)| *known == port) {
            return label.clone();
        }
        let label = format!("P{}", self.ports.len() + 1);
        self.ports.push((port, label.clone()));
        label
    }

    fn token_label(&mut self, token: &str) -> String {
        if let Some((_, label)) = self.tokens.iter().find(|(known, _)| known == token) {
            return label.clone();
        }
        let plain = token.len() == 43 && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        let label = if plain { format!("T{}", self.tokens.len()) } else { format!("bad:{token}") };
        self.tokens.push((token.to_owned(), label.clone()));
        label
    }

    fn port_of(&self, label: &str) -> u16 {
        self.ports.iter().find(|(_, known)| known == label).map(|(port, _)| *port).expect("a named port")
    }

    fn token_of(&self, label: &str) -> String {
        self.tokens.iter().find(|(_, known)| known == label).map(|(token, _)| token.clone()).expect("a named token")
    }

    fn status(&mut self, value: &Value) -> Value {
        let Some(url) = value["url"].as_str() else { return json!({ "url": null }) };
        let rest = url.strip_prefix("http://127.0.0.1:").expect("a feed URL");
        let (port, rest) = rest.split_once("/routines/").expect("a feed path");
        let token = rest.strip_suffix(".ics").expect("an .ics address");
        let port = self.port_label(port.parse().unwrap());
        let token = self.token_label(token);
        json!({ "url": { "port": port, "token": token } })
    }

    fn file(&mut self) -> Value {
        let Ok(text) = std::fs::read_to_string(&self.path) else { return Value::Null };
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else { return json!({ "text": self.labelled(&text) }) };
        // JavaScript numbers: `1.0 === 1`.
        if parsed["version"].as_f64() != Some(1.0) || !parsed["token"].is_string() || !parsed["port"].is_number() {
            return json!({ "text": self.labelled(&text) });
        }
        let sealed = node_base64(parsed["token"].as_str().unwrap());
        let Ok(token) = TestCipher.decrypt(&sealed) else { return json!({ "text": self.labelled(&text) }) };
        let standard = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(&sealed) == parsed["token"].as_str().unwrap()
        };
        let keys: Vec<&String> = parsed.as_object().unwrap().keys().collect();
        json!({
            "keys": keys,
            "version": 1,
            "token": self.token_label(&token),
            "sealedIsStandardBase64": standard,
            "port": self.port_label(parsed["port"].as_f64().unwrap() as u16),
            "newline": text.ends_with("}\n"),
        })
    }

    fn rooted(&self, text: &str) -> String {
        let text = text.replace(&self.root.display().to_string(), "<root>");
        regex::Regex::new(r"\.[0-9a-f-]{36}\.tmp").unwrap().replace_all(&text, ".<uuid>.tmp").into_owned()
    }

    fn open(&mut self, path: &str) {
        self.path = PathBuf::from(path.replace("<root>", &self.root.display().to_string()));
        self.server = RoutineFeedServer::new(self.path.clone(), Arc::new(TestCipher), test_document(Arc::clone(&self.asked)));
    }

    async fn call(&mut self, channel: &str) -> Value {
        let answer = match channel {
            "routine-feed:get" => Ok(self.server.status().await),
            "routine-feed:create" => self.server.create().await,
            "routine-feed:remove" => self.server.remove().await,
            other => panic!("unknown channel {other}"),
        };
        match answer {
            Ok(result) => {
                let result = self.status(&result);
                json!({ "kind": "call", "channel": channel, "result": result, "file": self.file() })
            }
            Err(failure) => {
                let status = self.server.status().await;
                let status = self.status(&status);
                json!({
                    "kind": "call",
                    "channel": channel,
                    "error": { "message": self.rooted(&failure.message), "reference": failure.reference },
                    "status": status,
                    "file": self.file(),
                })
            }
        }
    }

    /// The recorder's `labelled`: a known port after `"port":` is its label.
    fn labelled(&self, text: &str) -> String {
        regex::Regex::new(r#""port":(\s*)(\d+)"#)
            .unwrap()
            .replace_all(text, |captures: &regex::Captures| {
                let label = captures[2]
                    .parse::<u16>()
                    .ok()
                    .and_then(|port| self.ports.iter().find(|(known, _)| *known == port).map(|(_, label)| label));
                match label {
                    Some(label) => format!("\"port\":{}\"<{label}>\"", &captures[1]),
                    None => captures[0].to_owned(),
                }
            })
            .into_owned()
    }

    fn unlabelled(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (port, label) in &self.ports {
            out = out.replace(&format!("\"<{label}>\""), &port.to_string());
        }
        out
    }

    async fn http(&mut self, step: &Value, requests: &[Value]) -> Value {
        let port = self.port_of(step["port"].as_str().unwrap());
        let token = self.token_of(step["token"].as_str().unwrap());
        let names: Vec<&str> = step["names"].as_array().unwrap().iter().map(|name| name.as_str().unwrap()).collect();
        let mut exchanges = Vec::new();
        for request in requests {
            let name = request["name"].as_str().unwrap();
            if !names.contains(&name) {
                continue;
            }
            self.asked.lock().unwrap().clear();
            let raw = request["raw"].as_str().unwrap().replace("{port}", &port.to_string()).replace("{token}", &token);
            let response = exchange(port, &raw).await;
            let asked = self.asked.lock().unwrap().clone();
            exchanges.push(json!({ "name": name, "response": response, "asked": asked }));
        }
        json!({
            "kind": "http",
            "port": self.port_label(port),
            "token": self.token_label(&token),
            "names": names,
            "exchanges": exchanges,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_feed_server_answers_as_electron() {
    let fixtures = fixtures();
    let server_fixture = &fixtures["server"];
    let requests = server_fixture["requests"].as_array().unwrap().clone();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let free = free_port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let placeholder = root.join("unused");
    let mut replay = Replay {
        root: root.clone(),
        path: placeholder.clone(),
        server: RoutineFeedServer::new(placeholder, Arc::new(TestCipher), test_document(Arc::clone(&asked))),
        asked,
        ports: vec![(free, "free".to_owned()), (taken_port, "taken".to_owned())],
        tokens: vec![(FIXED_TOKEN.to_owned(), "fixed".to_owned())],
    };
    let mut checked = 0;
    for step in server_fixture["steps"].as_array().unwrap() {
        let made = match step["kind"].as_str().unwrap() {
            "open" => {
                let path = step["path"].as_str().unwrap();
                // The recorder makes `<root>/blocked` a file before it opens a feed inside it.
                if path.starts_with("<root>/blocked/") {
                    std::fs::write(root.join("blocked"), "not a folder").unwrap();
                }
                replay.open(path);
                step.clone()
            }
            "start" => {
                replay.server.start().await;
                let status = replay.server.status().await;
                let status = replay.status(&status);
                json!({ "kind": "start", "status": status, "file": replay.file() })
            }
            "stop" => {
                replay.server.stop().await;
                let status = replay.server.status().await;
                json!({ "kind": "stop", "status": replay.status(&status) })
            }
            "call" => replay.call(step["channel"].as_str().unwrap()).await,
            "store" => {
                let text = replay.unlabelled(step["text"].as_str().unwrap());
                std::fs::create_dir_all(replay.path.parent().unwrap()).unwrap();
                std::fs::write(&replay.path, text).unwrap();
                step.clone()
            }
            "block" => {
                std::fs::remove_file(&replay.path).unwrap();
                std::fs::create_dir_all(replay.path.join("inside")).unwrap();
                step.clone()
            }
            "http" => replay.http(step, &requests).await,
            other => panic!("unknown step {other}"),
        };
        assert_eq!(&made, step, "step {checked}");
        checked += 1;
    }
    replay.server.stop().await;
    drop(taken);
    assert!(checked > 30, "only {checked} steps");
}
