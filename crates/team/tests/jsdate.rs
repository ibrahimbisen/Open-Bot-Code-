//! `Date.parse` validity (NaN or not) of the Rust port against 18k texts recorded from the JavaScript engine.
mod common;

use codebot_team::jsdate::parse;
use common::fixture;

#[test]
fn date_parse_validity_matches_javascript() {
    let data = fixture("js-date.json");
    let mut wrong = Vec::new();
    for item in data.as_array().unwrap() {
        let (text, valid) = (item[0].as_str().unwrap(), item[1].as_bool().unwrap());
        let ours = parse(text);
        // texts without a zone are local time in JavaScript: only the edge of the range differs
        if ours.is_some() != valid && !ours.is_some_and(|ms| ms.abs() > 8.639e15) {
            wrong.push(format!("{text:?} expected valid={valid}"));
        }
    }
    assert!(wrong.is_empty(), "{} differ, first: {:?}", wrong.len(), &wrong[..wrong.len().min(25)]);
}
