//! Replays `tests/fixtures/provider-errors.json`: `refusedSessionFailure`, the Codex/session error predicates and the
//! text branch of `classifyFailure` must equal the real TypeScript on 900 messages and 1,200 error objects.
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn call(name: &str, params: Value) -> Value {
    RuntimeService::new().call(&format!("runtime:providerErrors.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn provider_errors_match_ts() {
    let path = format!("{}/tests/fixtures/provider-errors.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut refused = 0;
    for (n, c) in all["messages"].as_array().unwrap().iter().enumerate() {
        let at = format!("message {n} {} / {}", c["provider"], c["message"]);
        let got = call("refusedSessionFailure", json!({ "provider": c["provider"], "message": c["message"], "contextWindow": c["contextWindow"] }));
        assert_eq!(got, c["refused"], "{at} refused");
        refused += usize::from(got.is_string());
        assert_eq!(call("classifyFailure", json!({ "message": c["message"] })), c["cause"], "{at} cause");
        assert_eq!(call("isNonActionableCodexWarning", json!({ "message": c["message"] })), c["warning"], "{at} warning");
    }
    assert!(refused > 100, "{refused}");
    let mut hits = [0usize; 5];
    for (n, c) in all["errors"].as_array().unwrap().iter().enumerate() {
        let error = json!({ "kind": c["kind"], "message": c["message"], "code": c["code"], "data": c["data"], "method": c["method"] });
        let at = format!("error {n} {error}");
        for (i, (name, key)) in [("isArchivedThreadError", "archived"), ("isCodexMissingRollout", "missingRollout"), ("isCodexRolloutPending", "rolloutPending"), ("isCodexCompactionRefusal", "compactionRefusal"), ("isCodexThreadInUse", "threadInUse")].into_iter().enumerate() {
            let got = call(name, json!({ "error": error }));
            assert_eq!(got, c[key], "{at} {name}");
            hits[i] += usize::from(got == json!(true));
        }
        assert_eq!(call("isMissingProviderSessionError", json!({ "error": error, "provider": c["provider"] })), c["missingSession"], "{at} session");
        // the recorded timeout check used the method of the error or "other"
        let mut with_method = error.clone();
        with_method["method"] = c["method"].clone();
        assert_eq!(call("isRequestTimeout", json!({ "error": with_method, "method": c["requestTimeoutMethod"] })), c["requestTimeout"], "{at} timeout");
    }
    assert!(hits.iter().all(|h| *h > 0), "{hits:?}");
}
