//! `zone::Zone` (the time zone rules of the schedules, `routineLocalTime` and `Date.parse`) against the JavaScript engine.
//!
//! `qa/tz-offsets.json` (QA-WT, `qa/record-tz-offsets.cjs`, V8 with ICU tzdata 2026e) lists every UTC offset change from
//! 2025 to 2031 of every zone V8 knows. The rules here come from the system time zone database through jiff, so this
//! also shows whether the database of the computer that runs the tests agrees with the engine.
use codebot_workflows::schedule::{next_occurrence, once_instant, parse_js_date, to_iso};
use codebot_workflows::zone::{Zone, is_valid, resolved_name};
use serde_json::{Value, json};

fn ms(text: &str) -> i64 {
    parse_js_date(text).expect("test instant")
}

/// Rule changes newer than the recording (tzdata 2026e): a computer with newer data may give the newer offset in the
/// window; with 2026e it gives V8's. tzdata 2026f: Cuba stays on daylight time (-04) through the winter of 2026-27.
const NEWER_THAN_THE_RECORDING: &[(&str, &str, &str, i64)] =
    &[("America/Havana", "2026-11-01T05:00:00Z", "2027-03-14T05:00:00Z", -240)];

#[test]
fn offsets_match_v8_2025_to_2031() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/qa/tz-offsets.json")).unwrap();
    let table: Value = serde_json::from_str(&text).unwrap();
    let (start, end) = (ms("2025-01-01T00:00:00Z"), ms("2031-01-01T00:00:00Z"));
    let zones = table["zones"].as_object().unwrap();
    assert!(zones.len() > 400);
    let mut wrong = Vec::new();
    for (name, entry) in zones {
        let Some(zone) = Zone::resolve(name) else {
            wrong.push(format!("{name}: not resolved"));
            continue;
        };
        let changes: Vec<(i64, i64)> =
            entry["changes"].as_array().unwrap().iter().map(|c| (c[0].as_i64().unwrap(), c[2].as_i64().unwrap())).collect();
        let v8_offset = |at: i64| {
            changes.iter().take_while(|(when, _)| *when <= at).last().map_or(entry["start"].as_i64().unwrap(), |c| c.1)
        };
        let mut probes: Vec<i64> = (0..).map(|week| start + week * 7 * 86_400_000).take_while(|t| *t < end).collect();
        for (when, _) in &changes {
            probes.extend([when - 60_000, *when]);
        }
        probes.sort_unstable();
        let newer = |at: i64, offset: i64| {
            NEWER_THAN_THE_RECORDING
                .iter()
                .any(|(zone, from, until, minutes)| zone == name && (ms(from)..ms(until)).contains(&at) && offset == *minutes)
        };
        let mismatches: Vec<String> = probes
            .iter()
            .filter(|at| {
                let offset = i64::from(zone.offset_seconds(**at)) / 60;
                offset != v8_offset(**at) && !newer(**at, offset)
            })
            .map(|at| format!("{} v8 {} rust {}", to_iso(*at), v8_offset(*at), zone.offset_seconds(*at) / 60))
            .collect();
        if let Some(first) = mismatches.first() {
            wrong.push(format!("{name}: {} instants differ, first {first}", mismatches.len()));
        }
    }
    assert!(wrong.is_empty(), "{} zones differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// Every name of the recorded list has rules on this computer (directly, or through the name ICU resolves it to).
#[test]
fn every_listed_name_resolves() {
    let list = include_str!("../data/v8-time-zones.txt");
    let names: Vec<&str> = list.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split(' ').next()).collect();
    assert!(names.len() > 600);
    let missing: Vec<&&str> =
        names.iter().filter(|name| **name != "Factory").filter(|name| Zone::resolve(name).is_none()).collect();
    assert!(missing.is_empty(), "{missing:?}");
    for name in &names {
        assert!(is_valid(&name.to_uppercase()) || *name == "Factory", "{name}");
    }
}

/// Values printed by Electron 45 (`Intl.DateTimeFormat` with `timeZoneName: "longOffset"`).
#[test]
fn icu_only_names_and_system_v_rules() {
    let offset = |zone: &str, at: &str| Zone::resolve(zone).map(|z| z.offset_seconds(ms(at)) / 60);
    // ICU's Java-style ids and dropped links.
    assert_eq!(offset("ACT", "2026-12-09T10:00:00Z"), Some(9 * 60 + 30));
    assert_eq!(offset("US/Pacific-New", "2026-07-01T12:00:00Z"), Some(-7 * 60));
    assert_eq!(offset("Canada/East-Saskatchewan", "2026-07-01T12:00:00Z"), Some(-6 * 60));
    assert_eq!(resolved_name("us/pacific-new").as_deref(), Some("America/Los_Angeles"));
    // SystemV: fixed zones, and the *DT zones with the last-Sunday-of-April rule (US rules moved in 2007).
    let cases = [
        ("SystemV/EST5", ["2026-01-15T12:00Z", "2026-04-27T12:00Z", "2026-07-01T12:00Z"], [-300, -300, -300]),
        ("SystemV/EST5EDT", ["2026-03-20T12:00Z", "2026-04-27T12:00Z", "2026-11-05T12:00Z"], [-300, -240, -300]),
        ("SystemV/AST4ADT", ["2026-04-20T12:00Z", "2026-07-01T12:00Z", "2026-10-26T12:00Z"], [-240, -180, -240]),
        ("SystemV/YST9YDT", ["2026-04-20T12:00Z", "2026-07-01T12:00Z", "2026-10-26T12:00Z"], [-540, -480, -540]),
        ("SystemV/HST10", ["2026-04-20T12:00Z", "2026-07-01T12:00Z", "2026-10-26T12:00Z"], [-600, -600, -600]),
    ];
    for (zone, instants, want) in cases {
        for (at, minutes) in instants.iter().zip(want) {
            assert_eq!(offset(zone, at), Some(minutes), "{zone} {at}");
        }
    }
}

/// ICU's SystemV zones over their whole history: `tests/fixtures/system-v.json` (`tests/ts/record-system-v.cjs`, Node
/// 24, ICU 78.3) has every change from 1890 to 2040 to the second, and far years. Standard time before 1902, the 1974
/// and 1975 dates, and no change V8 does not make (the offset is compared on every day of the range too).
#[test]
fn system_v_zones_match_icu_over_their_history() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/system-v.json")).unwrap();
    let table: Value = serde_json::from_str(&text).unwrap();
    let (from, to) = (table["from"].as_i64().unwrap(), table["to"].as_i64().unwrap());
    let zones = table["zones"].as_object().unwrap();
    assert_eq!(zones.len(), 13);
    let mut wrong = Vec::new();
    for (name, entry) in zones {
        let zone = Zone::resolve(name).unwrap_or_else(|| panic!("{name}"));
        let minutes = |at: i64| i64::from(zone.offset_seconds(at)) / 60;
        let changes: Vec<(i64, i64)> =
            entry["changes"].as_array().unwrap().iter().map(|c| (c[0].as_i64().unwrap(), c[1].as_i64().unwrap())).collect();
        let v8 = |at: i64| changes.iter().take_while(|(when, _)| *when <= at).last().map_or(entry["start"].as_i64().unwrap(), |c| c.1);
        let mut probes: Vec<i64> = (0..).map(|day| from + day * 86_400_000).take_while(|t| *t <= to).collect();
        for (when, _) in &changes {
            probes.extend([when - 1000, *when]);
        }
        for at in probes {
            if minutes(at) != v8(at) {
                wrong.push(format!("{name} at {}: {} (V8 {})", to_iso(at), minutes(at), v8(at)));
            }
        }
        for far in entry["far"].as_array().unwrap() {
            let (at, want) = (far[0].as_i64().unwrap(), far[1].as_i64().unwrap());
            if minutes(at) != want {
                wrong.push(format!("{name} at {at}: {} (V8 {want})", minutes(at)));
            }
        }
    }
    assert!(wrong.is_empty(), "{} differ from V8:\n{}", wrong.len(), wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

/// The schedule follows the current rules: Casablanca stays on +00 after Ramadan 2026 and Vancouver keeps -07 (tzdata
/// 2026a and later), where chrono-tz 0.10.4 gave +01 and -08.
#[test]
fn schedules_use_the_current_rules() {
    let daily = json!({"kind": "daily", "time": "09:00"});
    let next = |zone: &str, after: &str| next_occurrence(&daily, zone, ms(after)).map(to_iso);
    assert_eq!(next("Africa/Casablanca", "2026-12-09T00:00:00Z"), Ok("2026-12-09T09:00:00.000Z".into()));
    assert_eq!(next("America/Vancouver", "2026-12-09T00:00:00Z"), Ok("2026-12-09T16:00:00.000Z".into()));
    assert_eq!(next("SYSTEMV/EST5EDT", "2026-04-20T00:00:00Z"), Ok("2026-04-20T14:00:00.000Z".into()));
    assert_eq!(next("\u{2212}05:30", "2026-12-09T00:00:00Z"), Ok("2026-12-09T14:30:00.000Z".into()));
    assert_eq!(once_instant("2027-01-15", "09:00", "africa/casablanca").map(to_iso), Ok("2027-01-15T09:00:00.000Z".into()));
}
