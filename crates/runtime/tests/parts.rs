//! Replays `tests/fixtures/parts.json` (recorded by `tools/record-parts.ts` from the real TS code):
//! TurnSlots.mayStart, steerNoteFor, agent-waits pure parts, UsageReadGate traces.
use codebot_runtime::read_gate::ReadGate;
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/parts.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

fn call(name: &str, params: Value) -> Value {
    RuntimeService::new().call(&format!("runtime:{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn turn_slots_match_ts() {
    let all = fixture();
    let mut checked = 0;
    for scenario in all["slots"].as_array().unwrap() {
        for query in scenario["queries"].as_array().unwrap() {
            let got = call(
                "queues.turnSlotsMayStart",
                json!({ "limit": scenario["limit"], "lanes": scenario["lanes"], "running": scenario["running"], "waiting": scenario["waiting"], "heads": scenario["heads"], "lane": query["lane"] }),
            );
            assert_eq!(got, query["result"], "lane {} in {scenario}", query["lane"]);
            checked += 1;
        }
    }
    assert!(checked > 1500, "{checked}");
}

#[test]
fn steer_notes_match_ts() {
    for case in fixture()["steer"].as_array().unwrap() {
        let got = call("queues.steerNoteFor", json!({ "provider": case["provider"], "senderKind": case["senderKind"], "text": case["text"] }));
        assert_eq!(got, case["result"], "{case}");
    }
}

#[test]
fn waits_prompt_text_matches_ts() {
    for case in fixture()["promptTexts"].as_array().unwrap() {
        let got = call("waits.wokenPromptText", json!({ "waits": case["waits"] }));
        assert_eq!(got, case["result"], "{case}");
    }
}

#[test]
fn wake_choice_matches_ts() {
    let cases = fixture()["wakes"].as_array().unwrap().clone();
    let mut with_chats = 0;
    for case in &cases {
        let got = call(
            "waits.wakeForRun",
            json!({ "waitId": case["waitId"], "runTaskId": case["runTaskId"], "candidates": case["candidates"], "taskIsSide": case["taskIsSide"] }),
        );
        assert_eq!(got["inRun"], case["result"]["woken"], "{case}");
        assert_eq!(got["inRequestChats"], case["result"]["inRequestChats"], "{case}");
        if !got["inRequestChats"].as_array().unwrap().is_empty() {
            with_chats += 1;
        }
    }
    assert!(with_chats > 5, "the fixture must reach the request-chat branch: {with_chats}");
}

#[test]
fn wait_tool_results_match_ts() {
    for case in fixture()["toolResults"].as_array().unwrap() {
        let got = match case["kind"].as_str().unwrap() {
            "await" => call("waits.awaitEventResult", json!({ "wait": case["wait"], "openWaits": case["openWaits"], "limit": case["limit"], "waits": case["waits"], "limitError": case["limitError"] })),
            "list" => call("waits.listResult", json!({ "agentId": case["agentId"], "limit": case["limit"], "waits": case["waits"] })),
            "close" => call("waits.closeResult", json!({ "waitId": case["waitId"], "closed": case["waitId"] != "gone" })),
            other => panic!("{other}"),
        };
        assert_eq!(got, case["result"], "{case}");
    }
}

#[test]
fn read_gate_traces_match_ts() {
    let mut steps = 0;
    for (t, trace) in fixture()["gates"].as_array().unwrap().iter().enumerate() {
        let mut gate = ReadGate::new();
        for (i, op) in trace["ops"].as_array().unwrap().iter().enumerate() {
            let now = op["now"].as_f64().unwrap();
            let ok = op["outcome"] == "ok";
            let result = match op["op"].as_str().unwrap() {
                "run" => {
                    let mut asked = None;
                    let stale = op["staleAnswer"].as_bool().unwrap();
                    let ticket = gate.start_run(now, |read_at| {
                        asked = Some(read_at);
                        stale
                    });
                    // The TS code asks for staleness exactly when the interval is not over and nothing failed.
                    assert_eq!(asked, op["staleAsked"].as_f64(), "stale asked: trace {t} op {i}");
                    match ticket {
                        None => "kept",
                        Some(ticket) => {
                            if op["resetDuring"] == true {
                                gate.reset();
                            }
                            if ok {
                                gate.run_succeeded(ticket, now);
                                "read"
                            } else {
                                gate.failed(ticket, now);
                                "fail"
                            }
                        }
                    }
                }
                "unlessWaiting" => match gate.start_unless_waiting(now) {
                    None => "waiting",
                    Some(ticket) => {
                        if op["resetDuring"] == true {
                            gate.reset();
                        }
                        if ok {
                            gate.unless_waiting_succeeded(ticket);
                            "read"
                        } else {
                            gate.failed(ticket, now);
                            "fail"
                        }
                    }
                },
                "succeeded" => {
                    gate.succeeded(op["startedAt"].as_f64().unwrap(), now);
                    steps += 1;
                    continue;
                }
                "reset" => {
                    gate.reset();
                    steps += 1;
                    continue;
                }
                other => panic!("{other}"),
            };
            assert_eq!(result, op["result"].as_str().unwrap(), "trace {t} op {i}: {op}");
            steps += 1;
        }
    }
    assert!(steps > 1500, "{steps}");
}
