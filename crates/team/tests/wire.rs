//! Conformance of the per-route body decoders: every route recorded by `tests/ts/record-wire.ts` is run through
//! the Rust interpreter and compared with what the real TypeScript decoder answered (value and key order).
mod common;

use codebot_team::js::stringify;
use codebot_team::wire::{route_codec, route_paths};
use common::fixture;
use serde_json::Value;

/// The Rust result, written as JavaScript writes it (`stringify`), must equal the exact text the TypeScript
/// encoder produced, byte for byte (key order, number format, escapes); errors compare the message.
fn same(label: &str, recorded: &Value, actual: Result<Value, codebot_team::error::ProtocolError>) {
    if let Some(expected) = recorded.get("text").and_then(Value::as_str) {
        let value = actual.unwrap_or_else(|e| panic!("{label}: expected ok {expected}, got error {e}"));
        assert_eq!(stringify(&value).as_bytes(), expected.as_bytes(), "{label}");
    } else {
        let message = recorded["err"].as_str().unwrap_or_default();
        match actual {
            Ok(value) => panic!("{label}: expected error {message:?}, got {value}"),
            Err(error) => assert_eq!(error.0, message, "{label}"),
        }
    }
}

fn check_group(file: &str) -> usize {
    let data = fixture(file);
    let mut cases = 0;
    for (path, entry) in data.as_object().unwrap() {
        let codec = route_codec(path).unwrap_or_else(|| panic!("{path}: no ported codec"));
        for case in entry["request"].as_array().unwrap() {
            same(&format!("{path} request {}", case["input"]), &case["result"], codec.decode_request(&case["input"]));
            cases += 1;
        }
        for case in entry["response"].as_array().unwrap() {
            let status = case["status"].as_u64().unwrap() as u16;
            same(&format!("{path} {status} {}", case["input"]), &case["result"], codec.decode_response(status, &case["input"]));
            cases += 1;
        }
    }
    cases
}

/// One fixture file per route group, in port order (team-plan.md section 5).
const GROUPS: &[&str] = &[
    "wire-host-info.json",
    "wire-members-access.json",
    "wire-agent-settings.json",
    "wire-conversation.json",
    "wire-providers-models.json",
    "wire-channels-connectors-vault-browser.json",
    "wire-workflows-routines-projects-crm.json",
    "wire-host-admin-misc.json",
];

#[test]
fn every_group_matches_typescript() {
    for file in GROUPS {
        assert!(check_group(file) > 100, "{file}");
    }
}

#[test]
fn every_ported_route_has_a_fixture() {
    let recorded: usize = GROUPS.iter().map(|file| fixture(file).as_object().unwrap().len()).sum();
    assert_eq!(route_paths().len(), recorded);
}

#[test]
fn error_envelope_text_limit() {
    let codec = route_codec("/v1/admin/host/timezone").unwrap();
    let long = |n: usize| serde_json::json!({ "error": "e".repeat(n) });
    assert!(codec.decode_response(400, &long(100_000)).is_ok());
    assert_eq!(codec.decode_response(400, &long(100_001)).unwrap_err().0, "Invalid admin text.");
}
