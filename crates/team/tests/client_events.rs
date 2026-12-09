//! WebSocket client events against the TypeScript codecs (fixture `client-events.json`, recorded by
//! `tests/ts/record-client-events.ts`): decode, encode, the provider-aware copy and the "current" form.
use codebot_team::client_events::{Form, decode, decode_current, from_current, to_json};
use serde_json::Value;

fn fixture() -> Value {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/client-events.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn expect(result: Result<String, String>, recorded: &Value, label: &str) {
    match (result, recorded.get("ok").and_then(Value::as_str), recorded.get("error").and_then(Value::as_str)) {
        (Ok(text), Some(ok), None) => assert_eq!(text, ok, "{label}"),
        (Err(message), None, Some(error)) => assert_eq!(message, error, "{label}"),
        (other, ok, error) => panic!("{label}: got {other:?}, TypeScript gave ok={ok:?} error={error:?}"),
    }
}

#[test]
fn decoding_matches_typescript() {
    let data = fixture();
    let cases = data["cases"].as_array().unwrap();
    assert!(cases.len() >= 40);
    for case in cases {
        let value = &case["value"];
        let label = value.to_string();
        let wire = decode(value).map(|event| to_json(&event, Form::Wire)).map_err(|e| e.to_string());
        expect(wire.clone(), &case["v1"], &format!("v1 {label}"));
        expect(wire, &case["providerAware"], &format!("provider-aware {label}"));
        let current = decode_current(value).map(|event| to_json(&event, Form::Current)).map_err(|e| e.to_string());
        expect(current, &case["current"], &format!("current {label}"));
    }
}

#[test]
fn encoding_matches_typescript() {
    let data = fixture();
    let encodes = data["encodes"].as_array().unwrap();
    assert!(encodes.len() >= 10);
    for case in encodes {
        let event = &case["event"];
        let label = event.to_string();
        if case["form"] == "wire" {
            let text = decode(event).map(|e| to_json(&e, Form::Wire)).map_err(|e| e.to_string());
            expect(text.clone(), &case["v1"], &format!("v1 {label}"));
            expect(text, &case["providerAware"], &format!("provider-aware {label}"));
        } else {
            let text = from_current(event).map(|e| to_json(&e, Form::Wire)).map_err(|e| e.to_string());
            expect(text, &case["current"], &format!("current {label}"));
        }
    }
}
