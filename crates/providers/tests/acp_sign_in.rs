//! The ACP sign-in state machine against the dialogue and outcome of the TypeScript
//! `startAcpAuthentication` for scripted agents (`tests/ts/record-acp-sign-in.ts`).

use codebot_providers::acp_sign_in::*;
use serde_json::Value;

fn options(case: &Value) -> SignInOptions {
    let o = &case["options"];
    SignInOptions {
        method_id: "m1".into(),
        logout: o["logout"].as_bool().unwrap_or(false),
        logout_only: o["logoutOnly"].as_bool().unwrap_or(false),
        sign_out_method: o["signOutMethod"].as_str().map(str::to_string),
        delegated: case["delegated"].as_bool().unwrap_or(false),
        open_sign_in_page: match case["opener"].as_str() {
            Some("google") => Some(SignInPageSite::Google),
            Some("devin") => Some(SignInPageSite::Devin),
            _ => None,
        },
        platform: match case["platform"].as_str() {
            Some("linux") => Platform::Linux,
            Some("win32") => Platform::Windows,
            _ => Platform::Mac,
        },
    }
}

#[test]
fn sign_in_dialogues_match_the_ts_code() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/acp-sign-in.cases.json")).unwrap();
    assert!(cases.len() >= 30);
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let (mut flow, first) = SignInFlow::new(options(case), Box::new(|t| t.to_string()));
        let mut actions = first;
        let wire = case["wire"].as_array().unwrap();
        let page_url = case["script"]["openOn"]["url"].as_str();
        let open_method = case["script"]["openOn"]["method"].as_str();
        for entry in wire {
            if entry["dir"] == "c2a" {
                if let (Some(url), Some(method)) = (page_url, open_method)
                    && entry["msg"]["method"].as_str() == Some(method)
                {
                    actions.extend(flow.on_page_text(&format!("{url}\n")));
                }
                continue;
            }
            actions.extend(flow.on_line(&entry["msg"].to_string()));
        }
        let message = case["message"].as_str();
        if !flow.is_settled() {
            match message {
                Some(m) if m == text::STOPPED => actions.extend(flow.on_exit()),
                Some(_) => actions.extend(flow.on_timeout()),
                None => panic!("{name}: Rust never settled"),
            }
        }
        // Messages sent to the agent equal what the TS client wrote.
        let sent: Vec<Value> = actions
            .iter()
            .filter_map(|a| if let Action::Send(v) = a { Some(v.clone()) } else { None })
            .collect();
        let wanted: Vec<Value> = wire
            .iter()
            .filter(|e| e["dir"] == "c2a")
            .map(|e| {
                let mut msg = e["msg"].clone();
                msg.as_object_mut().unwrap().remove("jsonrpc");
                msg
            })
            .collect();
        assert_eq!(sent, wanted, "{name}: messages sent");
        let settled: Vec<&Result<(), String>> = actions.iter().filter_map(|a| if let Action::Settle(r) = a { Some(r) } else { None }).collect();
        assert_eq!(settled.len(), 1, "{name}: settled once");
        match settled[0] {
            Ok(()) => assert!(case["ok"].as_bool().unwrap(), "{name}: expected failure {message:?}"),
            Err(m) => {
                assert!(!case["ok"].as_bool().unwrap(), "{name}: expected success, got {m}");
                assert_eq!(Some(m.as_str()), message, "{name}: message");
            }
        }
        let opened: Vec<&str> = actions.iter().filter_map(|a| if let Action::OpenPage(u) = a { Some(u.as_str()) } else { None }).collect();
        let want_opened: Vec<&str> = case["opened"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(opened, want_opened, "{name}: opened pages");
        let urls: Vec<&str> = actions.iter().filter_map(|a| if let Action::SignInUrl(u) = a { Some(u.as_str()) } else { None }).collect();
        let want_urls: Vec<&str> = case["urls"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(urls, want_urls, "{name}: sign-in urls");
        // `registerSecretValue` of the opened page and the delegated link (`acp-sign-in.ts:135`, `:224`): RP-017.
        for link in opened.iter().chain(urls.iter()) {
            let logged = codebot_runtime::redaction::redact_text(&format!("open {link} now"));
            assert!(!logged.contains(link), "{name}: {logged}");
        }
    }
}

#[test]
fn reason_is_short_and_clean() {
    let id = |t: &str| t.to_string();
    assert_eq!(sign_in_reason(Some("  a \n b  "), &id).as_deref(), Some("a b"));
    assert_eq!(sign_in_reason(Some("   "), &id), None);
    assert_eq!(sign_in_reason(None, &id), None);
    let long = "é".repeat(250);
    let cut = sign_in_reason(Some(&long), &id).unwrap();
    assert_eq!(cut.chars().count(), 200);
    assert!(cut.ends_with('…'));
}
