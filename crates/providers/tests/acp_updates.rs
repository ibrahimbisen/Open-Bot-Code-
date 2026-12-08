//! The ACP turn mapper against the events the TypeScript client emitted for the same scripted
//! `session/update` streams (`tests/ts/record-acp-updates.ts`).

use codebot_providers::acp_flavor::{RequestError, custom_agent_flavor};
use codebot_providers::acp_turn::{TurnMapper, TurnOptions};
use serde_json::{Value, json};

fn normalize(mut params: Value) -> Value {
    if let Some(map) = params.as_object_mut()
        && map.contains_key("promptId")
    {
        map.insert("promptId".into(), json!("<id>"));
    }
    params
}

fn run(case: &Value) -> Vec<Value> {
    let command = case["command"].as_str().unwrap();
    let mapper_options = TurnOptions {
        thread_id: "<thread>".into(),
        turn_id: "<turn>".into(),
        flavor: custom_agent_flavor(command),
        label: case["label"].as_str().unwrap().into(),
        config_options: Vec::new(),
        context_used: None,
        answer_optional: false,
    };
    let mut mapper = TurnMapper::new(mapper_options);
    let mut notes = mapper.start();
    for update in case["updates"].as_array().unwrap() {
        notes.extend(mapper.update(update));
    }
    match case["error"].as_object() {
        Some(error) => {
            let error = RequestError::new(
                error["code"].as_i64().unwrap(),
                error["message"].as_str().unwrap(),
                error.get("data").cloned(),
            );
            notes.extend(mapper.finish_error(error));
        }
        None => notes.extend(mapper.finish_response(&case["result"])),
    }
    notes
        .into_iter()
        .map(|n| json!({"event": "notification", "method": n.method, "params": normalize(n.params)}))
        .collect()
}

#[test]
fn turn_events_match_the_ts_client() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-updates.cases.json")).unwrap();
    assert!(cases.len() > 70);
    let mut failures = Vec::new();
    for case in cases.iter().filter(|c| !c["updates"].to_string().contains("$ask")) {
        let got = run(case);
        let want = case["events"].as_array().unwrap();
        if &got != want {
            failures.push(format!("{}\n  want: {}\n  got:  {}", case["name"], Value::Array(want.clone()), Value::Array(got)));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
}
