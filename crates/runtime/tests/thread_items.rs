//! Replays `tests/fixtures/thread-items.json`: every function of thread-items.ts (item analysis) and trace-step-facts.ts
//! must give what the real TypeScript gave, for random tool items of every provider shape.
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn call(svc: &RuntimeService, name: &str, params: Value) -> Value {
    svc.call(&format!("runtime:threadItems.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn thread_items_match_ts() {
    let path = format!("{}/tests/fixtures/thread-items.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let svc = RuntimeService::new();
    let cases = all["cases"].as_array().unwrap();
    assert!(cases.len() > 300);
    for (n, c) in cases.iter().enumerate() {
        let item = &c["item"];
        let at = |what: &str| format!("case {n} {what} {item}");
        assert_eq!(call(&svc, "toThreadItem", json!({ "value": item })), c["thread"], "{}", at("toThreadItem"));
        assert_eq!(call(&svc, "toolUsage", json!({ "item": item })), c["usage"], "{}", at("toolUsage"));
        assert_eq!(call(&svc, "codeBotTool", json!({ "item": item })), c["codeBot"], "{}", at("codeBotTool"));
        assert_eq!(call(&svc, "toolTraceDetail", json!({ "item": item })), c["detail"], "{}", at("toolTraceDetail"));
        assert_eq!(call(&svc, "toolFailed", json!({ "item": item })), c["failed"], "{}", at("toolFailed"));
        assert_eq!(call(&svc, "isToolItem", json!({ "item": item })), c["isTool"], "{}", at("isToolItem"));
        assert_eq!(call(&svc, "toolCallName", json!({ "item": item })), c["callName"], "{}", at("toolCallName"));
        assert_eq!(call(&svc, "toolFailureText", json!({ "item": item })), c["failure"], "{}", at("toolFailureText"));
        assert_eq!(call(&svc, "toolResultText", json!({ "item": item })), c["result"], "{}", at("toolResultText"));
        for (i, done) in [false, true].into_iter().enumerate() {
            let p = json!({ "item": item, "completed": done, "home": "/home/tester" });
            assert_eq!(call(&svc, "toolProgressText", p.clone()), c["progress"][i], "{}", at("toolProgressText"));
            assert_eq!(call(&svc, "toolActivity", p), c["activity"][i], "{}", at("toolActivity"));
        }
        assert_eq!(call(&svc, "traceStepFacts", json!({ "item": item, "filePaths": c["filePaths"] })), c["facts"], "{}", at("traceStepFacts"));
    }
    for (n, m) in all["merges"].as_array().unwrap().iter().enumerate() {
        assert_eq!(call(&svc, "mergeTraceTargets", json!({ "known": m["known"], "added": m["added"] })), m["result"], "merge {n}");
    }
}
