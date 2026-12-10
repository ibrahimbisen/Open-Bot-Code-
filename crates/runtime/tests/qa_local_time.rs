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
    // Not a port bug: jiff reads the system zone database (tz 2026f on this Mac), Node 24 has tz 2026e, and 2026f moved
    // Cuba's 2026 fall-back to 2027-11-07. The Rust answer follows the newer rules (see `qa_havana_follows_the_system_database`).
    if zone == "America/Havana" {
        return Some(0);
    }
    if at.starts_with("+275760") || zone == "posixrules" || zone == "Factory" {
        return Some(10);
    }
    None
}

/// The only cases set aside as tz data (not code): Cuba, around the 2026 and 2027 changes, and nowhere else.
#[test]
fn qa_havana_follows_the_system_database() {
    let all = fixture();
    let mut differ = Vec::new();
    for (at, zone, want) in cases(&all, |_, zone| zone == Some("America/Havana")) {
        if routine_local_time(at, zone) != want {
            differ.push(at.to_string());
        }
    }
    assert!(differ.iter().all(|at| at.starts_with("2026-11-01") || at.starts_with("2027-03-1")), "{differ:?}");
}

/// QA bug #10 (fixed by REV-RT): edges of the range. V8 gives a line for every `Date` up to `+275760-09-13` (8.64e15
/// ms); jiff stops at year 9999, so the Rust gave none. Intl rejects the tz file names `posixrules` and `Factory` (no
/// line); jiff read them. The runtime now uses `codebot_workflows::local_time` (V8 zone list, 400-year cycles).
#[test]
fn qa_bug_10_range_and_zone_name_edges() {
    let all = fixture();
    let mut failures = Vec::new();
    for (at, zone, want) in cases(&all, |at, zone| known_bug(at, zone) == Some(10)) {
        let got = routine_local_time(at, zone);
        if got != want {
            failures.push(format!("{at:?} in {zone:?}: want {want:?} got {got:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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

/// QA bug #3 (fixed by REV-RT): Intl (V8 and ECMA-402) reads U+2212 MINUS SIGN as the sign of an offset time zone
/// (`−05:00`), so the TS gives a line; the old `offset_zone` only knew `+` and `-`.
#[test]
fn qa_bug_3_unicode_minus_offset_zone() {
    let all = fixture();
    let mut seen = 0;
    for (at, zone, want) in cases(&all, |_, zone| zone.is_some_and(|z| z.starts_with('\u{2212}'))) {
        seen += 1;
        assert_eq!(routine_local_time(at, zone), want, "{at} in {zone:?}");
    }
    assert!(seen > 0);
}

/// QA bug #4 (fixed by REV-RT): `new Date(text)` in V8 also reads non-ISO spellings (`Wed, 09 Dec 2026 10:00:00 GMT`,
/// `+0100` offsets) and Intl prints years before 1 as era years; the old Rust parser answered none for the first and a
/// different year for the second. The app writes `toISOString()`, so this only matters for values from elsewhere.
#[test]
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

/// The narrower `Date.parse` ports may refuse a spelling (they say which forms they read), but a value they do give
/// must be V8's: `turn_lifecycle::util::parse_iso` (delivery `createdAt` -> queue wait), `parse_any_iso`, and
/// `routine_timer::parse_iso` (routine times, `Retry-After`).
fn narrow_parse_mismatches() -> Vec<String> {
    use codebot_runtime::turn_lifecycle::util::{parse_any_iso, parse_iso};
    let all = fixture();
    let mut failures = Vec::new();
    for case in all["dateParses"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let want = case["ms"].as_i64();
        let routine = codebot_runtime::routine_timer::parse_iso(text);
        let ports: [(&str, Option<i64>); 3] = [
            ("turn_lifecycle::util::parse_iso", parse_iso(text)),
            ("turn_lifecycle::util::parse_any_iso", parse_any_iso(text)),
            ("routine_timer::parse_iso", routine.is_finite().then_some(routine as i64)),
        ];
        for (port, got) in ports {
            if got.is_some() && got != want {
                failures.push(format!("{port}({text:?}) = {got:?}, V8 Date.parse = {want:?}"));
            }
        }
    }
    failures
}

/// QA bug #9 (fixed by REV-RT): `turn_lifecycle::util::parse_iso` read more than three fraction digits as milliseconds
/// (`.123456Z` -> +123456 ms instead of +123 ms), where V8 keeps the first three.
#[test]
fn qa_bug_9_narrow_date_parsers_never_give_a_wrong_value() {
    let failures = narrow_parse_mismatches();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// QA bug #9 (fixed by REV-RT): the turn loop's readers are V8's whole `Date.parse` now, so they also give V8's NaN
/// (`24:00:00.001`, `23:59:60`, month 13, offset `+24:00`) and read every spelling V8 reads.
#[test]
fn qa_bug_9_turn_loop_parsers_equal_v8_for_every_spelling() {
    use codebot_runtime::turn_lifecycle::util::{parse_any_iso, parse_iso};
    let all = fixture();
    let mut failures = Vec::new();
    for case in all["dateParses"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let want = case["ms"].as_i64();
        for (port, got) in [("parse_iso", parse_iso(text)), ("parse_any_iso", parse_any_iso(text)), ("parse_date", parse_date(text))] {
            if got != want {
                failures.push(format!("{port}({text:?}) = {got:?}, V8 Date.parse = {want:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
