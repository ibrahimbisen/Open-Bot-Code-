//! `queue_steer.rs` (AGENT-ROWS-2): the decoder and `agentSteersTurns` replay the REAL TypeScript functions
//! (`tests/fixtures/queue_steer.json`, recorded by `tools/record-queue-steer.ts`). The steer algorithm itself is
//! replayed in `crates/runtime/tests/queue_steer.rs` against the real `QueueControls.steer`.
use codebot_agent_host::queue_steer::{agent_steers_turns, parse_steer_queued_message};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/queue_steer.json")).expect("fixture")
}

#[test]
fn the_decoder_matches_typescript() {
    for case in fixture()["decoders"].as_array().unwrap() {
        let payload = case.get("payload").cloned().unwrap_or(Value::Null);
        match parse_steer_queued_message(&payload) {
            Ok(parsed) => assert_eq!(case.get("ok"), Some(&parsed), "{payload}"),
            Err(error) => assert_eq!(case["error"].as_str(), Some(error.message.as_str()), "{payload}"),
        }
    }
}

#[test]
fn which_providers_steer_matches_typescript() {
    for case in fixture()["steers"].as_array().unwrap() {
        let models = case["models"].as_array().unwrap();
        let got = agent_steers_turns(case["provider"].as_str().unwrap(), case["model"].as_str().unwrap(), models);
        assert_eq!(case["steers"], got, "{} {} {}", case["provider"], case["model"], models.len());
    }
}
