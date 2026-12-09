//! `isAgentEvent`, `isTeamRealtimeEvent` and the emoji reaction check against what TypeScript answered
//! (`tests/ts/record-validators.ts`).
mod common;

use codebot_team::agent_events::{is_agent_event, is_message_reaction, is_team_realtime_event};
use common::{replay_adapter, AdapterSample};
use serde_json::Value;

#[test]
fn event_validators() {
    let count = replay_adapter("validators.json", |name, _s: &AdapterSample, input: &Value| {
        let answer = match name {
            "isAgentEvent" => is_agent_event(input),
            "isTeamRealtimeEvent" => is_team_realtime_event(input),
            other => panic!("unknown function {other}"),
        };
        Ok(answer.to_string())
    });
    assert!(count > 6_000, "{count}");
}

fn in_ranges(ranges: &Value, code: u32) -> bool {
    ranges.as_array().unwrap().iter().any(|r| r[0].as_u64().unwrap() as u32 <= code && code <= r[1].as_u64().unwrap() as u32)
}

#[test]
fn message_reactions() {
    let data = common::fixture("validators.json");
    let reactions = &data["reactions"];
    let check = |name: &str, make: &dyn Fn(char) -> String| {
        for code in 0..=0x2ffffu32 {
            let Some(c) = char::from_u32(code) else { continue };
            let expected = in_ranges(&reactions[name], code);
            assert_eq!(is_message_reaction(Some(&Value::String(make(c)))), expected, "{name} U+{code:X}");
        }
    };
    check("single", &|c| c.to_string());
    check("withSelector", &|c| format!("{c}\u{FE0F}"));
    check("withTone", &|c| format!("{c}\u{1F3FD}"));
    check("withZwj", &|c| format!("{c}\u{200D}\u{2640}\u{FE0F}"));
    let texts = reactions["texts"].as_array().unwrap();
    let results = reactions["results"].as_str().unwrap().as_bytes();
    assert_eq!(texts.len(), results.len());
    for (text, expected) in texts.iter().zip(results) {
        let text = text.as_str().unwrap();
        assert_eq!(is_message_reaction(Some(&Value::String(text.to_string()))), *expected == b'1', "{text:?}");
    }
    assert!(!is_message_reaction(Some(&Value::from(5))));
    assert!(!is_message_reaction(None));
}
