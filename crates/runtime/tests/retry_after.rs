//! `Retry-After` of the account service (QA-RT bug #8): `tests/fixtures/retry-after.json` is recorded by
//! `tools/record-retry-after.mjs` from the real `parseRetryAfterSeconds` (src/main/central-auth-manager.ts) under
//! Node 24 (V8), at a fixed now, in four time zones. Every text must give the same wait here, and the same
//! `Date.parse` time value.

use codebot_runtime::tools::net::feedback_http::{
    parse_retry_after_seconds, parse_retry_after_seconds_in,
};
use codebot_workflows::jsdate;
use codebot_workflows::zone::Zone;
use serde_json::Value;

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/retry-after.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture JSON")
}

/// JS `String.prototype.trim` (what the TS trims before `Date.parse`).
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
    })
}

#[test]
fn waits_match_node() {
    let fixture = fixture();
    assert!(
        fixture["node"].as_str().unwrap().starts_with("v24."),
        "recorded with Node 24"
    );
    let now = fixture["now"].as_f64().unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() > 1500, "{} cases", cases.len());
    let mut failures = Vec::new();
    let mut waits = 0;
    for case in cases {
        let (text, zone_name) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        let zone = Zone::resolve(zone_name).expect("zone");
        let parsed = jsdate::parse_in(js_trim(text), &zone).map(|ms| ms as f64);
        if parsed != case[2].as_f64() {
            failures.push(format!(
                "{text:?} in {zone_name}: Date.parse want {} got {parsed:?}",
                case[2]
            ));
        }
        let wait = parse_retry_after_seconds_in(Some(text), now, &zone);
        if wait != case[3].as_f64() {
            failures.push(format!(
                "{text:?} in {zone_name}: wait want {} got {wait:?}",
                case[3]
            ));
        }
        waits += usize::from(wait.is_some());
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
    assert!(waits > 900, "{waits} waits");
}

/// The texts of QA bug #8 and the forms around them, with local time where a text names no zone.
#[test]
fn other_date_forms_wait() {
    let now = jsdate::parse_in("2026-12-09T10:00:00.000Z", &Zone::utc()).unwrap() as f64;
    let utc = Zone::utc();
    let los_angeles = Zone::resolve("America/Los_Angeles").unwrap();
    for (text, wait) in [
        ("Wed, 09 Dec 2026 10:02:00 UTC", Some(120.0)),
        ("Wed, 09 Dec 2026 11:02:00 +0100", Some(120.0)),
        ("Wednesday, 09-Dec-26 10:02:00 GMT", Some(120.0)),
        ("wed, 09 dec 2026 10:02:00 gmt", Some(120.0)),
        ("2026-12-09T11:02:00+01:00", Some(120.0)),
        ("Wed Dec  9 10:02:00 2026 GMT", Some(120.0)),
        ("Wed, 09 Dec 2026 02:02:00 PST", Some(120.0)),
        ("2026-12-09T10:00:00.001Z", Some(1.0)),
        ("Wed, 09 Dec 2026 10:00:00 GMT", None),
        ("Wed, 09 Dec 2026 10:02:00 CET", None),
        ("Wed, 09 Dec 2026 10:02:00 GMT garbage", None),
        ("in two minutes", None),
    ] {
        assert_eq!(
            parse_retry_after_seconds_in(Some(text), now, &utc),
            wait,
            "{text:?}"
        );
        assert_eq!(
            parse_retry_after_seconds_in(Some(text), now, &los_angeles),
            wait,
            "{text:?} (a zone is named)"
        );
    }
    // No zone named: local time (UTC-8 in December in Los Angeles), but an ISO date alone is UTC.
    assert_eq!(
        parse_retry_after_seconds_in(Some("Wed, 09 Dec 2026 10:02:00"), now, &utc),
        Some(120.0)
    );
    assert_eq!(
        parse_retry_after_seconds_in(Some("Wed, 09 Dec 2026 10:02:00"), now, &los_angeles),
        Some(28_920.0)
    );
    assert_eq!(
        parse_retry_after_seconds_in(Some("2026-12-09T10:02:00"), now, &los_angeles),
        Some(28_920.0)
    );
    assert_eq!(
        parse_retry_after_seconds_in(Some("2026-12-10"), now, &los_angeles),
        Some(50_400.0)
    );
    // Seconds stay seconds, whatever the zone.
    assert_eq!(
        parse_retry_after_seconds_in(Some(" 120 "), now, &los_angeles),
        Some(120.0)
    );
    assert_eq!(
        parse_retry_after_seconds_in(Some("0"), now, &los_angeles),
        None
    );
    assert_eq!(parse_retry_after_seconds_in(None, now, &los_angeles), None);
    // The public function reads local time in the zone of this computer; a text with a zone does not depend on it.
    assert_eq!(
        parse_retry_after_seconds(Some("Wednesday, 09-Dec-26 10:02:00 GMT"), now),
        Some(120.0)
    );
}
