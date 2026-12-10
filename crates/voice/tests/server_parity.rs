//! The voice server against the TypeScript code (VOICE-B): `tests/fixtures/ts-server.json` (`server`), recorded by
//! `tests/ts/record-server.ts` from `VoiceServerService` with a local mock server. Each case runs the same call on
//! the Rust service with the same mock answers; the answer or error, the requests the mock got, the `settings`
//! events, `get()`, `dictates()`, `speaks()` and the files must be the recorded ones.
mod server_mock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_voice::events::{self, Events};
use codebot_voice::prefs::{ApiKeyStore, VoiceServerPreferenceStore};
use codebot_voice::server::VoiceServerService;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-server.json")).expect("fixture")
}

fn sealed(key: &str) -> String {
    let mut bytes = b"enc:".to_vec();
    bytes.extend(key.bytes().rev());
    format!("{}\n", json!({ "version": 1, "key": STANDARD.encode(bytes) }))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime")
}

fn run_case(case: &Value) {
    let name = case["name"].as_str().expect("name");
    let mock = server_mock::start(&case["routes"]);
    let origin = if case["unreachable"] == true { server_mock::closed_origin() } else { mock.origin.clone() };
    let folder = tempfile::tempdir().expect("temp folder");
    let preferences_path = folder.path().join("voice-server.json");
    let key_path = folder.path().join("voice-server-key.json");
    if let Some(before) = case["before"].as_str() {
        std::fs::write(&preferences_path, before.replace("http://{host}", &origin)).expect("server file");
    }
    if let Some(key) = case["savedKey"].as_str() {
        std::fs::write(&key_path, sealed(key)).expect("key file");
    }
    let preferences = Arc::new(VoiceServerPreferenceStore::new(preferences_path.clone()));
    preferences.load().expect("load server");
    let key = Arc::new(ApiKeyStore::new(key_path.clone(), Arc::new(codebot_services::FakeCipher { persist: true })));
    key.load().expect("load key");
    let emitted: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&emitted);
    let service = VoiceServerService::new(
        preferences,
        key,
        Events::to(Arc::new(move |event: &str, payload: Value| {
            assert_eq!(event, events::SERVER_SETTINGS);
            sink.lock().unwrap().push(payload);
        })),
    );
    let call = server_mock::fill(&case["call"], &origin);
    let outcome = runtime().block_on(async {
        if let Some(input) = call.get("probe") {
            service.probe(input).await
        } else if let Some(input) = call.get("set") {
            service.set(input).await
        } else if let Some(transcribe) = call.get("transcribe") {
            let wav = STANDARD.decode(transcribe["audio"]["$bytes"].as_str().expect("recording")).expect("base64");
            service.transcribe(wav, transcribe["language"].as_str().expect("language")).await
        } else {
            service.speak(call["speak"].as_str().expect("speak")).await
        }
    });
    let answer = match outcome {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({ "error": error.message, "reference": error.reference }),
    };
    let read = |path: &std::path::Path| std::fs::read_to_string(path).ok();
    let actual = server_mock::placeholders(
        &json!({
            "answer": answer,
            "get": service.get(),
            "dictates": service.dictates(),
            "speaks": service.speaks(),
            "requests": *mock.requests.lock().unwrap(),
            "events": *emitted.lock().unwrap(),
            "files": { "server": read(&preferences_path), "key": read(&key_path) },
        }),
        &origin,
    );
    for field in ["answer", "get", "dictates", "speaks", "requests", "events", "files"] {
        assert_eq!(actual[field], case[field], "{name}: {field}");
    }
}

fn cases(filter: impl Fn(&str) -> bool) -> Vec<Value> {
    let all = fixture();
    let cases: Vec<Value> = all["server"]
        .as_array()
        .expect("server cases")
        .iter()
        .filter(|case| filter(case["name"].as_str().unwrap()))
        .cloned()
        .collect();
    assert!(!cases.is_empty());
    cases
}

#[test]
fn the_server_service_follows_typescript() {
    for case in cases(|name| name != "probe timeout") {
        run_case(&case);
    }
}

/// Waits for the 8 s probe limit, beside the other cases.
#[test]
fn a_silent_server_times_out_like_typescript() {
    for case in cases(|name| name == "probe timeout") {
        run_case(&case);
    }
}
