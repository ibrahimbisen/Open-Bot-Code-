//! Replays `tests/fixtures/cache-expiry.json` (real `CacheExpiryCompaction`, fake timers and clock).
use codebot_runtime::cache_expiry::{CacheExpiryCompaction, CacheExpiryPorts};
use serde_json::{Value, json};
use std::collections::HashMap;

struct Fake {
    tokens: HashMap<String, Option<f64>>,
    enabled: bool,
    now: f64,
    log: Vec<Value>,
}

impl CacheExpiryPorts for Fake {
    fn used_tokens(&mut self, id: &str) -> Option<f64> {
        let ret = self.tokens.get(id).copied().flatten();
        self.log.push(json!({ "k": "used", "id": id, "ret": ret.map(|v| v as i64) }));
        ret
    }
    fn start(&mut self, agent_id: &str, thread_id: &str) {
        self.log.push(json!({ "k": "start", "agentId": agent_id, "threadId": thread_id, "at": self.now as i64 }));
    }
    fn enabled(&mut self) -> bool {
        self.log.push(json!({ "k": "enabled", "ret": self.enabled }));
        self.enabled
    }
}

#[test]
fn cache_expiry_matches_ts() {
    let path = format!("{}/tests/fixtures/cache-expiry.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut starts = 0;
    for (n, sc) in all["scenarios"].as_array().unwrap().iter().enumerate() {
        let mut c = CacheExpiryCompaction::new(sc["delayMs"].as_f64());
        let tokens = sc["tokens"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64())).collect();
        let mut f = Fake { tokens, enabled: true, now: 1_000_000.0, log: vec![] };
        for (i, op) in sc["ops"].as_array().unwrap().iter().enumerate() {
            let s = |k: &str| op[k].as_str().unwrap_or("").to_string();
            f.log.clear();
            match op["op"].as_str().unwrap() {
                "idle" => {
                    f.now = op["now"].as_f64().unwrap();
                    let now = f.now;
                    c.idle(&mut f, now, &s("agentId"), &s("threadId"), op["ttlMs"].as_f64());
                }
                "cancel" => c.cancel(&s("threadId")),
                "forget" => c.forget_agent(&s("agentId")),
                "dispose" => c.dispose(),
                "enable" => f.enabled = op["enabled"].as_bool().unwrap(),
                "advance" => {
                    let target = op["target"].as_f64().unwrap();
                    while let Some(due) = c.next_due().filter(|d| *d <= target) {
                        f.now = f.now.max(due);
                        // TS fires one timer at a time at its due time.
                        let now = f.now;
                        c.fire_due(&mut f, now);
                    }
                    f.now = target;
                }
                "jump" => {
                    f.now = op["target"].as_f64().unwrap();
                    let now = f.now;
                    c.fire_due(&mut f, now);
                }
                other => panic!("op {other}"),
            }
            starts += f.log.iter().filter(|l| l["k"] == "start").count();
            assert_eq!(Value::Array(f.log.clone()), op["log"], "scenario {n} op {i} {op}");
        }
    }
    assert!(starts > 5, "starts: {starts}");
}
