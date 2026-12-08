//! Replays fixtures recorded from the TypeScript originals (`tools/record-fixtures.ts`).
use codebot_runtime::context_budget::*;
use codebot_runtime::plan_continuation::*;
use codebot_runtime::usage_pricing::*;
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

fn s(v: &Value) -> Option<&str> {
    v.as_str()
}

#[test]
fn heuristics_match_ts() {
    let cases = fixture("heuristics.json");
    let cases = cases.as_array().unwrap();
    assert!(cases.len() > 1000);
    let mut bad = Vec::new();
    for case in cases {
        let text = s(&case["text"]);
        let got = (
            waits_for_user(text),
            promises_work(text),
            {
                let mut pc = PlanContinuation::new(5);
                let ids = vec!["d".to_string()];
                let out = pc.consider(&ConsiderInput {
                    agent_id: "a",
                    task_id: None,
                    delivery_ids: &ids,
                    plan: None,
                    earlier_plan: None,
                    answer: text,
                    finish_check: None,
                    next_step: None,
                });
                matches!(out, Some(Consider::Continue { kind: ContinuationKind::NextStep, .. }))
            },
        );
        let want = (
            case["waitsForUser"].as_bool().unwrap(),
            case["promisesWork"].as_bool().unwrap(),
            case["nextStep"].as_bool().unwrap(),
        );
        if got != want {
            bad.push(format!("{:?}: got {got:?} want {want:?}", text));
        }
    }
    for key in ["waitsForUser", "promisesWork", "nextStep"] {
        assert!(cases.iter().filter(|c| c[key].as_bool() == Some(true)).count() > 50, "{key} has too few true cases");
        assert!(cases.iter().filter(|c| c[key].as_bool() == Some(false)).count() > 50, "{key} has too few false cases");
    }
    assert!(bad.is_empty(), "{} mismatches, first: {:#?}", bad.len(), &bad[..bad.len().min(15)]);
}

fn plan_of(v: &Value) -> Option<Plan> {
    if v.is_null() {
        None
    } else {
        Some(serde_json::from_value(v.clone()).expect("plan"))
    }
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn to_value<T: serde::Serialize>(v: Option<T>) -> Value {
    v.map_or(Value::Null, |x| serde_json::to_value(x).unwrap())
}

#[test]
fn plan_continuation_traces_match_ts() {
    let traces = fixture("plan_traces.json");
    let mut checked = 0;
    for (t, trace) in traces.as_array().unwrap().iter().enumerate() {
        let mut pc = PlanContinuation::new(trace["limit"].as_i64().unwrap());
        for (i, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let a = &op["args"];
            let agent = s(&a["agentId"]).unwrap_or("");
            let task = s(&a["taskId"]);
            let got: Value = match s(&op["op"]).unwrap() {
                "consider" => {
                    let delivery = ids(&a["deliveryIds"]);
                    let (plan, earlier) = (plan_of(&a["plan"]), plan_of(&a["earlierPlan"]));
                    let finish_check = match s(&a["finishCheck"]) {
                        Some("no") => Some(FinishCheckMode::No),
                        Some("allowed") => Some(FinishCheckMode::Allowed),
                        Some("only") => Some(FinishCheckMode::Only),
                        _ => None,
                    };
                    to_value(pc.consider(&ConsiderInput {
                        agent_id: agent,
                        task_id: task,
                        delivery_ids: &delivery,
                        plan: plan.as_ref(),
                        earlier_plan: earlier.as_ref(),
                        answer: s(&a["answer"]),
                        finish_check,
                        next_step: a["nextStep"].as_bool(),
                    }))
                }
                "afterFinishCheck" => to_value(pc.after_finish_check(agent, task, s(&a["gap"]).unwrap())),
                "waitsForCheck" => Value::Bool(pc.waits_for_check(agent, task)),
                name @ ("afterFailedCompaction" | "afterProviderExit") => {
                    let delivery = ids(&a["deliveryIds"]);
                    let (plan, earlier) = (plan_of(&a["plan"]), plan_of(&a["earlierPlan"]));
                    let input = FailureInput {
                        agent_id: agent,
                        task_id: task,
                        delivery_ids: &delivery,
                        plan: plan.as_ref(),
                        earlier_plan: earlier.as_ref(),
                    };
                    to_value(if name == "afterFailedCompaction" { pc.after_failed_compaction(&input) } else { pc.after_provider_exit(&input) })
                }
                "claim" => to_value(pc.claim(agent, task, s(&a["deliveryId"]).unwrap(), a["othersQueued"].as_bool().unwrap())),
                "cancel" => {
                    if a["all"].as_bool().unwrap() {
                        pc.cancel(agent, None);
                    } else {
                        pc.cancel(agent, Some(s(&a["taskIdGiven"])));
                    }
                    Value::Null
                }
                other => panic!("unknown op {other}"),
            };
            assert_eq!(got, op["result"], "trace {t} op {i} {} {a}", op["op"]);
            checked += 1;
        }
    }
    assert!(checked > 5000, "{checked}");
}

#[test]
fn budget_traces_match_ts() {
    let traces = fixture("budget_traces.json");
    let caps = Some(ClientCaps { mode: CompactionMode::Request, compacts_on_demand: false });
    let mut checked = 0;
    for (t, trace) in traces.as_array().unwrap().iter().enumerate() {
        let mut cb = ContextBudget::new();
        for (i, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let thread = s(&op["thread"]).unwrap();
            let name = s(&op["op"]).unwrap();
            let got: Option<Value> = match name {
                "updateBudget" => {
                    cb.update_budget(thread, op["used"].as_f64(), op["window"].as_f64());
                    None
                }
                "observeUsage" => {
                    cb.observe_usage(
                        thread,
                        UsageDisplay {
                            used_tokens: op["used"].as_f64().unwrap(),
                            window_tokens: op["window"].as_f64().unwrap(),
                            native_managed: false,
                            auto_compact_at: None,
                            estimated: false,
                        },
                    );
                    None
                }
                "retrying" => Some(Value::Bool(cb.retrying(thread))),
                "expectInput" => {
                    cb.expect_input(thread, op["characters"].as_f64().unwrap());
                    None
                }
                "repeatsCompaction" => Some(Value::Bool(cb.repeats_compaction(thread))),
                "usedPercent" => Some(cb.used_percent(thread).map_or(Value::Null, Value::from)),
                "contextInputCharacters" => Some(Value::from(cb.context_input_characters(thread))),
                "reserve" => Some(Value::Bool(cb.reserve("a1", thread, op["manual"].as_bool().unwrap(), s(&op["turnId"]), false, caps, true))),
                "claimTurn" => Some(Value::Bool(cb.claim_turn("a1", thread, "turn1"))),
                "markCompacted" => {
                    cb.mark_compacted(thread);
                    None
                }
                "finish" => {
                    cb.finish("a1", thread, s(&op["status"]) == Some("completed"));
                    None
                }
                "dropReservation" => {
                    cb.drop_reservation("a1", thread, "turn1");
                    None
                }
                "beginTurn" => {
                    cb.begin_turn(thread);
                    None
                }
                other => panic!("unknown op {other}"),
            };
            let errors: Vec<Value> = cb.take_errors().into_iter().map(Value::from).collect();
            if let Some(got) = got {
                // JS prints 120000 as a number; compare numerically.
                if got.is_number() {
                    assert_eq!(got.as_f64(), op["result"].as_f64(), "trace {t} op {i} {name}");
                } else {
                    assert_eq!(got, op["result"], "trace {t} op {i} {name}");
                }
            }
            assert_eq!(Value::Array(errors), op["errors"], "errors: trace {t} op {i} {name}");
            checked += 1;
        }
    }
    assert!(checked > 10_000, "{checked}");
}

#[test]
fn usage_pricing_matches_ts() {
    let cases = fixture("usage_pricing.json");
    let mut costs = 0;
    for case in cases.as_array().unwrap() {
        let provider = s(&case["provider"]).unwrap();
        let model = s(&case["model"]).unwrap();
        if s(&case["kind"]) == Some("inputPrice") {
            assert_eq!(input_price(provider, model), case["result"].as_f64(), "{provider}:{model}");
            continue;
        }
        let tokens: UsageTokens = serde_json::from_value(case["tokens"].clone()).unwrap();
        let got = estimate_usage_cost(provider, model, &tokens, case["last"].as_f64(), case["smallest"].as_f64(), s(&case["at"]).unwrap());
        let want_cost = case["result"]["cost"].as_f64();
        assert_eq!(got.cost.map(f64::to_bits), want_cost.map(f64::to_bits), "{case}");
        assert_eq!(got.basis.as_deref(), s(&case["result"]["basis"]), "{case}");
        costs += 1;
    }
    assert!(costs > 1000);
}

#[test]
fn limits_match_agent_service() {
    assert_eq!(AGENT_SERVICE_CONTINUATION_LIMIT, 5);
    assert_eq!(FINISH_CHECK_LIMIT, 3);
    assert_eq!(CONTEXT_COMPACTION_THRESHOLD, 0.65);
}
