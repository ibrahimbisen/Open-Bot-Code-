use codebot_connectors::cipher::SecretCipher;
use codebot_connectors::error::ConnError;
use codebot_connectors::events::Events;
use codebot_connectors::ipc::string_payload;
use codebot_connectors::vault::inputs::{decode_save_input, decode_secret_request};
use codebot_connectors::vault::service::VaultService;
use codebot_connectors::vault::store::{VaultStore, lenient_base64};
use codebot_services::ServiceError;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct SwitchCipher(AtomicBool);

impl SecretCipher for SwitchCipher {
    fn can_persist(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn encrypt(&self, plain: &str) -> Result<Vec<u8>, ServiceError> {
        let mut bytes = plain.as_bytes().to_vec();
        bytes.reverse();
        Ok([b"enc:".to_vec(), bytes].concat())
    }
    fn decrypt(&self, sealed: &[u8]) -> Result<String, ServiceError> {
        let rest = sealed.strip_prefix(b"enc:").ok_or_else(|| ServiceError::failed("Cannot decrypt."))?;
        let mut bytes = rest.to_vec();
        bytes.reverse();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn substitute(value: &Value, ids: &[String]) -> Value {
    static PLACEHOLDER: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\$id(\d+)").unwrap());
    match value {
        Value::String(text) => Value::String(
            PLACEHOLDER
                .replace_all(text, |found: &regex::Captures| ids.get(found[1].parse::<usize>().unwrap()).cloned().unwrap_or_else(|| "missing-id".into()))
                .into_owned(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| substitute(item, ids)).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), substitute(item, ids))).collect()),
        other => other.clone(),
    }
}

fn normalize(value: &Value, ids: &mut Vec<String>) -> Value {
    static UUID: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}").unwrap());
    let text = serde_json::to_string(value).unwrap();
    let replaced = UUID.replace_all(&text, |found: &regex::Captures| {
        let id = found[0].to_owned();
        if !ids.contains(&id) {
            ids.push(id.clone());
        }
        format!("$id{}", ids.iter().position(|known| *known == id).unwrap())
    });
    serde_json::from_str(&replaced).unwrap()
}

fn answer(outcome: Result<Value, ConnError>) -> Map<String, Value> {
    let mut map = Map::new();
    match outcome {
        Ok(result) => {
            map.insert("result".into(), result);
        }
        Err(error) => {
            map.insert("error".into(), json!(error.message));
            map.insert("reference".into(), json!(error.reference));
        }
    }
    map
}

fn file_view(path: &Path, cipher: &SwitchCipher) -> Value {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Value::Null;
    };
    let envelope: Map<String, Value> = serde_json::from_str(&text).unwrap();
    let sealed = lenient_base64(envelope["record"].as_str().unwrap());
    json!({
        "keys": envelope.keys().cloned().collect::<Vec<_>>(),
        "version": envelope["version"],
        "endsWithNewline": text.ends_with("}\n"),
        "record": serde_json::from_str::<Value>(&cipher.decrypt(&sealed).unwrap()).unwrap(),
    })
}

async fn run_case(case: &Value) {
    let name = case["name"].as_str().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("codebot-vault-v1.json");
    if let Some(file) = case["file"].as_str() {
        std::fs::write(&path, file).unwrap();
    }
    let cipher = Arc::new(SwitchCipher(AtomicBool::new(case["persist"].as_bool().unwrap())));
    let events = Arc::new(Events::recording());
    let vault = VaultService::new(VaultStore::new(path.clone(), cipher.clone()), cipher.clone(), Arc::clone(&events));
    let mut ids: Vec<String> = Vec::new();
    let steps = case["steps"].as_array().unwrap();
    let expected = case["expected"].as_array().unwrap();
    assert_eq!(steps.len(), expected.len(), "{name}");
    for (index, (step, expected)) in steps.iter().zip(expected).enumerate() {
        events.take_sent();
        let input = substitute(step.get("input").unwrap_or(&Value::Null), &ids);
        let mut outcome = match step["op"].as_str().unwrap() {
            "load" => answer(Ok(json!(vault.load_async().await.name()))),
            "list" => answer(Ok(vault.reload().await)),
            "save" => answer(match decode_save_input(&input) {
                Ok(input) => vault.save(input).await,
                Err(error) => Err(error),
            }),
            "delete" => answer(match string_payload(&input, "id", 64) {
                Ok(id) => vault.delete(id).await,
                Err(error) => Err(error),
            }),
            "reveal" => answer(decode_secret_request(&input).and_then(|request| vault.reveal(&request)).map(Value::String)),
            "import" => answer(vault.import_csv(input.as_str().unwrap().to_owned()).await),
            "importBig" => {
                let rows = input["rows"].as_u64().unwrap();
                let notes = input["notes"].as_u64().unwrap() as usize;
                let mut lines = vec!["url,password,notes".to_owned()];
                for row in 0..rows {
                    lines.push(format!("site{row}.test,pw{row},{}", "n".repeat(notes)));
                }
                answer(vault.import_csv(format!("{}\n", lines.join("\n"))).await)
            }
            "reset" => answer(vault.reset().await),
            "codes" => answer(Ok(vault.codes_at(input.as_u64().unwrap()))),
            "persist" => {
                cipher.0.store(input.as_bool().unwrap(), Ordering::SeqCst);
                answer(Ok(Value::Null))
            }
            "write" => {
                std::fs::write(&path, input.as_str().unwrap()).unwrap();
                answer(Ok(Value::Null))
            }
            "file" => answer(Ok(file_view(&path, &cipher))),
            other => panic!("unknown step {other}"),
        };
        let sent: Vec<Value> = events.take_sent().into_iter().map(|(event, payload)| {
            assert_eq!(event, "vault:changed");
            payload
        }).collect();
        outcome.insert("events".into(), Value::Array(sent));
        let actual = normalize(&Value::Object(outcome), &mut ids);
        assert_eq!(&actual, expected, "{name}: step {index} {}", step["op"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_vault_matches_the_typescript_recording() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/vault.cases.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        run_case(case).await;
    }
}
