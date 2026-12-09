//! Replays `tests/fixtures/turn-core.json`: `continuesAfterProviderExit` (with `#planContinues` and `#mayContinue`) and
//! `isStreamingDelta` of the real `TurnLifecycle`. The fake ports answer from the recorded calls in order and the whole
//! call log must equal the TS one (so the order of the checks is covered).
use codebot_runtime::turn_core::{TurnDecisionPorts, continues_after_provider_exit, is_streaming_delta};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

struct Fake {
    returns: HashMap<String, VecDeque<Value>>,
    log: Vec<Value>,
}

impl Fake {
    fn call(&mut self, kind: &str, mut fields: Value) -> Value {
        let ret = self.returns.get_mut(kind).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("unexpected {kind}"));
        fields["k"] = json!(kind);
        fields["ret"] = ret.clone();
        self.log.push(fields);
        ret
    }
}

impl TurnDecisionPorts for Fake {
    fn plan_limit(&mut self) -> i64 {
        self.call("limit", json!({})).as_i64().unwrap()
    }
    fn answers_request_of(&mut self, agent_id: &str, message_id: &str) -> bool {
        self.call("answers", json!({ "agentId": agent_id, "messageId": message_id })).as_bool().unwrap()
    }
    fn turn_stopped(&mut self, agent_id: &str, task_id: Option<&str>, turn_id: &str) -> bool {
        self.call("stopped", json!({ "agentId": agent_id, "taskId": task_id, "turnId": turn_id })).as_bool().unwrap()
    }
    fn has_open_wait(&mut self, agent_id: &str, ids: &[String]) -> bool {
        self.call("openWait", json!({ "agentId": agent_id, "ids": ids })).as_bool().unwrap()
    }
    fn has_attention_for(&mut self, agent_id: &str) -> bool {
        self.call("attention", json!({ "agentId": agent_id })).as_bool().unwrap()
    }
    fn lane_queued_count(&mut self, agent_id: &str, task_id: Option<&str>) -> usize {
        usize::from(self.call("queued", json!({ "agentId": agent_id, "taskId": task_id })).as_bool().unwrap())
    }
    fn delivery_context(&mut self, delivery_id: &str) -> Option<Value> {
        Some(self.call("getDelivery", json!({ "id": delivery_id }))).filter(|v| !v.is_null())
    }
}

#[test]
fn turn_core_matches_ts() {
    let path = format!("{}/tests/fixtures/turn-core.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (mut yes, mut no) = (0, 0);
    for (n, sc) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let recorded = sc["log"].as_array().unwrap();
        let mut returns: HashMap<String, VecDeque<Value>> = HashMap::new();
        for e in recorded {
            returns.entry(e["k"].as_str().unwrap().to_string()).or_default().push_back(e["ret"].clone());
        }
        let mut fake = Fake { returns, log: vec![] };
        let ids: Vec<String> = sc["ids"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        let result = continues_after_provider_exit(&mut fake, sc["agentId"].as_str().unwrap(), sc["turnId"].as_str().unwrap(), &ids);
        assert_eq!(Value::Array(fake.log), sc["log"], "scenario {n}: calls");
        assert_eq!(json!(result), sc["result"], "scenario {n}: result");
        if result { yes += 1 } else { no += 1 }
    }
    assert!(yes > 5 && no > 5, "both outcomes covered: {yes} {no}");
    for d in all["deltas"].as_array().unwrap() {
        assert_eq!(json!(is_streaming_delta(d["method"].as_str().unwrap())), d["result"], "{}", d["method"]);
    }
}
