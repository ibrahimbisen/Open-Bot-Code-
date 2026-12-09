//! Replays `tests/fixtures/redaction.json` (recorded from the real redaction of packages/logging; all secrets are made up).
use codebot_runtime::redaction::Redactor;
use serde_json::Value;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/redaction.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn check_text(r: &Redactor, c: &Value, at: &str) {
    let text = c["text"].as_str().unwrap();
    assert_eq!(r.redact_text(text), c["redactText"].as_str().unwrap(), "{at} redactText {text:?}");
    assert_eq!(r.redact_secrets(text), c["redactSecrets"].as_str().unwrap(), "{at} redactSecrets {text:?}");
    assert_eq!(r.contains_secret(text), c["containsSecret"].as_bool().unwrap(), "{at} containsSecret {text:?}");
    assert_eq!(r.redact_post_text(text), c["redactPostText"].as_str().unwrap(), "{at} redactPostText {text:?}");
}

#[test]
fn text_cases_match_ts() {
    let all = fixture();
    let r = Redactor::new();
    let cases = all["cases"].as_array().unwrap();
    assert!(cases.len() >= 1_400);
    for c in cases {
        check_text(&r, c, "plain");
    }
}

#[test]
fn value_cases_match_ts() {
    let all = fixture();
    let r = Redactor::new();
    for c in all["valueCases"].as_array().unwrap() {
        assert_eq!(r.redact_value(&c["value"]), c["redactValue"], "redactValue {}", c["value"]);
        assert_eq!(r.to_secret_safe_value(&c["value"]), c["toSecretSafeValue"], "toSecretSafeValue {}", c["value"]);
    }
}

#[test]
fn registered_secret_session_matches_ts() {
    let all = fixture();
    let mut r = Redactor::new();
    let strings = |v: &Value| v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let mut redacts = 0;
    for op in all["session"].as_array().unwrap() {
        match op["op"].as_str().unwrap() {
            "registerSecrets" => {
                let values = strings(&op["values"]);
                r.register_secret_values(values.iter().map(String::as_str), op["allowShort"].as_bool().unwrap());
            }
            "registerPublic" => {
                let values = strings(&op["values"]);
                r.register_public_values(values.iter().map(String::as_str));
            }
            "redact" => {
                check_text(&r, op, op["stage"].as_str().unwrap());
                redacts += 1;
            }
            "value" => {
                assert_eq!(r.redact_value(&op["value"]), op["redactValue"], "{}", op["value"]);
                assert_eq!(r.to_secret_safe_value(&op["value"]), op["toSecretSafeValue"], "{}", op["value"]);
            }
            other => panic!("{other}"),
        }
    }
    assert!(redacts >= 100, "{redacts}");
}
