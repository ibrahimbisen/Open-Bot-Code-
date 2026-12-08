//! Protocol-version guard: unknown control messages must fail loudly.
use codebot_claude::protocol::{self, CLI_TO_HOST, HOST_TO_CLI, ProtocolError};

#[test]
fn unknown_cli_control_request_is_an_error() {
    let line = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"brand_new_thing"}}"#;
    match protocol::parse_line(line) {
        Err(ProtocolError::UnknownControlRequest(s)) => assert_eq!(s, "brand_new_thing"),
        other => panic!("expected UnknownControlRequest, got {other:?}"),
    }
}

#[test]
fn known_requests_parse() {
    for st in CLI_TO_HOST {
        let line = format!(r#"{{"type":"control_request","request_id":"r","request":{{"subtype":"{st}"}}}}"#);
        assert!(protocol::parse_line(&line).is_ok(), "{st}");
    }
}

#[test]
fn bad_json_is_an_error() {
    assert!(matches!(protocol::parse_line("not json"), Err(ProtocolError::BadJson(_))));
}

#[test]
fn unverified_version_is_flagged() {
    assert!(protocol::is_verified_version("2.1.336"));
    assert!(!protocol::is_verified_version("2.1.337"));
}

/// Every control subtype in the shipped SDK typings must be known to this crate (skipped when the SDK is absent).
#[test]
fn sdk_typings_have_no_unknown_subtypes() {
    let candidates = [
        std::env::var("CLAUDE_SDK_DTS").unwrap_or_default(),
        "node_modules/@anthropic-ai/claude-agent-sdk/sdk.d.ts".into(),
        "/Users/ibrahimbisen/Library/CloudStorage/CloudSync-CloudSync/Applications/Open Bot Code/CodeBot/node_modules/@anthropic-ai/claude-agent-sdk/sdk.d.ts".into(),
    ];
    let Some(text) = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()) else {
        eprintln!("SDK typings not found; skipping");
        return;
    };
    let mut unknown = Vec::new();
    for chunk in text.split("declare type SDKControl").skip(1) {
        let head: String = chunk.chars().take(400).collect();
        if !head.contains("Request = {") {
            continue;
        }
        if let Some(i) = head.find("subtype: '") {
            let rest = &head[i + 10..];
            let st = &rest[..rest.find('\'').unwrap_or(0)];
            if !HOST_TO_CLI.contains(&st) && !CLI_TO_HOST.contains(&st) && !["control_request_progress"].contains(&st) {
                unknown.push(st.to_string());
            }
        }
    }
    assert!(unknown.is_empty(), "control subtypes unknown to codebot-claude: {unknown:?}");
}
