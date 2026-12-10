//! GAPS2: `agent:save-skill-suggestion` against the Electron app. `tools/record-skill-suggestion.ts` ran the real
//! `MemoryReview.saveSuggestion` (no model listed, so only the checks before the model call) and
//! `parseSaveSkillSuggestion`; this replays the chats through `skill_suggestion::decide` and the decoder.
use codebot_agent_host::skill_suggestion::{Decision, decide, parse};
use serde_json::Value;
use std::path::PathBuf;

#[test]
fn the_suggestion_checks_are_the_typescript_checks() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skill_suggestion.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
    let mut calls = 0;
    for scenario in fixture["scenarios"].as_array().expect("scenarios") {
        let name = scenario["name"].as_str().unwrap_or_default();
        let messages = scenario["messages"].as_array().expect("messages");
        let listed = scenario["agents"].as_array().is_some_and(|agents| !agents.is_empty());
        let stopping = scenario["stopping"].as_bool().unwrap_or(false);
        for call in scenario["calls"].as_array().expect("calls") {
            calls += 1;
            let id = call["messageId"].as_str().unwrap();
            let expected = call["result"]["saved"].as_bool().unwrap();
            let actual = if !listed || stopping {
                false
            } else {
                match decide(messages, id) {
                    Decision::Saved(saved) => saved,
                    // TS would ask a model here; the recording lists none, so it answered false.
                    Decision::Learn => false,
                }
            };
            assert_eq!(actual, expected, "{name}: {id}");
        }
    }
    assert!(calls >= 20, "{calls}");
}

#[test]
fn a_suggestion_with_a_model_waits_for_the_learner() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/skill_suggestion.json")).unwrap();
    let scenario = &fixture["scenarios"][1];
    let messages = scenario["messages"].as_array().unwrap();
    assert_eq!(decide(messages, "q1"), Decision::Learn);
}

#[test]
fn the_decoder_is_the_typescript_decoder() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/skill_suggestion.json")).unwrap();
    for case in fixture["decoders"].as_array().unwrap() {
        let actual = parse(&case["input"]);
        match case.get("error") {
            Some(error) => assert_eq!(actual.unwrap_err().message, error.as_str().unwrap(), "{}", case["input"]),
            None => {
                let (agent_id, message_id) = actual.unwrap_or_else(|e| panic!("{}: {}", case["input"], e.message));
                assert_eq!(case["result"]["agentId"], agent_id);
                assert_eq!(case["result"]["messageId"], message_id);
            }
        }
    }
}
