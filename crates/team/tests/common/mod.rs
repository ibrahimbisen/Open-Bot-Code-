#![allow(dead_code)]
use std::path::PathBuf;

use serde_json::Value;

pub fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// JSON numbers as JavaScript has them: `3.0` and `3` are one number, `-0` is `0`.
pub fn normalize(value: &Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().and_then(serde_json::Number::from_f64).map_or_else(|| value.clone(), Value::Number),
        Value::Array(items) => Value::Array(items.iter().map(normalize).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), normalize(v))).collect()),
        other => other.clone(),
    }
}

/// Compares what the TypeScript code recorded (`{ok}` or `{err}`) with what Rust returned.
/// `exact_message`: the error texts must be the same (false when TypeScript's text is a JSON parser text).
pub fn expect_result(label: &str, recorded: &Value, actual: Result<Value, String>, exact_message: bool) {
    if let Some(ok) = recorded.get("ok") {
        match actual {
            Ok(value) => assert_eq!(normalize(&value), normalize(ok), "{label}"),
            Err(error) => panic!("{label}: expected ok {ok}, got error {error}"),
        }
    } else {
        let message = recorded["err"].as_str().unwrap_or_default();
        match actual {
            Ok(value) => panic!("{label}: expected error {message:?}, got ok {value}"),
            Err(error) => {
                if exact_message && message.starts_with("Invalid ") {
                    assert_eq!(error, message, "{label}");
                }
            }
        }
    }
}

pub fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
}
