//! The model downloads against the TypeScript code: `tests/fixtures/ts-models.json`, recorded by
//! `tests/ts/record-models.ts` from the real `VoiceModelService` with a local mock server. Each case runs the same
//! steps on the Rust `ModelService` with the same mock answers (`tests/common`); after each step the answer, the
//! status events, the paths that the mock got, the files of the model folder and the host ends must be the recorded
//! ones.
mod common;

use codebot_voice::contract::ModelFile;
use codebot_voice::error::VoiceResult;
use codebot_voice::models::{ModelService, ModelStatus, StatusListener, UrlRewrite};
use common::{Reply, Server, sha256};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-models.json")).expect("fixture")
}

fn body(spec: &Value) -> Vec<u8> {
    let size = spec["size"].as_u64().unwrap_or(0) as usize;
    let fill = spec["fill"].as_u64().unwrap_or(0) as u8;
    vec![fill; size]
}

/// The mock answer of the recorder (`Answer`) for `tests/common`.
fn reply(answer: &Value) -> Reply {
    Reply {
        status: answer["status"].as_u64().unwrap_or(200) as u16,
        headers: answer["headers"]
            .as_array()
            .map(|headers| {
                headers
                    .iter()
                    .map(|pair| (pair[0].as_str().unwrap().to_owned(), pair[1].as_str().unwrap().to_owned()))
                    .collect()
            })
            .unwrap_or_default(),
        body: body(answer),
        chunk: answer["chunk"].as_u64().unwrap_or(64 * 1024) as usize,
        pause: Duration::from_millis(answer["pauseMs"].as_u64().unwrap_or(0)),
        hang_after: answer["hangAfter"].as_u64().map(|limit| limit as usize),
    }
}

fn outcome<T>(result: VoiceResult<T>, show: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(value) => json!({ "result": show(value) }),
        Err(error) => json!({ "error": error.message, "reference": error.reference }),
    }
}

fn status(result: VoiceResult<ModelStatus>) -> Value {
    outcome(result, |status| status.to_json())
}

fn folder_files(folder: &std::path::Path) -> Value {
    let Ok(entries) = std::fs::read_dir(folder) else { return Value::Null };
    let mut files: Vec<(String, u64)> = entries
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name().to_string_lossy().into_owned(), entry.metadata().unwrap().len())
        })
        .collect();
    files.sort();
    Value::Object(files.into_iter().map(|(name, size)| (name, json!(size))).collect::<Map<_, _>>())
}

async fn run_case(case: &Value) {
    let name = case["name"].as_str().unwrap();
    let server = Server::start().await;
    for (path, answer) in case["routes"].as_object().unwrap() {
        server.reply(path, reply(answer));
    }
    let scratch = tempfile::tempdir().unwrap();
    let folder = scratch.path().join("model");
    if let Some(before) = case["before"].as_object() {
        std::fs::create_dir_all(&folder).unwrap();
        for (file, spec) in before {
            std::fs::write(folder.join(file), body(spec)).unwrap();
        }
    }
    let files: Vec<ModelFile> = case["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let file_name = file["name"].as_str().unwrap();
            let sha = sha256(&body(file));
            assert_eq!(case["sha256"][file_name], sha, "{name}: the recorded hash");
            ModelFile {
                name: file_name.to_owned(),
                url: format!("https://models.test/{file_name}"),
                bytes: file["size"].as_u64().unwrap(),
                sha256: sha,
            }
        })
        .collect();
    let model_id = case["modelId"].as_str().unwrap();
    let retired = codebot_voice::contract::model_files(model_id).retired.clone();
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = Arc::clone(&events);
    let listener: StatusListener = Arc::new(move |status: &ModelStatus| sink.lock().unwrap().push(status.to_json()));
    let base = server.address.clone();
    let rewrite: UrlRewrite = Arc::new(move |url: &str| url.replace("https://models.test", &base));
    let service = ModelService::with_files(model_id, folder.clone(), files, retired, listener, Some(rewrite));
    let ended = Arc::new(AtomicU64::new(0));
    let mut background: Vec<Option<JoinHandle<Value>>> = Vec::new();
    let mut seen_events = 0;
    let mut seen_paths = 0;
    let steps = case["steps"].as_array().unwrap();
    let after = case["after"].as_array().unwrap();
    assert_eq!(steps.len(), after.len(), "{name}");
    for (index, (step, expected)) in steps.iter().zip(after).enumerate() {
        let mut answer = Value::Null;
        if let Some(call) = step["call"].as_str() {
            let call = call.to_owned();
            let service = Arc::clone(&service);
            let ended = Arc::clone(&ended);
            let run = async move {
                match call.as_str() {
                    "status" => status(service.get_status().await),
                    "prepare" => status(service.prepare().await),
                    "cancel" => status(service.cancel().await),
                    "shutdown" => {
                        service.shutdown().await;
                        json!({ "result": null })
                    }
                    "remove" => status(
                        service
                            .remove(Box::pin(async move {
                                ended.fetch_add(1, Ordering::SeqCst);
                            }))
                            .await,
                    ),
                    "removeRetired" => outcome(service.remove_retired_files().await, |()| Value::Null),
                    other => panic!("unknown call {other}"),
                }
            };
            if step["background"] == true {
                background.push(Some(tokio::spawn(run)));
                assert!(expected.is_null(), "{name}: step {index}");
                continue;
            }
            answer = run.await;
        }
        if let Some(progress) = step["waitFor"].as_u64() {
            for tries in 0.. {
                let reached = events.lock().unwrap().iter().any(|event| event["progress"].as_u64().is_some_and(|p| p >= progress));
                if reached {
                    break;
                }
                assert!(tries < 1000, "{name}: no progress {progress}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        if let Some(file) = step["write"].as_str() {
            std::fs::write(folder.join(file), body(step)).unwrap();
        }
        if let Some(path) = step["route"].as_str() {
            server.reply(path, reply(&step["answer"]));
        }
        if let Some(waited) = step["await"].as_u64() {
            let handle = background[waited as usize].take().expect("awaited once");
            answer = handle.await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        let events_now = events.lock().unwrap().clone();
        let paths: Vec<String> = server.requests.lock().unwrap().iter().map(|(_, path, _, _)| path.clone()).collect();
        let actual = json!({
            "answer": answer,
            "events": events_now[seen_events..],
            "paths": paths[seen_paths..],
            "files": folder_files(&folder),
            "hostEnded": ended.load(Ordering::SeqCst),
        });
        seen_events = events_now.len();
        seen_paths = paths.len();
        for field in ["answer", "events", "paths", "files", "hostEnded"] {
            assert_eq!(actual[field], expected[field], "{name}: step {index} {step}: {field}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_downloads_follow_typescript() {
    let all = fixture();
    let cases = all["cases"].as_array().unwrap();
    assert!(cases.len() >= 18);
    for case in cases {
        run_case(case).await;
    }
}
