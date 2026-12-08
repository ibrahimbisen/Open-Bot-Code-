//! Permission and elicitation requests of the ACP facade against what the TypeScript client asked
//! and answered for scripted agents (`tests/ts/record-acp-updates.ts`, cases with `$ask` steps).

use codebot_providers::acp_callbacks::*;
use codebot_providers::acp_flavor::custom_agent_flavor;
use codebot_providers::acp_turn::{TurnMapper, TurnOptions};
use serde_json::{Value, json};

fn replace_session(value: &Value, session: &str) -> Value {
    serde_json::from_str(&value.to_string().replace("$session", session)).unwrap()
}

fn normalize(mut params: Value) -> Value {
    if let Some(map) = params.as_object_mut()
        && map.contains_key("promptId")
    {
        map.insert("promptId".into(), json!("<id>"));
    }
    params
}

fn event(method: &str, params: Value, kind: &str) -> Value {
    json!({"event": kind, "method": method, "params": normalize(params)})
}

fn run(case: &Value) -> Vec<Value> {
    let mut mapper = TurnMapper::new(TurnOptions {
        thread_id: "<thread>".into(),
        turn_id: "<turn>".into(),
        flavor: custom_agent_flavor(case["command"].as_str().unwrap()),
        label: "fake".into(),
        config_options: Vec::new(),
        context_used: None,
        answer_optional: false,
    });
    // The TS request events carry the agent's own session id for elicitation (not normalised).
    let recorded_session = case["events"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e["params"]["sessionId"].as_str().map(str::to_string))
        .unwrap_or_else(|| "<thread>".into());
    let answers = &case["answers"];
    let mut out: Vec<Value> = Vec::new();
    for note in mapper.start() {
        out.push(event(&note.method, note.params, "notification"));
    }
    let mut chunks: Vec<Value> = Vec::new();
    for update in case["updates"].as_array().unwrap() {
        if let Some(ask) = update.get("$ask") {
            let params = replace_session(&ask["params"], &recorded_session);
            let name = ask["name"].as_str().unwrap();
            let method = ask["method"].as_str().unwrap();
            let reply = match method {
                "session/request_permission" => {
                    let id = params["toolCall"]["toolCallId"].as_str().unwrap();
                    let request = approval_request(
                        &Value::Object(params.as_object().unwrap().clone()),
                        &PermissionContext { turn_id: "<turn>", facts: mapper.tool_facts(id), cwd: Some("/w"), confine: false },
                    );
                    let mut request_params = request.params.clone();
                    request_params["threadId"] = json!("<thread>");
                    out.push(event(request.method, request_params, "request"));
                    permission_outcome(&params["options"], answers.get(request.method))
                }
                "elicitation/create" => {
                    let questions = elicitation_questions(&params);
                    let mut with_questions = params.as_object().unwrap().clone();
                    with_questions.insert("questions".into(), Value::Array(questions));
                    let request = user_input_request("session/elicitation", &Value::Object(with_questions), params["sessionId"].as_str(), "<turn>");
                    let mut request_params = request.clone();
                    request_params["threadId"] = json!("<thread>");
                    out.push(event("item/tool/requestUserInput", request_params, "request"));
                    let result = answers.get("item/tool/requestUserInput").cloned().unwrap_or_else(|| json!({}));
                    elicitation_response(&params, &result)
                }
                other => panic!("unknown ask {other}"),
            };
            let text = format!("{name}: {}\n", reply);
            chunks.push(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}));
            for note in mapper.update(chunks.last().unwrap()) {
                out.push(event(&note.method, note.params, "notification"));
            }
        } else {
            for note in mapper.update(update) {
                out.push(event(&note.method, note.params, "notification"));
            }
        }
    }
    for note in mapper.finish_response(&case["result"]) {
        out.push(event(&note.method, note.params, "notification"));
    }
    out
}

#[test]
fn permission_and_elicitation_match_the_ts_client() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-updates.cases.json")).unwrap();
    let asking: Vec<&Value> = cases.iter().filter(|c| c["updates"].to_string().contains("$ask")).collect();
    assert!(asking.len() >= 20, "{} cases", asking.len());
    let mut failures = Vec::new();
    for case in &asking {
        let got = run(case);
        let want: Vec<Value> = case["events"].as_array().unwrap().clone();
        if got != want {
            failures.push(format!("{}\n  want: {}\n  got:  {}", case["name"], Value::Array(want), Value::Array(got)));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), asking.len(), failures.join("\n"));
}
