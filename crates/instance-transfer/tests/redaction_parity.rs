//! `createRedaction` against the TS (`tools/transfer-fixtures.ts`): the same calls on one redaction, the same results
//! and the same cleared names.
use codebot_instance_transfer::redaction::Redaction;
use serde_json::Value;

#[test]
fn settings_secrets_are_left_out_like_the_app() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/transfer-redaction.json")).expect("fixture");
    let calls = fixture["calls"].as_array().expect("calls");
    assert_eq!(calls.len(), 23);
    let mut redaction = Redaction::new();
    for call in calls {
        let owner = call["owner"].as_str().unwrap_or("");
        let got = match call["kind"].as_str() {
            Some("args") => {
                let args: Vec<String> = serde_json::from_value(call["value"].clone()).expect("args");
                Value::from(redaction.args(owner, &args))
            }
            Some("url") => Value::from(redaction.url(owner, call["value"].as_str().unwrap_or(""))),
            _ => Value::from(redaction.origin(owner, call["value"].as_str().unwrap_or(""))),
        };
        assert_eq!(got, call["result"], "{call}");
    }
    assert_eq!(Value::from(redaction.cleared()), fixture["cleared"]);
}
