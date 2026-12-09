//! Replays `tests/fixtures/display-references.json` (recorded by `tools/record-display-references.ts` from the real
//! `displayMessageReferences` and `chatTagReferences`).
use codebot_runtime::service::RuntimeService;
use serde_json::Value;

fn fixture() -> Value {
    let path = format!(
        "{}/tests/fixtures/display-references.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .expect("json")
}

#[test]
fn display_message_references_match_ts() {
    let all = fixture();
    let service = RuntimeService::new();
    let cases = all["cases"].as_array().unwrap();
    assert!(cases.len() >= 550, "{}", cases.len());
    for case in cases {
        let got = service
            .call(
                "runtime:displayReferences.displayMessageReferences",
                &case["input"],
            )
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(got, case["result"], "input {}", case["input"]);
    }
}

#[test]
fn chat_tag_references_match_ts() {
    let all = fixture();
    let service = RuntimeService::new();
    let refs = all["refs"].as_array().unwrap();
    assert!(refs.len() >= 140, "{}", refs.len());
    for case in refs {
        let got = service
            .call(
                "runtime:displayReferences.chatTagReferences",
                &case["input"],
            )
            .unwrap();
        assert_eq!(got, case["result"], "input {}", case["input"]);
    }
}
