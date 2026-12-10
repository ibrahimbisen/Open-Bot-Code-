//! The time readers of the turn loop and the routine prompt against V8 (Node 24), recorded by
//! `tools/record-date-parse.mjs` in `tests/fixtures/date-parse.json` (QA-RT bugs #3, #4, #9 and #10):
//! - `turn_lifecycle::util::{date_parse, parse_iso, parse_any_iso}` = `Date.parse` (delivery `createdAt`, trace and
//!   subagent `startedAt`, Google `quotaResetTimeStamp`), and `iso` = `toISOString`;
//! - `delivery::local_time::{parse_date, routine_local_time}` = `new Date(text)` and the real `routineLocalTime`.
//!
//! `Date.parse` was recorded in three zones. A text whose answer depends on the zone (a date-time that names none) is
//! checked through `codebot_workflows::jsdate::parse_in` with that zone; the others also through the turn loop's readers,
//! which use the zone of this computer.
use codebot_runtime::delivery::local_time::{parse_date, routine_local_time};
use codebot_runtime::turn_lifecycle::util::{date_parse, iso, parse_any_iso, parse_iso};
use codebot_workflows::zone::Zone;
use serde_json::Value;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/date-parse.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn recorded_ms(value: &Value) -> Option<i64> {
    value.as_f64().map(|ms| ms as i64)
}

#[test]
fn date_parse_matches_v8_in_every_zone() {
    let all = fixture();
    let zones: Vec<(String, Zone)> = all["zones"].as_array().unwrap().iter().map(|z| (z.as_str().unwrap().to_string(), Zone::resolve(z.as_str().unwrap()).unwrap())).collect();
    let mut failures = Vec::new();
    let (mut checked, mut zone_free) = (0, 0);
    for case in all["dateParses"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let want: Vec<Option<i64>> = case["ms"].as_array().unwrap().iter().map(recorded_ms).collect();
        for ((name, zone), want) in zones.iter().zip(&want) {
            let got = codebot_workflows::jsdate::parse_in(text, zone);
            if got != *want {
                failures.push(format!("parse_in({text:?}, {name}) = {got:?}, V8 = {want:?}"));
            }
            checked += 1;
        }
        if want.iter().all(|w| *w == want[0]) {
            zone_free += 1;
            for (port, got) in [("date_parse", date_parse(text)), ("parse_iso", parse_iso(text)), ("parse_any_iso", parse_any_iso(text)), ("local_time::parse_date", parse_date(text))] {
                if got != want[0] {
                    failures.push(format!("{port}({text:?}) = {got:?}, V8 = {:?}", want[0]));
                }
            }
        }
    }
    assert!(checked > 1000 && zone_free > 250, "only {checked} checks, {zone_free} zone-free texts");
    assert!(failures.is_empty(), "{} differ from V8:\n{}", failures.len(), failures.join("\n"));
}

/// The QA-RT bug #9 cases, named: more than three fraction digits keep the first three (V8 truncates), and what V8
/// refuses gives NaN.
#[test]
fn fractions_truncate_and_invalid_times_are_nan() {
    let at = 1_796_810_400_000; // 2026-12-09T10:00:00Z
    for (text, want) in [
        ("2026-12-09T10:00:00.123456Z", Some(at + 123)),
        ("2026-12-09T10:00:00.999999999Z", Some(at + 999)),
        ("2026-12-09T10:00:00.1Z", Some(at + 100)),
        ("2026-12-09T10:00:00.0001Z", Some(at)),
        ("2026-12-09T24:00:00Z", Some(at + 14 * 3_600_000)),
        ("2026-12-09T24:00:00.001Z", None),
        ("2026-12-09T23:59:60Z", None),
        ("2026-13-01T00:00:00Z", None),
        ("2026-12-09T10:00:00+24:00", None),
        ("2026-12-09T10:00:00.Z", None),
    ] {
        assert_eq!(parse_iso(text), want, "{text}");
        assert_eq!(parse_any_iso(text), want, "{text}");
    }
}

#[test]
fn iso_matches_to_iso_string() {
    let all = fixture();
    for case in all["isoStrings"].as_array().unwrap() {
        let ms = case["ms"].as_f64().unwrap() as i64;
        assert_eq!(iso(ms), case["iso"].as_str().unwrap(), "{ms}");
    }
}

#[test]
fn routine_local_time_matches_v8() {
    let all = fixture();
    let mut failures = Vec::new();
    let cases = all["localTimes"].as_array().unwrap();
    for case in cases {
        let at = case["scheduledFor"].as_str().unwrap();
        let zone = case["timeZone"].as_str();
        let want: Vec<String> = serde_json::from_value(case["lines"].clone()).unwrap();
        let got = routine_local_time(at, zone);
        if got != want {
            failures.push(format!("{at:?} in {zone:?}\n  want {want:?}\n  got  {got:?}"));
        }
    }
    let with_lines = cases.iter().filter(|c| !c["lines"].as_array().unwrap().is_empty()).count();
    assert!(cases.len() > 1500 && with_lines > 1000, "{} cases, {with_lines} with a line", cases.len());
    assert!(failures.is_empty(), "{} of {} differ from V8:\n{}", failures.len(), cases.len(), failures.join("\n"));
}
