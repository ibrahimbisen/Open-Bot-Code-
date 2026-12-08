//! The stateful `runtime:*` JSON entry gives the same answers as the TS classes: the recorded random traces are
//! replayed through `RuntimeService::call` (the path the adapter uses), not through the Rust types.
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

#[test]
fn plan_traces_through_service() {
    let traces = fixture("plan_traces.json");
    let mut checked = 0;
    for (t, trace) in traces.as_array().unwrap().iter().enumerate() {
        let service = RuntimeService::new();
        service.call("runtime:planContinuation.init", &json!({ "limit": trace["limit"] })).unwrap();
        for (i, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let name = op["op"].as_str().unwrap();
            let mut args = op["args"].clone();
            if name == "cancel" {
                // The recorder wrote `all` (no taskId given) or `taskIdGiven` (the lane's taskId, maybe null).
                args = if args["all"].as_bool().unwrap() { json!({ "agentId": args["agentId"] }) } else { json!({ "agentId": args["agentId"], "taskId": args["taskIdGiven"] }) };
            }
            let got = service.call(&format!("runtime:planContinuation.{name}"), &args).unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!(got, op["result"], "trace {t} op {i} {name} {args}");
            checked += 1;
        }
    }
    assert!(checked > 2000, "{checked}");
}

#[test]
fn budget_traces_through_service() {
    let traces = fixture("budget_traces.json");
    let client = json!({ "mode": "request", "compactsOnDemand": false });
    let mut checked = 0;
    for (t, trace) in traces.as_array().unwrap().iter().enumerate() {
        let service = RuntimeService::new();
        for (i, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let name = op["op"].as_str().unwrap();
            let thread = &op["thread"];
            let params = match name {
                "updateBudget" => json!({ "threadId": thread, "usedTokens": op["used"], "contextWindow": op["window"] }),
                "observeUsage" => json!({ "threadId": thread, "usedTokens": op["used"], "windowTokens": op["window"] }),
                "expectInput" => json!({ "threadId": thread, "characters": op["characters"] }),
                "reserve" => json!({ "agentId": "a1", "threadId": thread, "manual": op["manual"], "turnId": op["turnId"], "client": client, "rotatesSession": true }),
                "claimTurn" | "dropReservation" => json!({ "agentId": "a1", "threadId": thread, "turnId": "turn1" }),
                "finish" => json!({ "agentId": "a1", "threadId": thread, "completed": op["status"] == "completed" }),
                _ => json!({ "threadId": thread }),
            };
            let got = service.call(&format!("runtime:contextBudget.{name}"), &params).unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!(got["errors"], op["errors"], "errors: trace {t} op {i} {name}");
            if let Some(want) = op.get("result") {
                match (got["result"].as_f64(), want.as_f64()) {
                    (Some(a), Some(b)) => assert_eq!(a, b, "trace {t} op {i} {name}"),
                    _ => assert_eq!(&got["result"], want, "trace {t} op {i} {name}"),
                }
            }
            checked += 1;
        }
    }
    assert!(checked > 3000, "{checked}");
}

#[test]
fn state_lives_in_the_service() {
    let service = RuntimeService::new();
    let consider = json!({ "agentId": "a", "taskId": null, "deliveryIds": ["d"], "plan": { "steps": [{ "text": "Write tests", "status": "pending" }] }, "earlierPlan": null, "answer": "Done." });
    let first = service.call("runtime:planContinuation.consider", &consider).unwrap();
    assert_eq!(first["kind"], "plan");
    assert_eq!(service.call("runtime:planContinuation.claim", &json!({ "agentId": "a", "taskId": null, "deliveryId": "d", "othersQueued": false })).unwrap().as_str().map(|p| p.contains("Write tests")), Some(true));
    // The claim does not consume the chain: another service instance knows nothing about it.
    let other = RuntimeService::new();
    assert_eq!(other.call("runtime:planContinuation.claim", &json!({ "agentId": "a", "taskId": null, "deliveryId": "d", "othersQueued": false })).unwrap(), Value::Null);
}
