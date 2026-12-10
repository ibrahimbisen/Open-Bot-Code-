//! Replays the CRM fixtures that `src/main/rust-bridge/app-catalog-crm.test.ts` records from the TypeScript app: the
//! same channel calls on a new data folder, with the same clock, id sequence, cipher, remote server answers and Stripe
//! answers (a local HTTP server here, a fake `fetch` there) must give the same results, errors with their references,
//! `crm-changed` events, Stripe requests and files.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use codebot_app_catalog::crm::{self, Crm, CrmOptions};
use codebot_app_services::{AppServices, RemoteRequestInit, RemoteServers, ServiceError};
use codebot_db::endpoints::MainDb;
use codebot_services::FakeCipher;
use serde_json::{Map, Value, json};

const SETTINGS_FILE: &str = "codebot-crm-v1.json";
const KEY_FILE: &str = "crm-stripe-key.json";

type Answers = Arc<Mutex<HashMap<String, Value>>>;

/// The fake Stripe: answers `GET <path and query>` from the shared answers (404 `{}` without one) and logs each
/// request as the recorder does.
struct Stripe {
    base: String,
    answers: Answers,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Stripe {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let answers: Answers = Arc::default();
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let (served, log) = (Arc::clone(&answers), Arc::clone(&requests));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
                let mut headers: HashMap<String, String> = HashMap::new();
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':') {
                        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
                    }
                }
                let header = |name: &str| headers.get(name).cloned().unwrap_or_else(|| "null".to_owned());
                log.lock().unwrap().push(format!("GET {target} {} {}", header("authorization"), header("stripe-version")));
                let answer = served.lock().unwrap().get(&target).cloned();
                let (status, body) = match answer {
                    Some(answer) => {
                        let status = answer["status"].as_u64().unwrap_or(200);
                        let body = match &answer["body"] {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        (status, body)
                    }
                    None => (404, "{}".to_owned()),
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self { base, answers, requests }
    }
}

/// The remote server of the recorder (`crm-server`): it has the CRM and answers each route with a fixed value.
struct Remote;

#[async_trait]
impl RemoteServers for Remote {
    async fn supports_capability(&self, server_id: &str, _capability: &str) -> bool {
        server_id == "crm-server"
    }

    async fn request(&self, _server_id: &str, path: &str, _init: RemoteRequestInit) -> Result<Value, ServiceError> {
        Ok(match path {
            "/v1/crm/overview" => {
                json!({ "statuses": [], "tags": [], "privateFields": [], "agentIds": [], "proposals": [], "sources": [] })
            }
            "/v1/crm/settings" => json!({ "enabled": true }),
            "/v1/crm/set-settings" => json!({ "enabled": "yes" }),
            "/v1/crm/apply" => json!({ "ok": false, "conflict": "revision" }),
            "/v1/crm/customers" => json!({ "customers": [], "next": null }),
            "/v1/crm/payments" => json!({ "payments": [], "next": "" }),
            "/v1/crm/activity" => json!({ "activity": [], "next": null }),
            "/v1/crm/source-connect" => json!({ "ok": true, "id": null }),
            "/v1/crm/source-disconnect" => json!({ "ok": true }),
            "/v1/crm/source-sync" => json!({ "ok": true, "id": "x" }),
            _ => Value::Null,
        })
    }
}

/// JavaScript has one number type: an integral float is the same value as the integer.
fn normalize(value: &Value) -> Value {
    match value {
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() && float.fract() == 0.0 && float.abs() < 9_007_199_254_740_992.0 => {
                json!(float as i64)
            }
            _ => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        Value::Object(fields) => {
            Value::Object(fields.iter().map(|(key, field)| (key.clone(), normalize(field))).collect::<Map<_, _>>())
        }
        _ => value.clone(),
    }
}

fn file_text(folder: &Path, name: &str) -> Value {
    std::fs::read_to_string(folder.join(name)).map_or(Value::Null, Value::String)
}

async fn replay(path: &Path) {
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let name = fixture["name"].as_str().unwrap().to_owned();
    let folder = tempfile::tempdir().unwrap();
    let clock_ms = codebot_app_catalog::js::date_parse(fixture["clock"].as_str().unwrap()).unwrap();
    let next_id = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(AtomicUsize::new(0));
    let stripe = Stripe::start();
    let (counter, sent) = (Arc::clone(&next_id), Arc::clone(&events));
    let crm = Crm::new(CrmOptions {
        user_data: folder.path().to_path_buf(),
        db: Arc::new(MainDb::new(Some(folder.path().to_path_buf()))),
        cipher: Arc::new(FakeCipher { persist: true }),
        stripe_api_base: Some(stripe.base.clone()),
        clock: Arc::new(move || clock_ms),
        ids: Arc::new(move || format!("{:032x}", counter.fetch_add(1, Ordering::SeqCst) + 1)),
        changed: Arc::new(move || {
            sent.fetch_add(1, Ordering::SeqCst);
        }),
    });
    let services = AppServices::not_ready();
    services.install_servers(Arc::new(Remote));
    for (index, step) in fixture["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        if let Some(patch) = step["stripe"].as_object() {
            let mut answers = stripe.answers.lock().unwrap();
            for (target, answer) in patch {
                if answer.is_null() {
                    answers.remove(target);
                } else {
                    answers.insert(target.clone(), answer.clone());
                }
            }
        }
        let before = events.load(Ordering::SeqCst);
        let outcome = match crm::call(&crm, &services, method, step["params"].clone()).await {
            Ok(result) => json!({ "result": result }),
            Err(error) => json!({ "error": { "message": error.message, "reference": error.reference } }),
        };
        let wait = step["wait"].as_u64().unwrap_or(0) as usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while events.load(Ordering::SeqCst) < before + wait {
            assert!(std::time::Instant::now() < deadline, "{name} step {index} ({method}): no {wait} events");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(
            normalize(&outcome),
            normalize(&step["outcome"]),
            "{name} step {index} ({method} {}): the outcome differs",
            step["params"]
        );
        assert_eq!(
            events.load(Ordering::SeqCst) - before,
            step["events"].as_u64().unwrap() as usize,
            "{name} step {index} ({method}): the number of crm-changed events differs"
        );
    }
    crm.stop();
    let requests: Vec<Value> = stripe.requests.lock().unwrap().iter().cloned().map(Value::String).collect();
    assert_eq!(Value::Array(requests), fixture["requests"], "{name}: the Stripe requests differ");
    for file in [SETTINGS_FILE, KEY_FILE] {
        assert_eq!(file_text(folder.path(), file), fixture["files"][file], "{name}: {file} differs");
    }
}

fn fixtures() -> Vec<std::path::PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crm");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .collect();
    files.sort();
    files
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_crm_channels_answer_as_the_recorded_typescript_app() {
    let files = fixtures();
    assert_eq!(files.len(), 3, "the records, pages and stripe fixtures");
    for file in files {
        replay(&file).await;
    }
    // RP-017: a connected Stripe key is a known secret (`parseCrmSourceConnect` calls `registerSecretValue(key)`).
    let shown = codebot_runtime::redaction::redact_text("the key sk_test_secret was refused");
    assert!(!shown.contains("sk_test_secret"), "the Stripe key is not redacted: {shown}");
}
