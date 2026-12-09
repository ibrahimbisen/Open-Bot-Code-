//! Replays `tests/fixtures/finish-check.json` (recorded from the real `finish-check.ts`).
use codebot_runtime::finish_check::{FinishCheckInput, finish_check_gap, finish_check_prompt};
use serde_json::Value;

#[test]
fn finish_check_matches_ts() {
    let path = format!("{}/tests/fixtures/finish-check.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (n, p) in all["prompts"].as_array().unwrap().iter().enumerate() {
        let input: FinishCheckInput = serde_json::from_value(p["input"].clone()).unwrap();
        assert_eq!(finish_check_prompt(&input), p["prompt"].as_str().unwrap(), "prompt {n}");
    }
    for g in all["gaps"].as_array().unwrap() {
        let got = finish_check_gap(g["verdict"].as_str().unwrap(), g["missing"].as_str());
        assert_eq!(got.map(Value::from).unwrap_or(Value::Null), g["result"], "{g}");
    }
}
