//! TS has one secret registry (`@codebot/logging`). The Rust runtime keeps its own `Redactor` in the service and the
//! engines (fed by `runtime:redaction.register*` when TypeScript runs them); in the Tauri app the app registers in the
//! process registry, so these redactors take the process's values too (`absorb_process_registry`). W-16, RP-017.
use codebot_runtime::redaction::{self, Redactor};
use codebot_runtime::service::RuntimeService;
use serde_json::json;

#[test]
fn absorb_takes_secrets_and_public_values_once() {
    let mut own = Redactor::new();
    own.register_secret_value("own-secret-value-0001", false);
    let mut other = Redactor::new();
    other.register_secret_value("other-secret-value-0002", false);
    other.register_secret_value("pw", true);
    own.absorb(&other);
    own.absorb(&other);
    let text = own.redact_text("a own-secret-value-0001 b other-secret-value-0002 c pw d");
    assert_eq!(text, "a [redacted] b [redacted] c [redacted] d");
    // The JSON and URI forms come along.
    let mut quoted = Redactor::new();
    let mut source = Redactor::new();
    source.register_secret_value("quote\"secret value 03", false);
    quoted.absorb(&source);
    assert!(!quoted.redact_text("x quote\\\"secret value 03 y quote%22secret%20value%2003").contains("secret"));
}

#[test]
fn the_service_redacts_with_the_process_registry() {
    let secret = "process-only-secret-for-labels-0004";
    let service = RuntimeService::new();
    let item = json!({ "type": "commandExecution", "commandActions": [{ "type": "search", "query": format!("find {secret}") }] });
    let call = || service.call("runtime:stepLabels.stepLabel", &json!({ "item": item, "home": "/home/u" })).unwrap();
    let before = call();
    assert!(before.as_str().unwrap().contains(secret), "{before}");
    redaction::register_secret_value(secret, false);
    let after = call();
    assert!(!after.as_str().unwrap().contains(secret), "{after}");
    assert!(after.as_str().unwrap().contains("[redacted]"), "{after}");
}
