//! Conformance of the pure ACP helpers (config mapping, slash rows, flavors) against outputs recorded
//! from the TypeScript code (`tests/ts/record-acp-helpers.ts`).

use codebot_providers::acp_config::*;
use codebot_providers::acp_flavor::*;
use codebot_providers::acp_slash::decode_acp_available_commands;
use serde_json::{json, Value};
use std::collections::HashMap;

fn cases() -> Value {
    let text = include_str!("fixtures/acp-helpers.cases.json");
    serde_json::from_str(text).expect("fixture json")
}

fn categories(value: &Value) -> Vec<String> {
    match value.as_array() {
        Some(list) => list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        None => EFFORT_CATEGORIES.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn flavor_of(name: &str) -> Flavor {
    match name {
        "default" => Flavor::Default,
        "cline" => Flavor::Cline,
        "copilot" => Flavor::Copilot,
        "grok" => Flavor::Grok,
        "hermes" => Flavor::Hermes,
        "cursor" => Flavor::Cursor,
        "kimi" => Flavor::Kimi,
        "devin" => Flavor::Devin,
        "mistral" => Flavor::Mistral,
        "opencode" => Flavor::OpenCode,
        _ => unreachable!("flavor {name}"),
    }
}

fn flavor_from_case(case: &Value) -> Flavor {
    match case["command"].as_str() {
        Some(command) => custom_agent_flavor(command),
        None => flavor_of(case["flavor"].as_str().unwrap()),
    }
}

fn request(error: &Value) -> RequestError {
    RequestError::new(error["code"].as_i64().unwrap(), error["message"].as_str().unwrap(), error.get("data").cloned())
}

#[test]
fn models_and_current_model_match_ts() {
    for case in cases()["models"].as_array().unwrap() {
        let cats = categories(&case["effortCategories"]);
        let refs: Vec<&str> = cats.iter().map(String::as_str).collect();
        let models = models_from_session_setup(&case["response"], &refs);
        assert_eq!(serde_json::to_value(&models).unwrap(), case["models"], "models: {}", case["name"]);
        let current = current_model_from_session_setup(&case["response"]);
        assert_eq!(json!(current), case["current"], "current: {}", case["name"]);
    }
}

#[test]
fn settings_snapshot_matches_ts() {
    for case in cases()["settings"].as_array().unwrap() {
        let cats = categories(&case["effortCategories"]);
        let refs: Vec<&str> = cats.iter().map(String::as_str).collect();
        let options = case["options"].as_array().unwrap();
        assert_eq!(session_settings_snapshot(options, &refs), case["snapshot"], "settings: {}", case["name"]);
    }
}

#[test]
fn effort_names() {
    assert_eq!(normalize_effort("Extra-High").as_deref(), Some("xhigh"));
    assert_eq!(normalize_effort("off").as_deref(), Some("none"));
    assert_eq!(normalize_effort("bogus"), None);
    let values: Vec<String> = ["minimal", "high"].iter().map(|s| (*s).to_string()).collect();
    assert_eq!(effort_wire_value(&values, "low").as_deref(), Some("minimal"));
    assert_eq!(effort_wire_value(&values, "high").as_deref(), Some("high"));
    assert_eq!(effort_wire_value(&values, "max"), None);
}

#[test]
fn slash_rows_match_ts() {
    for case in cases()["slash"].as_array().unwrap() {
        if let Some(count) = case["generate"].as_u64() {
            let value: Vec<Value> = (0..count).map(|i| json!({ "name": format!("c{i}") })).collect();
            let rows = decode_acp_available_commands(&Value::Array(value));
            assert_eq!(rows.len() as u64, case["rows"]["count"].as_u64().unwrap());
            assert_eq!(json!(rows[0].name), case["rows"]["first"]);
            assert_eq!(json!(rows.last().unwrap().name), case["rows"]["last"]);
            continue;
        }
        let rows = decode_acp_available_commands(&case["value"]);
        assert_eq!(serde_json::to_value(&rows).unwrap(), case["rows"], "slash: {}", case["name"]);
    }
}

#[test]
fn flavor_tables_and_predicates_match_ts() {
    let all = cases();
    let errors = all["errors"].as_array().unwrap();
    let samples: Vec<&str> = all["regexSamples"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
    for case in all["flavors"].as_array().unwrap() {
        let name = case["flavor"].as_str().unwrap();
        let flavor = flavor_from_case(case);
        for (key, expected) in case["flags"].as_object().unwrap() {
            assert_eq!(&flavor_flag(flavor, key), expected, "{name} flag {key}");
        }
        for (key, expected) in case["values"].as_object().unwrap() {
            assert_eq!(&flavor_value(flavor, key), expected, "{name} value {key}");
        }
        for (key, expected) in case["regexes"].as_object().unwrap() {
            match (flavor_regex(flavor, key), expected.as_array()) {
                (None, None) => {}
                (Some(re), Some(hits)) => {
                    let got: Vec<Value> = samples.iter().map(|s| json!(re.is_match(s))).collect();
                    assert_eq!(&got, hits, "{name} regex {key}");
                }
                other => panic!("{name} regex {key}: {other:?}"),
            }
        }
        for (index, row) in case["errors"].as_array().unwrap().iter().enumerate() {
            let err = request(&errors[index]);
            let fe = FlavorError::Request(&err);
            let label = format!("{name} / {}", row["name"]);
            let b = |key: &str| row[key].as_bool().unwrap_or(false);
            assert_eq!(json!(session_not_found(flavor, &err, "s1")), row["sessionNotFound"], "{label} sessionNotFound");
            assert_eq!(refuses_until_restart(flavor, &fe), b("refusesUntilRestart"), "{label} refuses");
            assert_eq!(lost_server_until_restart(flavor, &fe), b("lostServerUntilRestart"), "{label} lost");
            assert_eq!(server_lost(flavor, &fe), b("serverLost"), "{label} serverLost");
            assert_eq!(session_busy(flavor, &fe), b("sessionBusy"), "{label} busy");
            assert_eq!(session_still_active(flavor, &fe), b("sessionStillActive"), "{label} active");
            assert_eq!(config_conflict(flavor, &fe), b("configConflict"), "{label} conflict");
            assert_eq!(stale_session(flavor, &fe), b("staleSession"), "{label} stale");
            assert_eq!(still_starting(flavor, &fe), b("stillStarting"), "{label} starting");
            assert_eq!(model_set_unsaved(flavor, &err), b("modelSetUnsaved"), "{label} modelSetUnsaved");
            assert_eq!(config_set_unsaved(flavor, &err), b("configSetUnsaved"), "{label} configSetUnsaved");
            assert_eq!(json!(sign_in_unusable(flavor, &err)), row["signInUnusable"], "{label} signInUnusable");
            assert_eq!(json!(failure_cause(flavor, &fe, "")), row["failureCause"], "{label} failureCause");
        }
        if !case["lostTurns"].is_null() {
            let rows: Vec<Value> = samples.iter().map(|s| { let (a, b) = hermes_lost_turns(s); json!([a, b]) }).collect();
            assert_eq!(Value::Array(rows), case["lostTurns"]["refusal"], "{name} lostTurns");
            assert_eq!(json!(hermes_discard_args("s9")), case["lostTurns"]["discard"]);
        }
        if let Some(runs) = case["promptRun"].as_array() {
            let inputs = [json!({"_meta": {"cognition.ai/userMessageId": "u1"}}), json!({"_meta": {"cognition.ai/userMessageId": 3}}), json!({})];
            let got: Vec<Value> = inputs.iter().map(|r| json!(prompt_run(flavor, r))).collect();
            assert_eq!(&got, runs, "{name} promptRun");
        }
        if let Some(usage) = case["promptUsage"].as_array() {
            let inputs = [json!({"_meta": {"usage": {"in": 1}}}), json!({"_meta": {"usage": 3}}), json!({})];
            let got: Vec<Value> = inputs.iter().map(|r| json!(prompt_usage(flavor, r))).collect();
            assert_eq!(&got, usage, "{name} promptUsage");
        }
        if let Some(missing) = case["loadInsteadOfResume"].as_array() {
            let inputs = [json!({"modes": null}), json!({"modes": {"a": 1}}), json!({})];
            let got: Vec<Value> = inputs.iter().map(|r| json!(load_instead_of_resume_missing(r))).collect();
            assert_eq!(&got, missing, "{name} loadInsteadOfResume");
        }
        if let Some(turns) = case["unsentTaskTurns"].as_array() {
            let inputs = [("12:abc", json!({"run_in_background": true})), ("12:abc", json!({"task_id": "t"})), ("12:abc", json!({"x": 1})), ("abc", json!({"run_in_background": true})), ("1:", Value::Null)];
            let got: Vec<Value> = inputs.iter().map(|(id, input)| json!([kimi_starts_task(id, input), kimi_tool_call_key(id)])).collect();
            assert_eq!(&got, turns, "{name} unsentTaskTurns");
        }
        for note in case["notifications"].as_array().unwrap() {
            let (method, params) = (note["method"].as_str().unwrap(), &note["params"]);
            let retry = retry_notice(flavor, method, params).map(|r| json!({"sessionId": r.session_id, "attempt": r.attempt, "maxAttempts": r.max_attempts, "unreachable": r.unreachable}));
            assert_eq!(retry.unwrap_or(Value::Null), note["retryNotice"], "{name} retryNotice {method}");
            let failure = mcp_server_failure(flavor, method, params).map(|r| json!({"sessionId": r.session_id, "name": r.name, "reason": r.reason}));
            assert_eq!(failure.unwrap_or(Value::Null), note["mcpServerFailure"], "{name} mcpServerFailure {method}");
            let reply = reply_event(flavor, method, params).map(|r| json!({"sessionId": r.session_id, "reply": r.reply, "failure": r.failure}));
            assert_eq!(reply.unwrap_or(Value::Null), note["replyEvent"], "{name} replyEvent {method}");
        }
        if let Some(updates) = case["retryUpdate"].as_array() {
            let inputs = [
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": 3, "error": {"type": "provider.transport"}}}}),
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": 0, "error": {"type": "provider.timeout"}}}}),
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": 1, "error": {"type": "unknown_thing"}}}}),
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": 2, "error": {"type": "provider.internal", "message": "Out of memory!"}}}}),
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": 4, "error": {"type": "provider.internal", "message": "boom"}}}}),
                json!({"sessionUpdate": "session_info_update", "_meta": {"opencode/retry": {"attempt": "4", "error": {"type": "provider.internal"}}}}),
                json!({"sessionUpdate": "agent_message_chunk", "_meta": {}}),
            ];
            assert_eq!(inputs.len(), updates.len());
            for (input, expected) in inputs.iter().zip(updates) {
                let got = retry_update(flavor, input).map(|(attempt, cause)| json!({"attempt": attempt, "cause": cause}));
                assert_eq!(got.unwrap_or(Value::Null), *expected, "{name} retryUpdate");
            }
        }
    }
}

#[test]
fn flavor_messages_match_ts() {
    let all = cases();
    let details = ["plain", "Add a payment method to continue", "x missing_finish_reason y", "\"thinking.type.enabled\" is not supported for this model", "exceeded your monthly quota"];
    let hermes = |details: &str| RequestError::new(-32603, "m", Some(json!({"details": details})));
    let extra = [
        hermes("admitted_turn_failed"),
        hermes("Gateway disconnected"),
        hermes("invalid_params"),
        RequestError::new(-32603, "RetriableError: [aborted] z", None),
    ];
    let cause_errors = [
        RequestError::new(-32603, "m", Some(json!({"details": "admitted_turn_failed", "failure_reason": "billing"}))),
        RequestError::new(-32603, "m", Some(json!({"details": "admitted_turn_failed", "failure_reason": "timeout"}))),
        RequestError::new(-32603, "m", Some(json!({"details": "admitted_turn_failed", "failure_reason": "overloaded"}))),
        RequestError::new(-32603, "You have exceeded your monthly quota", None),
        RequestError::new(-32603, "RetriableError: [unavailable] z", None),
    ];
    let names = &all["flavors"].as_array().unwrap().iter().map(flavor_from_case).collect::<Vec<_>>();
    for (case, flavor) in all["messages"].as_array().unwrap().iter().zip(names) {
        let name = case["flavor"].as_str().unwrap();
        let flavor = *flavor;
        let plain = FlavorError::Other("e");
        if let Some(rows) = case["turnFailure"].as_array()
            && flavor != Flavor::OpenCode
        {
            {
                let mut got: Vec<Value> = details.iter().map(|d| json!(turn_failure(flavor, &plain, d, "Prov"))).collect();
                got.push(json!(turn_failure(flavor, &FlavorError::Refusal, "d", "Prov")));
                for e in &extra {
                    got.push(json!(turn_failure(flavor, &FlavorError::Request(e), "d", "Prov")));
                }
                // Copilot and Cursor name themselves; compare after the provider name the TS test client used.
                assert_eq!(&got, rows, "{name} turnFailure");
            }
        }
        if let Some(rows) = case["emptyAnswer"].as_array() {
            let inputs = [(false, false, false), (false, true, false), (false, false, true)];
            let got: Vec<Value> = inputs.iter().map(|(r, a, p)| json!(empty_answer_failure(flavor, *r, *a, *p, "Prov"))).collect();
            assert_eq!(&got, rows, "{name} emptyAnswer");
        }
        assert_eq!(json!(no_models_after_retry(flavor)), case["noModelsAfterRetry"], "{name} noModels");
        if let Some(rows) = case["failureCause"].as_array() {
            let mut got = vec![json!(failure_cause(flavor, &FlavorError::Other("x"), "")), json!(failure_cause(flavor, &FlavorError::Refusal, ""))];
            for e in &cause_errors {
                got.push(json!(failure_cause(flavor, &FlavorError::Request(e), "")));
            }
            assert_eq!(&got, rows, "{name} failureCause list");
        }
    }
}

#[test]
fn replies_and_small_helpers_match_ts() {
    let all = cases();
    let q = |id: &str, text: &str| (id.to_string(), text.to_string());
    let answers: HashMap<String, Vec<String>> = HashMap::from([
        ("q1".into(), vec!["A".into()]),
        ("q2".into(), vec!["B".into(), "C".into()]),
        ("q3".into(), vec![]),
    ]);
    assert_eq!(grok_user_questions_reply(&[q("q1", "Which?"), q("q2", "Two?"), q("q3", "None?")], &answers), all["replies"]["userQuestions"]);
    assert_eq!(grok_user_questions_reply(&[q("q1", "Which?")], &HashMap::new()), all["replies"]["userQuestionsNone"]);
    let plan: Vec<Value> = [Some(""), None, Some("Approve"), Some("x")].iter().map(|a| grok_plan_reply(*a)).collect();
    assert_eq!(Value::Array(plan), all["replies"]["plan"]);
    for row in all["shown"].as_array().unwrap() {
        assert_eq!(json!(shown_failure_detail(row["text"].as_str().unwrap())), row["out"]);
    }
    for (index, row) in all["openCode"].as_array().unwrap().iter().enumerate() {
        let err = request(&all["errors"][index]);
        let fe = FlavorError::Request(&err);
        assert_eq!(is_open_code_starting(&fe), row["starting"].as_bool().unwrap(), "{}", row["name"]);
        assert_eq!(is_open_code_internal_failure(&fe), row["internal"].as_bool().unwrap(), "{}", row["name"]);
    }
}

#[test]
fn authentication_errors_match_ts() {
    use codebot_providers::acp_failure::is_authentication_text;
    let cases: Value = serde_json::from_str(include_str!("fixtures/acp-auth.cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        assert_eq!(is_authentication_text(text), case["auth"].as_bool().unwrap(), "text {text:?}");
    }
}
