//! The frames of the Tauri page shim (`crates/tauri-shell/web/src/team-webrtc-frames.ts`) against `page.rs`: every
//! recorded TS frame decodes to its message, and `encode_frame` gives the same bytes (`tests/ts/record-page-frames.ts`
//! wrote the fixture).
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use codebot_team_webrtc::page::{PageMessage, decode_frame, encode_frame};
use serde_json::Value;

#[test]
fn page_frames_match_the_recording() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/page-frames.json")).unwrap();
    assert_eq!(cases.len(), 9);
    for case in cases {
        let frame = STANDARD.decode(case["frame"].as_str().unwrap()).unwrap();
        let fields = case["fields"].as_object().unwrap().clone();
        let binary = case["binary"].as_str().map(|text| STANDARD.decode(text).unwrap());
        let sequence = case["sequence"].as_u64();
        let decoded = decode_frame(&frame).unwrap_or_else(|| panic!("{case}"));
        let message = PageMessage { fields, binary };
        assert_eq!(decoded.message, message, "{case}");
        assert_eq!(decoded.sequence, sequence, "{case}");
        assert_eq!(encode_frame(&message, sequence), frame, "{case}");
    }
}
