//! QA-RT: `routineLocalTime` (crates/runtime/src/delivery/local_time.rs) against the V8 truth recorded by
//! `src/main/rust-bridge/qa-runtime-local-time.test.ts` (Node 24, the engine of the Electron app) in
//! `tests/fixtures/qa-local-time.json`: every UTC-offset change of 26 zones with unusual rules between 2024 and 2031 and
//! between 2037 and 2040, probed around the change, plus date and zone spellings.
//! Also the `Date.parse` ports the runtime uses for timestamps (`dateParses` of the same fixture).
use codebot_runtime::delivery::local_time::{parse_date, routine_local_time};
use serde_json::Value;

fn fixture() -> Value {
    let path = format!("{}/tests/fixtures/qa-local-time.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn cases<'a>(all: &'a Value, filter: impl Fn(&str, Option<&str>) -> bool + 'a) -> impl Iterator<Item = (&'a str, Option<&'a str>, Vec<String>)> + 'a {
    all["cases"].as_array().unwrap().iter().filter_map(move |case| {
        let at = case["scheduledFor"].as_str().unwrap();
        let zone = case["timeZone"].as_str();
        filter(at, zone).then(|| (at, zone, serde_json::from_value(case["lines"].clone()).unwrap()))
    })
}

/// Inputs that show a known QA bug (see `KNOWN` below); every other case must match V8.
fn known_bug(at: &str, zone: Option<&str>) -> Option<u32> {
    let zone = zone.unwrap_or("");
    if zone.starts_with('\u{2212}') {
        return Some(3);
    }
    if !at.starts_with(|c: char| c.is_ascii_digit() || c == '+' || c == '-') || at.contains("+0100") {
        return Some(4);
    }
    if at.starts_with("-000001") || at.starts_with("0000-") {
        return Some(4);
    }
    None
}

#[test]
fn qa_local_times_match_v8() {
    let all = fixture();
    let mut checked = 0;
    let mut transitions = 0;
    let mut failures = Vec::new();
    for (at, zone, want) in cases(&all, |at, zone| known_bug(at, zone).is_none()) {
        let got = routine_local_time(at, zone);
        if got != want {
            failures.push(format!("{at:?} in {zone:?}\n  want {want:?}\n  got  {got:?}"));
        }
        checked += 1;
        transitions += usize::from(at.ends_with('Z') && at.len() == 24);
    }
    assert!(checked > 1500 && transitions > 1000, "only {checked} cases ({transitions} transition probes)");
    assert!(failures.is_empty(), "{} of {checked} differ from V8:\n{}", failures.len(), failures.join("\n"));
}

/// QA bug #3: Intl (V8 and ECMA-402) reads U+2212 MINUS SIGN as the sign of an offset time zone (`−05:00`), so the TS
/// gives a line; `offset_zone` only knows `+` and `-`, so the Rust gives none.
#[test]
#[ignore = "QA bug #3"]
fn qa_bug_3_unicode_minus_offset_zone() {
    let all = fixture();
    let mut seen = 0;
    for (at, zone, want) in cases(&all, |_, zone| zone.is_some_and(|z| z.starts_with('\u{2212}'))) {
        seen += 1;
        assert_eq!(routine_local_time(at, zone), want, "{at} in {zone:?}");
    }
    assert!(seen > 0);
}

/// QA bug #4: `new Date(text)` in V8 also reads non-ISO spellings (`Wed, 09 Dec 2026 10:00:00 GMT`, `+0100` offsets)
/// and prints years before 1 as era years; the Rust parser answers none for the first and a different year for the
/// second. The app writes `toISOString()`, so this only matters for values that come from elsewhere.
#[test]
#[ignore = "QA bug #4"]
fn qa_bug_4_date_spellings_v8_reads() {
    let all = fixture();
    let mut failures = Vec::new();
    for (at, zone, want) in cases(&all, |at, zone| known_bug(at, zone) == Some(4)) {
        let got = routine_local_time(at, zone);
        if got != want {
            failures.push(format!("{at:?} in {zone:?}: want {want:?} got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn qa_date_parse_matches_v8_for_iso_forms() {
    let all = fixture();
    let Some(list) = all["dateParses"].as_array() else { panic!("fixture has no dateParses") };
    let mut failures = Vec::new();
    for case in list {
        let text = case["text"].as_str().unwrap();
        if !case["iso"].as_bool().unwrap_or(false) {
            continue;
        }
        let want = case["ms"].as_i64();
        let got = parse_date(text);
        if got != want {
            failures.push(format!("{text:?}: want {want:?} got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
