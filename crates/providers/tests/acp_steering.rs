//! Steering helpers against the TypeScript `acp-session-steering.ts` (`tests/ts/record-acp-steering.ts`).

use codebot_providers::acp_steering::*;
use serde_json::{Value, json};

#[test]
fn steering_matches_the_ts_code() {
    let all: Value = serde_json::from_str(include_str!("fixtures/acp-steering.cases.json")).unwrap();
    for case in all["steers"].as_array().unwrap() {
        assert_eq!(session_steers(&case["init"]), case["steers"].as_bool().unwrap(), "{}", case["init"]);
    }
    for step in all["steps"].as_array().unwrap() {
        let (method, params) = steer_request("s1", &all["blocks"]);
        assert_eq!(json!([{"method": method, "params": params}]), step["calls"]);
        let outcome = steer_outcome(&step["answer"]);
        assert_eq!(outcome.is_ok(), step["ok"].as_bool().unwrap(), "{}", step["answer"]);
        if let Err(message) = outcome {
            assert_eq!(Some(message.as_str()), step["error"].as_str());
        }
    }
}
