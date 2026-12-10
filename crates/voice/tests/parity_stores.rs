//! The preference files and the sealed keys against the TypeScript stores (`tests/ts/record-voice.ts`): what loads,
//! what is kept, and the exact file that a change writes.
use codebot_services::FakeCipher;
use codebot_voice::contract;
use codebot_voice::error::VoiceResult;
use codebot_voice::inputs;
use codebot_voice::prefs::{
    ApiKeyStore, SpeechPreferenceStore, VoicePreferenceStore, VoiceServerPreferenceStore, saved_key_error,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn outcome(result: VoiceResult<Value>) -> Value {
    match result {
        Ok(value) => json!({ "result": value }),
        Err(error) => json!({ "error": error.message, "reference": error.reference }),
    }
}

fn server_json(store: &VoiceServerPreferenceStore) -> Value {
    match store.get() {
        Some(server) => json!({ "server": { "address": server.address, "routes": server.routes_json } }),
        None => json!({ "server": null }),
    }
}

#[tokio::test]
async fn stores_match_the_typescript_stores() {
    let records: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/ts-voice-stores.json")).expect("ts-voice-stores.json");
    for record in &records {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("store.json");
        if let Some(file) = record["file"].as_str() {
            std::fs::write(&path, file).unwrap();
        }
        let label = format!("{} {}", record["store"], record["file"]);
        let set = record.get("set");
        let (load, loaded, changed, after) = match record["store"].as_str().unwrap() {
            "voice" => {
                let locale = record["locale"].as_str().unwrap_or("en-US").to_owned();
                let store = VoicePreferenceStore::new(path.clone(), Arc::new(move || locale.clone()));
                let load = outcome(store.load().map(|()| Value::Null));
                let loaded = store.state_json();
                let changed = match set {
                    Some(set) => Some(outcome(store.set(inputs::voice_settings(set).unwrap()).await)),
                    None => None,
                };
                (load, loaded, changed, store.state_json())
            }
            "speech" => {
                let store = SpeechPreferenceStore::new(path.clone());
                let load = outcome(store.load().map(|()| Value::Null));
                let loaded = store.get().to_json();
                let changed = match set {
                    Some(set) => {
                        Some(outcome(store.set(inputs::speech_settings(set).unwrap()).await.map(|saved| saved.to_json())))
                    }
                    None => None,
                };
                (load, loaded, changed, store.get().to_json())
            }
            "server" => {
                let store = VoiceServerPreferenceStore::new(path.clone());
                let load = outcome(store.load().map(|()| Value::Null));
                let loaded = server_json(&store);
                let changed = match set {
                    Some(set) => {
                        let server = set["server"].as_object().map(|server| {
                            let routes = contract::voice_server_routes(server.get("routes")).unwrap();
                            (server["address"].as_str().unwrap().to_owned(), routes)
                        });
                        Some(outcome(store.set(server).await.map(|()| Value::Null)))
                    }
                    None => None,
                };
                (load, loaded, changed, server_json(&store))
            }
            _ => {
                let persist = record["persist"].as_bool().unwrap_or(true);
                let store = ApiKeyStore::new(path.clone(), Arc::new(FakeCipher { persist }));
                let load = outcome(store.load().map(|()| Value::Null));
                let loaded = json!(store.get());
                let changed = match set {
                    Some(set) => {
                        let key = set.as_str().map(str::to_owned);
                        let saved = store.set(key).await.map_err(|failure| saved_key_error(&failure, "groq"));
                        Some(outcome(saved.map(|()| Value::Null)))
                    }
                    None => None,
                };
                (load, loaded, changed, json!(store.get()))
            }
        };
        assert_eq!(load, record["load"], "{label} load");
        assert_eq!(loaded, record["loaded"], "{label} loaded");
        if let Some(changed) = changed {
            if record["store"] != "server" {
                assert_eq!(changed, record["changed"], "{label} set");
            }
            assert_eq!(after, record["after"], "{label} after");
        }
        let file_after = std::fs::read_to_string(&path).ok();
        assert_eq!(json!(file_after), record["fileAfter"], "{label} file");
    }
}
