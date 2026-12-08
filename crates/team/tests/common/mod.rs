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

// ---- adapter fixtures (recorded by tests/ts/adapter-lib.ts) ------------------------------------------------

use serde_json::Map;
use sha2::{Digest, Sha256};

pub struct AdapterSample {
    pub method: String,
    pub path: String,
    pub kind: String,
    pub status: u16,
    pub current: Value,
    pub wire: Value,
}

pub fn adapter_samples(data: &Value) -> Vec<AdapterSample> {
    data["samples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| AdapterSample {
            method: s["method"].as_str().unwrap().to_string(),
            path: s["path"].as_str().unwrap().to_string(),
            kind: s["kind"].as_str().unwrap().to_string(),
            status: s["status"].as_u64().unwrap() as u16,
            current: s["c"].clone(),
            wire: s["w"].clone(),
        })
        .collect()
}

/// `{ "$pad": n }` is the original text cut or padded with `x` to n units; other values are plain JSON.
fn expand(set: &Value, original: Option<&Value>) -> Value {
    match set {
        Value::Object(map) if map.contains_key("$pad") => {
            let length = map["$pad"].as_u64().unwrap() as usize;
            let text = original.and_then(Value::as_str).unwrap_or("");
            let mut units: Vec<u16> = text.encode_utf16().collect();
            units.truncate(length);
            while units.len() < length {
                units.push(u16::from(b'x'));
            }
            Value::String(String::from_utf16_lossy(&units))
        }
        Value::Object(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), expand(v, None))).collect::<Map<_, _>>()),
        Value::Array(items) => Value::Array(items.iter().map(|v| expand(v, None)).collect()),
        other => other.clone(),
    }
}

/// The base value changed as the recorded mutation says (`p` path, `del` or `set`).
pub fn apply_mutation(base: &Value, case: &Value) -> Value {
    let path = case["p"].as_array().unwrap();
    if path.is_empty() {
        return expand(&case["set"], Some(base));
    }
    let mut root = base.clone();
    let mut node = &mut root;
    for key in &path[..path.len() - 1] {
        node = match key {
            Value::String(k) => node.get_mut(k.as_str()).unwrap(),
            other => node.get_mut(other.as_u64().unwrap() as usize).unwrap(),
        };
    }
    let last = &path[path.len() - 1];
    let delete = case.get("del").is_some();
    match (node, last) {
        (Value::Object(map), Value::String(k)) => {
            if delete {
                map.shift_remove(k.as_str());
            } else {
                let original = map.get(k.as_str()).cloned();
                map.insert(k.clone(), expand(&case["set"], original.as_ref()));
            }
        }
        (Value::Array(items), index) => {
            let i = index.as_u64().unwrap() as usize;
            if delete {
                items.remove(i);
            } else {
                let original = items[i].clone();
                items[i] = expand(&case["set"], Some(&original));
            }
        }
        _ => panic!("bad mutation path"),
    }
    root
}

/// Compares one Rust result (the exact JSON text, or an error) with the recorded SHA-256 / error message.
pub fn same_result(label: &str, recorded: &Value, actual: Result<String, String>) {
    if let Some(hash) = recorded.get("h").and_then(Value::as_str) {
        let text = actual.unwrap_or_else(|e| panic!("{label}: expected ok, got error {e}"));
        assert_eq!(text.encode_utf16().count() as u64, recorded["n"].as_u64().unwrap(), "{label}: length of {text}");
        let digest = Sha256::digest(text.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, hash, "{label}: {text}");
    } else {
        let message = recorded["e"].as_str().unwrap();
        match actual {
            Ok(text) => panic!("{label}: expected error {message:?}, got {text}"),
            Err(error) => assert_eq!(error, message, "{label}"),
        }
    }
}

/// Runs every recorded case; `run(fn_name, sample, input)` is the Rust function of that name.
pub fn replay_adapter(file: &str, run: impl Fn(&str, &AdapterSample, &Value) -> Result<String, String>) -> usize {
    let data = fixture(file);
    let samples = adapter_samples(&data);
    let mut count = 0;
    for case in data["cases"].as_array().unwrap() {
        let sample = &samples[case["s"].as_u64().unwrap() as usize];
        let base = if case["f"] == "c" { &sample.current } else { &sample.wire };
        let input = if case["p"].as_array().unwrap().is_empty() && case.get("set").is_none() { base.clone() } else { apply_mutation(base, case) };
        for (name, recorded) in case["r"].as_object().unwrap() {
            let label = format!("{file} {} {} {name} input {input}", sample.method, sample.path);
            same_result(&label, recorded, run(name, sample, &input));
            count += 1;
        }
    }
    count
}
