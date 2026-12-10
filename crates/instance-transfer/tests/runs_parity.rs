//! The routine runs of a transfer file against the TS (`tools/transfer-fixtures.ts`): `decodeRuns` for agents and
//! channels in UTC and UTC+5, the page limit, and `transferRuns`.
use codebot_instance_transfer::runs::{decode_runs_in, transfer_runs};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/transfer-runs.json")).expect("fixture")
}

#[test]
fn imported_runs_are_read_like_the_app() {
    let fixture = fixture();
    let values = fixture["values"].as_array().expect("values");
    assert_eq!(values.len(), 35);
    for (zone, offset) in [("UTC", 0), ("Etc/GMT-5", 5 * 3_600_000)] {
        let decoded = fixture["decoded"].as_array().expect("zones").iter().find(|z| z["zone"] == zone).expect("zone");
        let local = move |_: i64| offset;
        let agent = decode_runs_in(Some(values), false, &local);
        let channel = decode_runs_in(Some(values), true, &local);
        assert_eq!(serde_json::to_string(&agent).ok(), serde_json::to_string(&decoded["agent"]).ok(), "{zone} agent");
        assert_eq!(serde_json::to_string(&channel).ok(), serde_json::to_string(&decoded["channel"]).ok(), "{zone} channel");
    }
    let long: Vec<Value> = (0..105).map(|index| {
        let mut run = values[0].clone();
        run["id"] = json!(format!("r{index}"));
        run
    }).collect();
    assert_eq!(json!(decode_runs_in(Some(&long), false, &|_| 0).len()), fixture["long"]);
    assert!(decode_runs_in(None, false, &|_| 0).is_empty());
}

#[test]
fn exported_runs_keep_the_fields_of_the_app() {
    let fixture = fixture();
    let input = fixture["transfer"]["input"].as_array().expect("input");
    let output = transfer_runs(input);
    assert_eq!(serde_json::to_string(&output).ok(), serde_json::to_string(&fixture["transfer"]["output"]).ok());
}

#[test]
fn routine_schedules_are_checked_like_the_app() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/transfer-schedules.json")).expect("fixture");
    assert_eq!(cases.len(), 45);
    for case in &cases {
        let got = codebot_instance_transfer::schedule::is_routine_schedule(&case[0]);
        assert_eq!(json!(got), case[1], "{}", case[0]);
    }
}
