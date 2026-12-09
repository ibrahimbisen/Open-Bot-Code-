//! The time zone name check agrees with V8 (`tests/ts/record-tz.cjs`, recorded with the app's Electron 45: V8 15.6,
//! ICU 78.2, tzdata 2026e), offset zones included.
use codebot_team::tz::is_valid_time_zone;
use std::collections::BTreeMap;

/// Electron 45 accepts `Factory`; node 24 (QA's vitest engine) refuses it, and the shared list keeps it refused until QA
/// settles the reference (`codebot_workflows::zone`, `REFUSED`).
const HELD_BACK: &[&str] = &["factory"];

#[test]
fn time_zone_names_like_v8() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tz-names.json");
    let table: BTreeMap<String, bool> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(table.len() > 1800);
    let wrong: Vec<_> = table
        .iter()
        .filter(|(name, _)| !HELD_BACK.contains(&name.to_ascii_lowercase().as_str()))
        .filter(|(name, ok)| is_valid_time_zone(name) != **ok)
        .map(|(n, ok)| format!("{n:?} v8={ok}"))
        .collect();
    assert!(wrong.is_empty(), "{} differ: {:?}", wrong.len(), &wrong[..wrong.len().min(60)]);
}
