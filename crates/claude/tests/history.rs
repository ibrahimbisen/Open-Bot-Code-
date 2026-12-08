//! `history` against TS-recorded goldens (`tests/fixtures/history.json`, from `claude-history.test.ts`).
use codebot_claude::history::*;
use serde_json::Value;
use std::{fs, path::Path};

fn fixture() -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/history.json");
    serde_json::from_str(&fs::read_to_string(p).expect("fixture")).expect("json")
}

#[test]
fn fragments_match() {
    for case in fixture()["fragments"].as_array().unwrap() {
        let messages: Vec<SessionMessage<'_>> = case["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| SessionMessage {
                kind: m["type"].as_str().unwrap(),
                uuid: m["uuid"].as_str().unwrap(),
                message: &m["message"],
                timestamp: m.get("timestamp").and_then(Value::as_str),
            })
            .collect();
        for r in case["results"].as_array().unwrap() {
            let full = r["items"] == "full";
            let got = Value::Array(history_fragments(&messages, full));
            assert_eq!(got, r["output"], "case {} items={}", case["name"], r["items"]);
        }
    }
}

#[test]
fn predicates_match() {
    for p in fixture()["predicates"].as_array().unwrap() {
        let t = p["text"].as_str().unwrap();
        assert_eq!(is_claude_interrupt_marker(t), p["interrupt"], "interrupt {t:?}");
        assert_eq!(is_claude_compaction_summary(t), p["compaction"], "compaction {t:?}");
        assert_eq!(is_claude_local_command(t), p["local"], "local {t:?}");
        assert_eq!(is_claude_task_notification(t), p["task"], "task {t:?}");
    }
    for p in fixture()["placeholders"].as_array().unwrap() {
        assert_eq!(is_no_response_placeholder(&p["message"]), p["output"], "{}", p["message"]);
    }
    for t in fixture()["turnIds"].as_array().unwrap() {
        let a: Vec<&str> = t["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(claude_task_turn_id(a[0], a[1], a[2]), t["output"].as_str().unwrap());
    }
}
