//! Cloud speech against the TypeScript code (VOICE-B): `tests/fixtures/ts-server.json` (`speech`), recorded by
//! `tests/ts/record-server.ts` from `speakInCloud` with xAI and ElevenLabs moved to a local mock server. Each case
//! sends the same request to the Rust `speak_in_cloud` with the same mock answer; the answer or error and the
//! requests the mock got must be the recorded ones.
mod server_mock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_voice::cloud_speech::{CloudSpeechRequest, Endpoints, speak_in_cloud};
use codebot_voice::contract::{CloudSpeechModel, cloud_speech_model};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ts-server.json")).expect("fixture")
}

fn run_case(case: &Value) {
    let name = case["name"].as_str().expect("name");
    let mut routes = serde_json::Map::new();
    routes.insert("POST /tts".into(), case["reply"].clone());
    for id in ["Xb7hH8MSUJpSbSDYk0k2", "JBFqnCBsd6RMkjVDRZzb", "cgSgspJ2msm6clMCkdW9", "undefined"] {
        routes.insert(format!("POST /el/{id}"), case["reply"].clone());
    }
    let mock = server_mock::start(&Value::Object(routes));
    let origin = if case["unreachable"] == true { server_mock::closed_origin() } else { mock.origin.clone() };
    let endpoints = Endpoints { xai: format!("{origin}/tts"), elevenlabs: format!("{origin}/el/") };
    let request = &case["request"];
    let id = request["model"].as_str().expect("model");
    let unknown = CloudSpeechModel { id: Box::leak(id.to_owned().into_boxed_str()), provider: "elevenlabs", name: "?" };
    let model = cloud_speech_model(id).unwrap_or(&unknown);
    let request = CloudSpeechRequest {
        model,
        key: request["key"].as_str().expect("key"),
        text: request["text"].as_str().expect("text"),
        language: request["language"].as_str(),
        eleven_labs_voice: request["elevenLabsVoice"].as_str().expect("voice"),
        xai_voice: request["xaiVoice"].as_str().expect("voice"),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let answer = match runtime.block_on(speak_in_cloud(&endpoints, &request)) {
        Ok((pcm, sample_rate)) => {
            json!({ "result": { "pcm": { "$bytes": STANDARD.encode(pcm) }, "sampleRate": sample_rate } })
        }
        Err(error) => json!({ "error": error.message, "reference": error.reference }),
    };
    let actual = server_mock::placeholders(
        &json!({ "answer": answer, "requests": *mock.requests.lock().unwrap() }),
        &origin,
    );
    assert_eq!(actual["answer"], case["answer"], "{name}: answer");
    assert_eq!(actual["requests"], case["requests"], "{name}: requests");
}

fn cases(filter: impl Fn(&str) -> bool) -> Vec<Value> {
    let all = fixture();
    let cases: Vec<Value> = all["speech"]
        .as_array()
        .expect("speech cases")
        .iter()
        .filter(|case| filter(case["name"].as_str().unwrap()))
        .cloned()
        .collect();
    assert!(!cases.is_empty());
    cases
}

#[test]
fn cloud_speech_follows_typescript() {
    for case in cases(|name| name != "timeout") {
        run_case(&case);
    }
}

/// Waits for the 60 s speech limit, beside the other cases.
#[test]
fn a_silent_provider_times_out_like_typescript() {
    for case in cases(|name| name == "timeout") {
        run_case(&case);
    }
}
