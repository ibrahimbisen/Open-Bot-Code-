//! Replays `tests/fixtures/step-labels.json` (recorded from the real `stepLabel`, HOME fixed to /home/tester).
use codebot_runtime::redaction::Redactor;
use codebot_runtime::step_labels::{Env, step_label};
use serde_json::Value;

#[test]
fn labels_match_ts() {
    let path = format!("{}/tests/fixtures/step-labels.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let redactor = Redactor::new();
    let env = Env::new(all["home"].as_str().unwrap(), &redactor);
    let cases = all["cases"].as_array().unwrap();
    assert!(cases.len() >= 2_000);
    let mut some = 0;
    for case in cases {
        let got = step_label(&case["item"], &env);
        assert_eq!(got.as_deref(), case["result"].as_str(), "{}", case["item"]);
        some += usize::from(got.is_some());
    }
    assert!(all.to_string().contains("[redacted"));
    assert!(some > 800, "{some}");
}
