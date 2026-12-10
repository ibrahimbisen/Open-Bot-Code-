//! The OpenCode flavor's failure texts against the TS flavor (`tests/fixtures/opencode-failures.cases.json`,
//! recorded by `tests/ts/record-opencode-failures.ts`).

use codebot_providers::acp_flavor::{FlavorError, RequestError};
use codebot_providers::acp_opencode::{
    FailureNote, OpenCodeTurnFacts, is_context_too_small_failure, is_free_opencode_model, is_image_count_diagnostic,
    is_image_too_large_diagnostic, is_image_too_small_diagnostic, is_unreadable_content_diagnostic, remote_turn_failure,
    restore_failure, text_tool_call_failure, turn_failure,
};
use serde_json::{Value, json};

fn cases() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/opencode-failures.cases.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

enum Owned {
    Request(RequestError),
    Refusal,
    Other(String),
}

fn owned(error: &Value) -> Owned {
    match error["kind"].as_str().unwrap() {
        "request" => Owned::Request(RequestError::new(
            error["code"].as_i64().unwrap(),
            error["message"].as_str().unwrap(),
            error.get("data").cloned(),
        )),
        "refusal" => Owned::Refusal,
        _ => Owned::Other(error["text"].as_str().unwrap().to_string()),
    }
}

fn flavor_error(error: &Owned) -> FlavorError<'_> {
    match error {
        Owned::Request(e) => FlavorError::Request(e),
        Owned::Refusal => FlavorError::Refusal,
        Owned::Other(text) => FlavorError::Other(text),
    }
}

fn redact(text: &str) -> String {
    text.replace("sk-SECRET", "[redacted]")
}

fn logs(notes: Vec<FailureNote>) -> Value {
    json!(
        notes
            .into_iter()
            .filter_map(|note| match note {
                FailureNote::Diagnostic(text) => Some(text),
                FailureNote::Warn(_) => None,
            })
            .collect::<Vec<_>>()
    )
}

#[test]
fn turn_failure_matches_ts() {
    let all = cases();
    for case in all["turnFailure"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let error = owned(&case["error"]);
        let detail = case["detail"].as_str().unwrap();
        let facts = OpenCodeTurnFacts::from_json(&case["facts"]);
        let (shown, notes) = turn_failure(&flavor_error(&error), detail, &redact, &facts);
        assert_eq!(json!(shown), case["local"]["shown"], "{name} local text");
        assert_eq!(logs(notes), case["local"]["logs"], "{name} local logs");
        let (shown, notes) = remote_turn_failure(&flavor_error(&error), detail, &redact, &facts);
        assert_eq!(json!(shown), case["remote"]["shown"], "{name} remote text");
        assert_eq!(logs(notes), case["remote"]["logs"], "{name} remote logs");
    }
}

#[test]
fn text_tool_calls_match_ts() {
    for case in cases()["textToolCall"].as_array().unwrap() {
        let answer = case["answer"].as_str().unwrap();
        assert_eq!(json!(text_tool_call_failure(answer)), case["out"], "{answer:?}");
    }
}

#[test]
fn restore_failure_matches_ts() {
    for case in cases()["restore"].as_array().unwrap() {
        let error = owned(&case["error"]);
        let method = case["method"].as_str().unwrap();
        let got = restore_failure(&flavor_error(&error), method).map(|r| r.as_str());
        assert_eq!(json!(got), case["local"], "{case}");
        assert_eq!(Value::Null, case["remote"], "the remote flavor has no restore failure");
    }
}

#[test]
fn diagnostics_match_ts() {
    for case in cases()["diagnostics"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        assert_eq!(json!(is_image_too_small_diagnostic(text)), case["small"], "small {text:?}");
        assert_eq!(json!(is_image_too_large_diagnostic(text)), case["large"], "large {text:?}");
        assert_eq!(json!(is_image_count_diagnostic(text)), case["count"], "count {text:?}");
        assert_eq!(json!(is_unreadable_content_diagnostic(text)), case["unreadable"], "unreadable {text:?}");
        assert_eq!(json!(is_context_too_small_failure(text)), case["context"], "context {text:?}");
    }
}

#[test]
fn free_models_match_ts() {
    for case in cases()["freeModels"].as_array().unwrap() {
        let (id, name) = (case["id"].as_str().unwrap(), case["name"].as_str().unwrap());
        assert_eq!(json!(is_free_opencode_model(id, name)), case["free"], "{id:?} {name:?}");
    }
}
