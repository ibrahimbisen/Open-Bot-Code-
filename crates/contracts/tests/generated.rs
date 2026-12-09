use codebot_contracts::generated::{ENDPOINTS, EndpointKind, check_endpoint_json};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn fixtures() -> Vec<(String, Value)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/fixtures");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("fixture folder") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        out.push((path.file_name().unwrap().to_string_lossy().into_owned(), value));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn recorded_fixtures_parse_into_the_generated_types() {
    let mut checked = 0;
    let mut channels = BTreeSet::new();
    for (name, fixture) in fixtures() {
        let Some(method) = fixture.get("method").and_then(Value::as_str) else { continue };
        let Some(result) = fixture.get("outcome").and_then(|o| o.get("result")) else { continue };
        let params = fixture.get("params").cloned().unwrap_or(Value::Null);
        if let Some(check) = check_endpoint_json(method, false, &params) {
            check.unwrap_or_else(|e| panic!("{name}: params of {method}: {e}"));
            checked += 1;
            channels.insert(method.to_owned());
        }
        if let Some(check) = check_endpoint_json(method, true, result) {
            check.unwrap_or_else(|e| panic!("{name}: result of {method}: {e}"));
            checked += 1;
        }
    }
    assert!(checked >= 110, "only {checked} checks ran");
    assert!(channels.len() >= 15, "only {} channels have recorded fixtures: {channels:?}", channels.len());
}

#[test]
fn every_endpoint_has_a_checker() {
    let mut seen = BTreeSet::new();
    for endpoint in ENDPOINTS {
        assert!(seen.insert(endpoint.channel), "{} is listed twice", endpoint.channel);
        assert!(check_endpoint_json(endpoint.channel, false, &Value::Null).is_some(), "{} payload", endpoint.channel);
        let result = check_endpoint_json(endpoint.channel, true, &Value::Null);
        assert_eq!(result.is_some(), endpoint.kind == EndpointKind::Request, "{} result", endpoint.channel);
    }
    assert!(check_endpoint_json("not-a-channel", false, &Value::Null).is_none());
}

#[test]
fn payload_and_result_keep_the_declared_optionality() {
    let ok = |channel: &str, result: bool, value: Value| check_endpoint_json(channel, result, &value).unwrap().is_ok();
    assert!(ok("app:connect-provider", false, json!("codex")));
    assert!(!ok("app:connect-provider", false, Value::Null), "request<AgentProviderId, _> has a required payload");
    assert!(ok("app:refresh-agent-providers", false, Value::Null), "the payload type includes undefined");
    assert!(ok("app:refresh-agent-providers", false, json!({ "automatic": true })));
    assert!(ok("app:get-info", false, Value::Null));
    assert!(!ok("app:open-external", false, Value::Null), "request<ExternalDestination, void> has a required payload");
    assert!(ok("app:open-external", false, json!("changelog")));
    assert!(!ok("app:reset-provider-usage", true, Value::Null), "the result type has no undefined");
    let file = json!({ "path": "/a/x", "relativePath": "x", "index": null, "worktree": null, "originalPath": null, "directory": false });
    let status = json!({ "state": "ready", "root": "/a", "repository": null, "branch": null, "files": [file], "truncated": false });
    assert!(ok("explorer:git-status", true, status), "index and worktree may be null");
}
