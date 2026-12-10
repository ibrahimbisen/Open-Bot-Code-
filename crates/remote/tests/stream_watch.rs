//! `stream_watch::script` against `remoteDesktopStreamWatchScript` (tests/golden/record-stream-watch.ts): the same
//! text for each server id (quotes, controls, non-ASCII, U+2028) and encoder switch.
use codebot_remote::stream_watch;
use serde_json::Value;

#[test]
fn same_script_as_typescript() {
    let golden: Value = serde_json::from_str(include_str!("golden/golden-stream-watch.json")).unwrap();
    let cases = golden["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 10);
    for case in cases {
        let server = case["serverId"].as_str().unwrap();
        let switches = case["switchesEncoder"].as_bool().unwrap();
        assert_eq!(stream_watch::script(server, switches), case["script"].as_str().unwrap(), "{server:?} {switches}");
    }
}

#[test]
fn texts_match_the_catalog() {
    let catalog = include_str!("../../../packages/i18n/src/messages/en/error/remote.ts");
    let flat: String = catalog.split_whitespace().collect::<Vec<_>>().join(" ");
    for (key, text) in [
        ("streamTooSlowLowerQuality", stream_watch::TEXT_TOO_SLOW_LOWERED),
        ("streamTooSlow", stream_watch::TEXT_TOO_SLOW),
        ("noPictureSwitchEncoder", stream_watch::TEXT_NO_PICTURE),
    ] {
        assert!(flat.contains(&format!("\"error.remote.{key}\": \"{text}\"")), "{key}");
    }
}
