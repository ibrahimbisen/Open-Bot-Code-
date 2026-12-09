//! Replays `tests/fixtures/quiet-runs.json` (recorded from the real functions of `routine-quiet-runs.ts`) through
//! the `runtime:quietRuns.*` service methods.
use codebot_runtime::service::RuntimeService;
use serde_json::{Value, json};

fn call(name: &str, params: Value) -> Value {
    RuntimeService::new().call(&format!("runtime:quietRuns.{name}"), &params).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

#[test]
fn quiet_runs_match_ts() {
    let path = format!("{}/tests/fixtures/quiet-runs.json", env!("CARGO_MANIFEST_DIR"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for c in all["isNoUpdateToolCall"].as_array().unwrap() {
        assert_eq!(call("isNoUpdateToolCall", json!({ "item": c["item"] })), c["result"], "{c}");
    }
    for c in all["quietRoutineRun"].as_array().unwrap() {
        assert_eq!(call("quietRoutineRun", json!({ "kind": c["kind"], "source": c["source"] })), c["result"], "{c}");
    }
    for c in all["delivery"].as_array().unwrap() {
        let p = json!({ "delivery": c["delivery"], "followsUpOwnAnswer": c["followsUpOwnAnswer"], "answered": c["answered"] });
        assert_eq!(call("quietTeammateDelivery", p.clone()), c["quietTeammateDelivery"], "{c}");
        assert_eq!(call("answeredRequestId", p.clone()), c["answeredRequestId"], "{c}");
        assert_eq!(call("teammateRequest", p.clone()), c["teammateRequest"], "{c}");
        assert_eq!(call("quietTeammateTurnDelivery", p), c["quietTeammateTurnDelivery"], "{c}");
    }
    for c in all["isNoUpdateAnswer"].as_array().unwrap() {
        assert_eq!(call("isNoUpdateAnswer", json!({ "text": c["text"] })), c["result"], "{c}");
    }
    for c in all["message"].as_array().unwrap() {
        assert_eq!(call("isTextAnswer", json!({ "message": c["message"] })), c["isTextAnswer"], "{c}");
        assert_eq!(call("keptQuietAnswer", json!({ "message": c["message"] })), c["keptQuietAnswer"], "{c}");
    }
    let mut settled = 0;
    for c in all["routineTurn"].as_array().unwrap() {
        let got = call("settleQuietRoutineTurn", json!({ "snapshot": c["snapshot"], "turnId": c["turnId"], "noUpdateCalled": c["noUpdateCalled"], "provider": c["provider"] }));
        assert_eq!(got["result"], c["result"], "{c}");
        assert_eq!(got["snapshot"], c["after"], "{c}");
        let got = call("settleQuietChannelTurn", json!({ "snapshot": c["snapshot"], "turnId": c["turnId"] }));
        assert_eq!(got["result"], c["channelResult"], "{c}");
        assert_eq!(got["snapshot"], c["channelAfter"], "{c}");
        assert_eq!(call("writesNoAnswer", json!({ "snapshot": c["snapshot"], "turnId": c["turnId"] })), c["writesNoAnswer"], "{c}");
        settled += usize::from(c["result"] == true);
    }
    assert!(settled > 100, "{settled}");
    for c in all["steps"].as_array().unwrap() {
        assert_eq!(call("quietRunStepsMessage", json!({ "turnId": c["turnId"], "trace": c["trace"], "noUpdateSteps": c["noUpdateSteps"] })), c["result"], "{c}");
    }
}
