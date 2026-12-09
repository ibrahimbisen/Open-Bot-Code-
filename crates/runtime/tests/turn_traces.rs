//! Replays `tests/fixtures/turn-traces.json` (recorded from the real `TurnTraces` and `traceMessage`, fake clock).
use codebot_runtime::redaction::Redactor;
use codebot_runtime::turn_traces::{TraceEvent, TurnTraces, trace_message};
use serde_json::{Value, json};

#[test]
fn turn_traces_match_ts() {
    let path = format!("{}/tests/fixtures/turn-traces.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let redactor = Redactor::new();
    let mut taken = 0;
    for (n, ops) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let mut traces = TurnTraces::new();
        for (i, op) in ops.as_array().unwrap().iter().enumerate() {
            let s = |k: &str| op[k].as_str().unwrap_or("").to_string();
            let why = format!("scenario {n} op {i} {op}");
            match op["op"].as_str().unwrap() {
                "begin" => traces.begin(&s("turnId"), &s("startedAt")),
                "observe" => {
                    let event: TraceEvent = serde_json::from_value(op["event"].clone()).unwrap();
                    traces.observe(&s("turnId"), &s("itemId"), &s("kind"), &event, &s("now"), &redactor);
                }
                "has" => assert_eq!(json!(traces.has_step_input(&s("turnId"), &s("itemId"))), op["ret"], "{why}"),
                "keep" => traces.keep_step_input(&s("turnId"), &s("itemId"), &op["parts"]),
                "takeInput" => {
                    let got = traces
                        .take_step_input(&s("turnId"), &s("itemId"))
                        .map(|(started, used)| match started {
                            Some(s) => json!({ "started": s, "usedBytes": used }),
                            None => json!({ "usedBytes": used }),
                        })
                        .unwrap_or(Value::Null);
                    assert_eq!(got, op["ret"], "{why}");
                }
                "bytes" => traces.add_detail_bytes(&s("turnId"), op["bytes"].as_u64().unwrap() as usize),
                "outcomes" => {
                    let got: Vec<Value> = traces
                        .tool_outcomes(&s("turnId"))
                        .into_iter()
                        .map(|(id, o)| json!([id, { "tool": o.tool, "result": o.result }]))
                        .collect();
                    assert_eq!(Value::Array(got), op["ret"], "{why}");
                }
                "take" => {
                    let got = traces.take(&s("turnId"), &s("endedAt")).unwrap_or(Value::Null);
                    if !got.is_null() {
                        taken += 1;
                    }
                    assert_eq!(got, op["ret"], "{why}");
                }
                "drop" => traces.drop_turn(&s("turnId")),
                other => panic!("op {other}"),
            }
        }
    }
    assert!(taken > 50, "traces taken: {taken}");
    for m in all["messages"].as_array().unwrap() {
        let list = m["messages"].as_array().unwrap();
        assert_eq!(trace_message(list, "t1").map(|i| json!(i)).unwrap_or(Value::Null), m["ret"], "{m}");
    }
}
