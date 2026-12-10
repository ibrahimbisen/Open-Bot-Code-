//! Replays `tests/fixtures/explorer-remote.json`, recorded from the Electron explorer handlers by
//! `tools/record-explorer-remote.test.ts`, against `codebot_workspace_app::explorer_remote`:
//! - every step: a scoped call for another server (`s1` has the `explorer-v1` capability, `s2` has not), its answer
//!   or error text, and the calls to the remote servers in order (capability checks, `POST` with the normalized
//!   input; the body is compared as text, so the key order is the TypeScript order too);
//! - the answer checks of the routes on generated values (valid samples and their variants).
use async_trait::async_trait;
use codebot_app_services::servers::TEXT_UNSAFE_DATA;
use codebot_app_services::{AppServices, RemoteRequestInit, RemoteServers, ServiceError};
use codebot_workspace_app::explorer_remote::{self, CHANNELS, CLIENT_UNSUPPORTED, SERVER_UNSUPPORTED};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};

fn fixture() -> Value {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/explorer-remote.json"));
    serde_json::from_str(&text.unwrap()).unwrap()
}

/// The recorder's markers: `{ "$repeat": text, "count": n }` and `{ "$fill": value, "count": n }`.
fn expand(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(expand).collect()),
        Value::Object(record) => {
            let count = record.get("count").and_then(Value::as_u64).map(|count| usize::try_from(count).unwrap());
            if let (Some(Value::String(text)), Some(count)) = (record.get("$repeat"), count) {
                return Value::String(text.repeat(count));
            }
            if let (Some(item), Some(count)) = (record.get("$fill"), count) {
                return Value::Array(vec![expand(item); count]);
            }
            Value::Object(record.iter().map(|(key, value)| (key.clone(), expand(value))).collect())
        }
        other => other.clone(),
    }
}

type Log = Arc<Mutex<Vec<Value>>>;

struct Servers {
    answers: Value,
    mode: Mutex<String>,
    log: Log,
}

#[async_trait]
impl RemoteServers for Servers {
    async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
        self.log.lock().unwrap().push(json!({ "capability": { "serverId": server_id, "capability": capability } }));
        server_id == "s1"
    }

    async fn request(&self, server_id: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
        let mut sent = Map::new();
        if let Some(method) = init.method {
            sent.insert("method".into(), Value::from(method));
        }
        if let Some(body) = init.body {
            sent.insert("body".into(), body);
        }
        self.log.lock().unwrap().push(json!({ "request": { "serverId": server_id, "path": path, "init": sent } }));
        Ok(match self.mode.lock().unwrap().as_str() {
            "good" => self.answers[path].clone(),
            "null" => Value::Null,
            _ => json!({ "bad": true }),
        })
    }
}

#[test]
fn the_texts_are_the_catalog_texts() {
    let fixture = fixture();
    assert_eq!(fixture["unsafe"], TEXT_UNSAFE_DATA);
    assert_eq!(fixture["texts"]["serverUnsupported"], SERVER_UNSUPPORTED);
    assert_eq!(fixture["texts"]["clientUnsupported"], CLIENT_UNSUPPORTED);
}

#[tokio::test]
async fn the_calls_for_other_servers_answer_as_electron() {
    let fixture = fixture();
    let log: Log = Arc::default();
    let servers = Arc::new(Servers { answers: fixture["answers"].clone(), mode: Mutex::default(), log: Arc::clone(&log) });
    let services = AppServices::not_ready();
    services.install_servers(Arc::clone(&servers) as Arc<dyn RemoteServers>);
    let steps = fixture["steps"].as_array().unwrap();
    let mut channels = std::collections::BTreeSet::new();
    for (number, step) in steps.iter().enumerate() {
        let channel = step["channel"].as_str().unwrap();
        channels.insert(channel.to_owned());
        *servers.mode.lock().unwrap() = step["mode"].as_str().unwrap().to_owned();
        log.lock().unwrap().clear();
        let params = match &step["params"] {
            Value::String(text) if text == "<undefined>" => Value::Null,
            other => expand(other),
        };
        let result = explorer_remote::call(&services, channel, &params).await;
        let context = || format!("step {number}: {channel} {}", serde_json::to_string(&step["params"]).unwrap());
        match (&result, step.get("answer"), step.get("error")) {
            (Ok(answer), Some(expected), None) => assert_eq!(answer, expected, "{}", context()),
            (Err(error), None, Some(expected)) => {
                assert_eq!(error.message, expected["message"].as_str().unwrap(), "{}", context());
                if error.message == TEXT_UNSAFE_DATA {
                    assert_eq!(error.reference.as_deref(), Some("code/protocol_error"), "{}", context());
                }
            }
            _ => panic!("{}: got {result:?}, recorded {step}", context()),
        }
        let effects = Value::Array(log.lock().unwrap().clone());
        assert_eq!(effects.to_string(), step["effects"].to_string(), "{}", context());
    }
    assert_eq!(channels.len(), CHANNELS.len());
    assert!(CHANNELS.iter().all(|channel| channels.contains(*channel)));
    assert!(steps.len() > 600, "{} steps", steps.len());
}

#[test]
fn the_answer_checks_follow_the_contract() {
    let fixture = fixture();
    let samples = fixture["decoders"].as_array().unwrap();
    let mut valid = 0;
    for (number, sample) in samples.iter().enumerate() {
        let name = sample["decoder"].as_str().unwrap();
        let guard = explorer_remote::guard_named(name).unwrap();
        let value = expand(&sample["value"]);
        let ok = sample["ok"].as_bool().unwrap();
        let shown = serde_json::to_string(&sample["value"]).unwrap();
        assert_eq!(guard(&value), ok, "sample {number}: {name} {}", &shown[..shown.len().min(300)]);
        if ok && name == "file" {
            let decoded = explorer_remote::decode_file(&value).unwrap();
            assert_eq!(decoded["url"], Value::Null);
            let keys: Vec<&String> = decoded.as_object().unwrap().keys().collect();
            assert_eq!(keys, value.as_object().unwrap().keys().collect::<Vec<_>>(), "the keys keep their order");
        }
        valid += usize::from(ok);
    }
    assert!(samples.len() > 500 && valid > 100, "{} samples, {valid} valid", samples.len());
}
