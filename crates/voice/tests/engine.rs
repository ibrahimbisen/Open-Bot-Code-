//! The speech engine end to end: the Rust host with the sherpa-onnx C API against the TypeScript host with the Node
//! addon (`tests/ts/record-engine.ts`), on the same generated recordings and the same small models. Runs when
//! `CODEBOT_VOICE_ENGINE_DIR` names a folder with `runtime/` (the C API libraries, `silero_vad_v5.onnx`,
//! `no-arena.cfg`), `whisper/` (a Whisper model under the file names of the app), `supertonic/` and `audio/`.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_voice::host::HostKind;
use codebot_voice::host::sherpa::library_name;
use codebot_voice::hostproc::{AskError, HostClient, HostCommand};
use serde_json::{Map, Value, json};
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn engine_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CODEBOT_VOICE_ENGINE_DIR").map(PathBuf::from);
    if dir.is_none() {
        eprintln!("CODEBOT_VOICE_ENGINE_DIR is not set; the engine test does not run.");
    }
    dir
}

fn client(kind: HostKind) -> HostClient {
    let command = HostCommand { program: PathBuf::from(env!("CARGO_BIN_EXE_codebot-voice-host")), arguments: vec![] };
    HostClient::new(kind, command)
}

fn question(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", sha2::Sha256::digest(bytes))
}

fn path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn the_rust_host_hears_and_speaks_like_the_typescript_host() {
    let Some(dir) = engine_dir() else { return };
    let recorded: Value =
        serde_json::from_str(include_str!("fixtures/ts-voice-engine.json")).expect("ts-voice-engine.json");
    let runtime = dir.join("runtime");
    let library = path(&runtime.join(library_name()));
    let detector = path(&runtime.join("silero_vad_v5.onnx"));
    let whisper = path(&dir.join("whisper"));
    let supertonic = path(&dir.join("supertonic"));
    let transcription = client(HostKind::Transcription);
    let timeout = Duration::from_secs(300);
    for record in recorded["recordings"].as_array().unwrap() {
        let name = record["name"].as_str().unwrap();
        let wav = std::fs::read(dir.join("audio").join(name)).unwrap();
        assert_eq!(sha256(&wav), record["sha256"].as_str().unwrap(), "{name} is the recorded audio");
        let pcm = STANDARD.encode(&wav[44..]);
        let check = question(json!({ "library": library, "speechDetector": detector, "pcm": pcm }));
        let speech = transcription.ask(check, None, timeout).await.unwrap();
        assert_eq!(speech["speech"], record["speech"], "{name} speech");
        for expected in record["transcriptions"].as_array().unwrap() {
            let ask = question(json!({
                "library": library, "modelDirectory": whisper, "engine": "whisper",
                "language": expected["language"], "leadingSilenceSamples": 0, "numThreads": 4,
                "sessionConfig": "", "speechDetector": detector, "pcm": pcm,
            }));
            let answer = match transcription.ask(ask, Some("whisper-turbo"), timeout).await {
                Ok(mut answer) => {
                    answer.remove("id");
                    Value::Object(answer)
                }
                Err(AskError::Failure(failure)) => json!({ "error": failure.name() }),
                Err(other) => panic!("{name}: {other:?}"),
            };
            assert_eq!(answer, expected["answer"], "{name} in {}", expected["language"]);
        }
    }
    let missing = question(json!({
        "library": library, "modelDirectory": path(&dir.join("missing")), "engine": "nemo-transducer",
        "language": "", "leadingSilenceSamples": 0, "numThreads": 4, "sessionConfig": "no-arena.cfg",
        "speechDetector": detector, "pcm": STANDARD.encode(vec![0u8; 3200]),
    }));
    let failure = transcription.ask(missing, Some("parakeet-tdt-0.6b-v3"), timeout).await.unwrap_err();
    assert_eq!(json!(failure_name(failure)), recorded["missingModel"]);
    let no_runtime = question(json!({
        "library": path(&dir.join("missing.dylib")), "modelDirectory": whisper, "engine": "whisper",
        "language": "en", "leadingSilenceSamples": 0, "numThreads": 4, "sessionConfig": "",
        "speechDetector": "", "pcm": STANDARD.encode(vec![0u8; 3200]),
    }));
    let failure = transcription.ask(no_runtime, Some("whisper-turbo"), timeout).await.unwrap_err();
    assert_eq!(json!(failure_name(failure)), recorded["missingRuntime"]);
    transcription.shutdown();

    let speech = client(HostKind::Speech);
    for voice in recorded["voices"].as_array().unwrap() {
        let ask = question(json!({
            "library": library, "modelDirectory": supertonic, "text": voice["text"], "language": voice["language"],
            "speakerId": voice["speakerId"], "loadOnly": false, "numThreads": 4, "sessionConfig": "no-arena.cfg",
        }));
        let answer = speech.ask(ask, None, timeout).await.unwrap();
        let pcm = STANDARD.decode(answer["pcm"].as_str().unwrap()).unwrap();
        let expected = &voice["runs"][0];
        assert_eq!(answer["sampleRate"], expected["sampleRate"], "{}", voice["text"]);
        if voice["runs"][0] == voice["runs"][1] {
            assert_eq!(sha256(&pcm), expected["sha256"].as_str().unwrap(), "{} is the same audio", voice["text"]);
        } else if voice["runs"][0]["bytes"] == voice["runs"][1]["bytes"] {
            assert_eq!(json!(pcm.len()), expected["bytes"], "{} has the same length", voice["text"]);
        } else {
            let expected_bytes = expected["bytes"].as_f64().unwrap();
            let ratio = pcm.len() as f64 / expected_bytes;
            assert!((0.8..1.25).contains(&ratio), "{} has about the same length ({ratio})", voice["text"]);
        }
    }
    let load = question(json!({
        "library": library, "modelDirectory": supertonic, "text": "", "language": "en", "speakerId": 0,
        "loadOnly": true, "numThreads": 4, "sessionConfig": "no-arena.cfg",
    }));
    let loaded = speech.ask(load, None, timeout).await.unwrap();
    assert_eq!(loaded["pcm"], "");
    assert_eq!(loaded["sampleRate"], recorded["loadOnly"]["sampleRate"]);
    speech.shutdown();
}

fn failure_name(error: AskError) -> &'static str {
    match error {
        AskError::Failure(failure) => failure.name(),
        AskError::HostExited => "host-exited",
        AskError::TimedOut => "timeout",
    }
}
