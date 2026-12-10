//! `Buffer.from(text, "base64")` of the Electron app's Node (tools/record-base64.cjs, run in Electron) against
//! `node_base64_decode`: how the child decodes the bytes of a marketplace download.
use codebot_local_server::marketplace::node_base64_decode;

#[test]
fn decodes_like_the_electron_node() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/base64.json")).expect("fixtures/base64.json");
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(cases.len() > 400);
    for case in cases {
        let text = case[0].as_str().expect("text");
        let expected = case[1].as_str().expect("hex");
        let decoded: String = node_base64_decode(text).iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(decoded, expected, "{text:?}");
    }
}
