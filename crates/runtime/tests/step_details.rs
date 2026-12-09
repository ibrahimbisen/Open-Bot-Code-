//! Replays `tests/fixtures/step-details.json`: `lineDiff`, `addedLines` and the step input, output and diff capping of
//! turn-step-details.ts must give what the real TypeScript gave (with the real redaction).
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn call(svc: &RuntimeService, name: &str, params: Value) -> Value {
    svc.call(&format!("runtime:stepDetails.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn step_details_match_ts() {
    let path = format!("{}/tests/fixtures/step-details.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let svc = RuntimeService::new();
    for (n, c) in all["diffs"].as_array().unwrap().iter().enumerate() {
        assert_eq!(call(&svc, "lineDiff", json!({ "before": c["before"], "after": c["after"] })), c["diff"], "diff {n}");
        assert_eq!(call(&svc, "addedLines", json!({ "text": c["after"] })), c["added"], "added {n}");
    }
    let mut details = 0;
    for (n, c) in all["cases"].as_array().unwrap().iter().enumerate() {
        let (item, activity, paths) = (&c["item"], &c["activity"], &c["filePaths"]);
        let at = |w: &str| format!("case {n} {w} {item}");
        assert_eq!(call(&svc, "stepInputParts", json!({ "item": item, "activity": activity, "filePaths": paths })), c["parts"], "{}", at("parts"));
        let detail = call(&svc, "stepDetail", json!({ "stepId": format!("s{}", n + 1), "item": item, "activity": activity, "started": c["started"], "filePaths": paths }));
        assert_eq!(detail, c["detail"], "{}", at("detail"));
        if !detail.is_null() {
            details += 1;
            assert_eq!(call(&svc, "stepDetailBytes", json!({ "detail": detail })), c["bytes"], "{}", at("bytes"));
            assert_eq!(call(&svc, "withinTurnBudget", json!({ "detail": detail, "usedBytes": c["used"] })), c["budget"], "{}", at("budget"));
        }
    }
    assert!(details > 300);
}
