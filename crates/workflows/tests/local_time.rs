//! `routine_local_time` (`routineLocalTime`) against the JavaScript engine. The cases were recorded from the TypeScript
//! by `crates/runtime/tools/record-turn-context.ts` (bun, tzdata 2026f) for the runtime's copy of this function; this
//! crate reads the same fixture, so both copies are held to one recording.

use codebot_workflows::events::{routine_local_time, workflow_schedule_output};
use serde_json::Value;

fn recorded_cases() -> Vec<Value> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../runtime/tests/fixtures/turn-context.json"
    );
    let fixture: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("runtime fixture")).unwrap();
    fixture["localTimes"].as_array().unwrap().clone()
}

#[test]
fn every_recorded_case_matches_the_typescript() {
    let cases = recorded_cases();
    assert!(cases.len() > 1500);
    let mut failures = Vec::new();
    for case in &cases {
        let scheduled_for = case["scheduledFor"].as_str().unwrap();
        let zone = case["timeZone"].as_str();
        let want: Vec<String> = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap().to_string())
            .collect();
        let got = routine_local_time(scheduled_for, zone);
        if got != want {
            failures.push(format!(
                "{scheduled_for} {zone:?}\n  want {want:?}\n  got  {got:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Morocco left its permanent +01:00 in 2026 (tzdata 2026a and later); the rules chrono-tz 0.10.4 compiled in kept
/// +01:00 for every later year. The lines below are what bun (JavaScriptCore) printed for these instants.
#[test]
fn casablanca_follows_the_current_rules() {
    let line = |scheduled_for: &str| routine_local_time(scheduled_for, Some("Africa/Casablanca"));
    assert_eq!(
        line("2026-10-25T00:30:00.000Z"),
        [
            "Local time of this run: Sunday, 2026-10-25 00:30 in Africa/Casablanca (GMT+00:00). Read dates such as today on this clock."
        ]
    );
    assert_eq!(
        line("2038-01-19T03:14:08.000Z"),
        [
            "Local time of this run: Tuesday, 2038-01-19 03:14 in Africa/Casablanca (GMT+00:00). Read dates such as today on this clock."
        ]
    );
    // Before the change it is still +01:00.
    assert_eq!(
        line("2026-06-15T12:34:56.789Z"),
        [
            "Local time of this run: Monday, 2026-06-15 13:34 in Africa/Casablanca (GMT+01:00). Read dates such as today on this clock."
        ]
    );
    // Any letter case of the name, as Intl accepts it, and the schedule output that embeds the line.
    assert_eq!(
        routine_local_time("2027-01-04T09:00:00.000Z", Some("africa/CASABLANCA")),
        [
            "Local time of this run: Monday, 2027-01-04 09:00 in africa/CASABLANCA (GMT+00:00). Read dates such as today on this clock."
        ]
    );
    assert_eq!(
        workflow_schedule_output("2027-01-04T09:00:00.000Z", "Africa/Casablanca"),
        "Run time: 2027-01-04T09:00:00.000Z\nLocal time of this run: Monday, 2027-01-04 09:00 in Africa/Casablanca (GMT+00:00). Read dates such as today on this clock."
    );
}

#[test]
fn bad_zones_and_dates_give_no_line() {
    assert!(routine_local_time("2026-01-01T00:00:00.000Z", None).is_empty());
    assert!(routine_local_time("2026-01-01T00:00:00.000Z", Some("")).is_empty());
    assert!(routine_local_time("2026-01-01T00:00:00.000Z", Some("Mars/Olympus")).is_empty());
    assert!(routine_local_time("2026-01-01T00:00:00.000Z", Some("Etc/Unknown")).is_empty());
    assert!(routine_local_time("not a date", Some("UTC")).is_empty());
    assert_eq!(
        routine_local_time("2026-01-01T00:00:00.000Z", Some("+05:30")),
        [
            "Local time of this run: Thursday, 2026-01-01 05:30 in +05:30 (GMT+05:30). Read dates such as today on this clock."
        ]
    );
}
