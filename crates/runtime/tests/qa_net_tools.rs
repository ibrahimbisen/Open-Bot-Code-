//! QA-RT: net tools (`crates/runtime/src/tools/net/`). The account service client of the feedback tools reads the
//! `Retry-After` header of a 429 with `parseRetryAfterSeconds` (src/main/central-auth-manager.ts): whole seconds, else
//! `Date.parse(value)` in the future. Expected values below are what that TS function answers under Node 24 (V8) at
//! `NOW` (2026-12-09T10:00:00Z); every date points 2 minutes ahead, so the answer is 120 seconds.
use codebot_runtime::tools::net::feedback_http::parse_retry_after_seconds;

const NOW: f64 = 1_796_810_400_000.0; // Date.parse("2026-12-09T10:00:00.000Z")

/// (header, what the TS answers)
const SOLID: &[(&str, Option<f64>)] = &[
    ("120", Some(120.0)),
    (" 120 ", Some(120.0)),
    ("\u{a0}120\u{feff}", Some(120.0)),
    ("0", None),
    ("-5", None),
    ("\u{ff11}\u{ff12}\u{ff10}", None),
    ("Wed, 09 Dec 2026 10:02:00 GMT", Some(120.0)),
    ("Wed, 9 Dec 2026 10:02:00 GMT", Some(120.0)),
    ("Wed, 09 Dec 2026 09:59:00 GMT", None),
    ("2026-12-09T10:02:00.000Z", Some(120.0)),
    ("2026-12-09T10:02:00Z", Some(120.0)),
];

/// HTTP-date spellings V8's `Date.parse` reads (RFC 9110 asks recipients to accept the obsolete RFC 850 form too).
/// QA bug #8, fixed: the port reads dates with `codebot_workflows::jsdate` (see also `tests/retry_after.rs`).
const OTHER_DATE_FORMS: &[(&str, Option<f64>)] = &[
    ("Wed, 09 Dec 2026 10:02:00 UTC", Some(120.0)),
    ("Wed, 09 Dec 2026 11:02:00 +0100", Some(120.0)),
    ("Wednesday, 09-Dec-26 10:02:00 GMT", Some(120.0)),
    ("wed, 09 dec 2026 10:02:00 gmt", Some(120.0)),
    ("2026-12-09T11:02:00+01:00", Some(120.0)),
];

#[test]
fn qa_retry_after_matches_v8_for_seconds_and_imf_dates() {
    assert_eq!(NOW, 1_796_810_400_000.0);
    for (header, want) in SOLID {
        assert_eq!(parse_retry_after_seconds(Some(header), NOW), *want, "{header:?}");
    }
    assert_eq!(parse_retry_after_seconds(None, NOW), None);
}

#[test]
fn qa_bug_8_retry_after_other_date_forms() {
    let failures: Vec<String> = OTHER_DATE_FORMS
        .iter()
        .filter_map(|(header, want)| {
            let got = parse_retry_after_seconds(Some(header), NOW);
            (got != *want).then(|| format!("{header:?}: want {want:?} got {got:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
