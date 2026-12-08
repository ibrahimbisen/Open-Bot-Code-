//! The time zone name check agrees with V8 (`tests/ts/record-tz.cjs`, node 20, tz 2025c).
use codebot_team::tz::is_valid_time_zone;
use std::collections::BTreeMap;

#[test]
fn time_zone_names_like_v8() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tz-names.json");
    let table: BTreeMap<String, bool> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let wrong: Vec<_> = table.iter().filter(|(name, ok)| is_valid_time_zone(name) != **ok).map(|(n, ok)| format!("{n:?} v8={ok}")).collect();
    assert!(wrong.is_empty(), "{} differ: {:?}", wrong.len(), &wrong[..wrong.len().min(60)]);
}
