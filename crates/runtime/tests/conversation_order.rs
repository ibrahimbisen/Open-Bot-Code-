//! Replays `tests/fixtures/conversation-order.json`: the real `sortConversationMessages` on 260 random message lists
//! (ties, steered turns, invalid dates, lists of 0 to 90 messages).
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

#[test]
fn sort_matches_ts() {
    let path = format!("{}/tests/fixtures/conversation-order.json", env!("CARGO_MANIFEST_DIR"));
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let svc = RuntimeService::new();
    for (n, c) in cases.as_array().unwrap().iter().enumerate() {
        let got = svc.call("runtime:conversationOrder.sort", &json!({ "messages": c["messages"] })).unwrap();
        let ids: Vec<Value> = got.as_array().unwrap().iter().map(|m| m["id"].clone()).collect();
        assert_eq!(Value::Array(ids), c["sorted"], "case {n}");
    }
}
