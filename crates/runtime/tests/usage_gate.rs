//! Replays `tests/fixtures/usage-gate.json`: random traces of the real `UsageLimitGate` under a fake clock
//! (`tools/record-usage-gate.ts`). After every op the hook calls (effects) and all the reads of the gate must match.
use codebot_runtime::usage_limit_gate::{Agent, Effect, LimitKey, UsageLimitGate, num};
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/usage-gate.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

fn agents_of(v: &Value) -> Vec<Agent> {
    v.as_array().unwrap().iter().map(Agent::from_json).collect()
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn model_of(op: &Value) -> Option<String> {
    opt_str(op, "model")
}

fn limits_json(list: Vec<LimitKey>) -> Value {
    Value::Array(
        list.into_iter()
            .map(|k| {
                let mut o = json!({ "provider": k.provider, "model": k.model });
                if let Some(a) = k.account_id {
                    o["providerAccountId"] = json!(a);
                }
                o
            })
            .collect(),
    )
}

/// The same questions the recorder asks after every op, in the same order.
fn queries(gate: &UsageLimitGate, agents: &[Agent]) -> Value {
    let mut q: Vec<Value> = Vec::new();
    for a in agents {
        q.push(json!(gate.may_drain(&a.id)));
        q.push(json!(gate.passes_over(&a.id)));
        q.push(json!(gate.may_try(&a.id)));
        q.push(json!(gate.failure_key(&a.id, None)));
        q.push(json!(gate.failure_key(&a.id, Some("m2"))));
    }
    q.push(json!(gate.may_drain("nobody")));
    q.push(json!(gate.passes_over("nobody")));
    q.push(json!(gate.may_try("nobody")));
    q.push(json!(gate.failure_key("nobody", None)));
    let mut keys = Vec::new();
    for provider in ["codex", "claude"] {
        for acc in [None, Some("acc1")] {
            for model in ["m1", "m2"] {
                keys.push(LimitKey::new(provider, acc, model));
            }
        }
    }
    for k in &keys {
        q.push(json!(gate.is_limited(k)));
        q.push(json!(gate.return_pending(k)));
        q.push(json!(gate.is_failed(k)));
        q.push(json!(gate.is_spent(k)));
    }
    let wait = |list: &[LimitKey]| gate.backup_wait_end(list).map_or(Value::Null, num);
    q.push(wait(&[]));
    q.push(wait(&keys));
    q.push(wait(&keys[..3]));
    q.push(wait(&keys[3..5]));
    q.push(Value::Array(gate.limited_agents().into_iter().map(|(id, at)| json!({ "agentId": id, "resetsAt": at.map_or(Value::Null, num) })).collect()));
    q.push(limits_json(gate.limited_models()));
    q.push(limits_json(gate.failed_models()));
    Value::Array(q)
}

fn effects_json(list: &[Effect]) -> Value {
    Value::Array(list.iter().map(Effect::to_json).collect())
}

#[test]
fn traces_match_ts_under_fake_clock() {
    let all = fixture();
    let mut ops_checked = 0;
    let mut effects_checked = 0;
    for trace in all["traces"].as_array().unwrap() {
        let seed = &trace["seed"];
        let mut gate = UsageLimitGate::new();
        let mut agents = agents_of(&trace["start"]["agents"]);
        gate.set_now(trace["start"]["now"].as_f64().unwrap());
        gate.set_agents(agents.clone());
        let mut expected_queries = trace["start"]["queries"].clone();
        assert_eq!(queries(&gate, &agents), expected_queries, "seed {seed}: start");
        for (n, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let at = format!("seed {seed} op {n} {}", op["op"]);
            if let Some(list) = op.get("agents") {
                agents = agents_of(list);
                gate.set_agents(agents.clone());
            }
            gate.set_now(op["before"].as_f64().unwrap());
            let kind = op["op"].as_str().unwrap();
            let agent = opt_str(op, "agentId").unwrap_or_default();
            let model = model_of(op);
            let account = opt_str(op, "accountId");
            let mut ret = Value::Null;
            let effects = match kind {
                "failed" => gate.failed(&agent, model.as_deref(), op["resetDelayMs"].as_f64(), op["spent"].as_bool().unwrap(), op["refused"].as_bool().unwrap(), op["notOffered"].as_bool().unwrap()),
                "notOffered" => gate.not_offered(&agent, model.as_deref()),
                "reached" => gate.reached(&agent, op["resetsAt"].as_f64(), model.as_deref()),
                "completed" => gate.completed(&agent, model.as_deref()),
                "accountReset" => gate.account_reset(op["provider"].as_str().unwrap(), account.as_deref()),
                "credentialChanged" => gate.credential_changed(op["provider"].as_str().unwrap(), account.as_deref()),
                "retry" => {
                    gate.retry(&agent);
                    vec![]
                }
                "chosen" => {
                    gate.chosen(&agent, &LimitKey::from_json(&op["limit"]));
                    vec![]
                }
                "tryStarted" => {
                    gate.try_started(&agent);
                    vec![]
                }
                "returnConfirmed" => {
                    let (confirmed, effects) = gate.return_confirmed(&LimitKey::from_json(&op["limit"]));
                    ret = json!(confirmed);
                    effects
                }
                "advance" => gate.advance_to(op["to"].as_f64().unwrap()),
                "resolve" => {
                    let usage = if op["usage"].is_null() || op["usage"] == "fail" { None } else { Some(&op["usage"]) };
                    gate.read_done(op["id"].as_u64().unwrap(), usage)
                }
                "setAgents" => vec![],
                "dispose" => gate.dispose(),
                other => panic!("unknown op {other}"),
            };
            assert_eq!(effects_json(&effects), op["effects"], "{at}: effects");
            assert_eq!(ret, op["ret"], "{at}: return value");
            assert_eq!(gate.now(), op["now"].as_f64().unwrap(), "{at}: clock");
            if let Some(q) = op.get("queries") {
                expected_queries = q.clone();
            }
            assert_eq!(queries(&gate, &agents), expected_queries, "{at}: queries");
            ops_checked += 1;
            effects_checked += effects.len();
        }
    }
    assert!(ops_checked > 1_400, "{ops_checked}");
    assert!(effects_checked > 1_000, "{effects_checked}");
}

#[test]
fn service_entry_runs_the_gate() {
    let service = codebot_runtime::service::RuntimeService::new();
    let agents = json!([{ "id": "a", "provider": "codex", "model": "m1" }]);
    let t0 = 1_700_000_000_000u64;
    let got = service.call("runtime:usageLimitGate.failed", &json!({ "agents": agents, "now": t0, "agentId": "a" })).unwrap();
    assert_eq!(got["effects"], json!([{ "h": "snapshot" }]));
    let key = json!({ "provider": "codex", "accountId": null, "model": "m1" });
    assert_eq!(service.call("runtime:usageLimitGate.isFailed", &json!({ "limit": key })).unwrap()["result"], json!(true));
    let got = service.call("runtime:usageLimitGate.advance", &json!({ "to": t0 + 700_000 })).unwrap();
    assert_eq!(got["effects"][0], json!({ "h": "snapshot" }));
    assert_eq!(service.call("runtime:usageLimitGate.isFailed", &json!({ "limit": key })).unwrap()["result"], json!(false));
}
