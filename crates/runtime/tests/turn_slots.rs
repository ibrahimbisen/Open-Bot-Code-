//! Replays `tests/fixtures/turn-slots.json` (real `TurnSlots` with logging fakes): results and the whole read log.
use codebot_runtime::turn_slots::{Head, TurnSlotPorts, TurnSlots};
use serde_json::{Value, json};

struct Fake<'a> {
    sc: &'a Value,
    log: Vec<Value>,
}

impl TurnSlotPorts for Fake<'_> {
    fn limit(&mut self) -> Option<i64> {
        self.log.push(json!({ "k": "limit" }));
        self.sc["limit"].as_i64()
    }
    fn lanes(&mut self) -> Vec<String> {
        self.log.push(json!({ "k": "lanes" }));
        self.sc["lanes"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
    }
    fn is_running(&mut self, lane: &str) -> bool {
        self.log.push(json!({ "k": "running", "lane": lane }));
        self.sc["running"][lane].as_bool().unwrap()
    }
    fn is_waiting(&mut self, lane: &str) -> bool {
        self.log.push(json!({ "k": "waiting", "lane": lane }));
        self.sc["waiting"][lane].as_bool().unwrap()
    }
    fn head(&mut self, lane: &str) -> Option<Head> {
        self.log.push(json!({ "k": "head", "lane": lane }));
        let h = &self.sc["heads"][lane];
        (!h.is_null()).then(|| Head { person: h["sender"]["kind"] == "user", created_at: h["createdAt"].as_str().unwrap().to_string() })
    }
}

#[test]
fn turn_slots_match_ts() {
    let path = format!("{}/tests/fixtures/turn-slots.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (mut yes, mut no) = (0, 0);
    for (n, sc) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let mut slots = TurnSlots::new();
        for (i, step) in sc["steps"].as_array().unwrap().iter().enumerate() {
            let ids: Vec<&str> = step["ids"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            let mut f = Fake { sc, log: vec![] };
            let results: Vec<bool> = match step["kind"].as_str().unwrap() {
                "start" => vec![slots.may_start(&mut f, ids[0])],
                "round" => slots.round(&mut f, |s, p| ids.iter().map(|id| s.may_start(p, id)).collect()),
                _ => slots.round(&mut f, |s, p| {
                    ids.iter()
                        .enumerate()
                        .map(|(i, id)| if i == 1 { s.round(p, |s, p| s.may_start(p, id)) } else { s.may_start(p, id) })
                        .collect()
                }),
            };
            for r in &results {
                if *r { yes += 1 } else { no += 1 }
            }
            assert_eq!(json!(results), step["results"], "scenario {n} step {i}");
            assert_eq!(Value::Array(f.log), step["log"], "scenario {n} step {i}: reads");
        }
    }
    assert!(yes > 50 && no > 50, "{yes} {no}");
}
