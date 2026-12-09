//! Replays `tests/fixtures/start-retry.json` (RoutineStartRetry under a fake clock, recorded from the real class).
use codebot_runtime::start_retry::RoutineStartRetry;
use serde_json::{Value, json};

#[test]
fn traces_match_ts_under_fake_clock() {
    let path = format!("{}/tests/fixtures/start-retry.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let (mut ops_checked, mut retries) = (0, 0);
    for trace in all["traces"].as_array().unwrap() {
        let mut gate = RoutineStartRetry::new();
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("seed {} op {n} {}", trace["seed"], op["op"]);
            gate.set_now(op["before"].as_f64().unwrap());
            let text = |k: &str| op[k].as_str().unwrap_or("").to_string();
            let mut ret = Value::Null;
            let mut fired = Vec::new();
            match op["op"].as_str().unwrap() {
                "schedule" => ret = json!(gate.schedule(&text("deliveryId"), &text("agentId"), &text("provider"), op["repeatLast"].as_bool().unwrap())),
                "providerResumed" => gate.provider_resumed(&text("provider")),
                "forget" => gate.forget(&text("deliveryId")),
                "forgetAgent" => gate.forget_agent(&text("agentId")),
                "dispose" => gate.dispose(),
                "advance" => fired = gate.advance_to(op["to"].as_f64().unwrap()),
                other => panic!("{other}"),
            }
            assert_eq!(Value::Array(fired.iter().map(|r| r.to_json()).collect()), op["retries"], "{at}");
            assert_eq!(ret, op["ret"], "{at}");
            assert_eq!(gate.now(), op["now"].as_f64().unwrap(), "{at}");
            let mut q = Vec::new();
            for d in ["d1", "d2", "d3", "d4"] {
                for p in ["codex", "claude"] {
                    q.push(json!(gate.waiting(d, p)));
                }
            }
            for a in ["a", "b"] {
                q.push(json!(gate.agent_waits(a)));
            }
            assert_eq!(Value::Array(q), op["queries"], "{at}");
            ops_checked += 1;
            retries += fired.len();
        }
    }
    assert!(ops_checked >= 6_000 && retries > 100, "{ops_checked} {retries}");
}
