//! `ticketSignalHome` against the TS contract (`tests/ts/record-signal-home.ts` wrote the fixture).
use codebot_team_webrtc::host_gateway::{ticket_names_signal_home, ticket_signal_home};
use serde_json::Value;

#[test]
fn signal_homes_match_the_recording() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/signal-home.json")).unwrap();
    assert!(cases.len() > 20);
    for case in cases {
        let ticket = case["ticket"].as_str().unwrap();
        let expected = case["home"].as_str();
        assert_eq!(ticket_signal_home(ticket).as_deref(), expected, "{ticket}");
        assert_eq!(ticket_names_signal_home(ticket), expected.is_some(), "{ticket}");
    }
}
