//! Identity functions against the real TS output (`tools/ts-identity.ts`).
use codebot_browser::{computer::is_target_host, identity::*};
use serde_json::Value;

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/identity.ts.json")).unwrap()
}

fn pairs(v: &[(String, String)]) -> Value {
    Value::Object(v.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect())
}

#[test]
fn user_agents_match_ts() {
    let g = golden();
    for c in g["sessionAgents"].as_array().unwrap() {
        let agent = c["agent"].as_str().unwrap();
        assert_eq!(session_browser_user_agent(agent), c["out"].as_str().unwrap(), "{agent:?}");
    }
    for c in g["requestAgents"].as_array().unwrap() {
        let (url, agent) = (c["url"].as_str().unwrap(), c["agent"].as_str().unwrap());
        assert_eq!(browser_request_user_agent(url, agent, "40.1.0"), c["out"].as_str().unwrap(), "{url} {agent:?}");
    }
}

#[test]
fn client_hints_match_ts() {
    let g = golden();
    for c in g["hints"].as_array().unwrap() {
        let (v, p) = (c["chromeVersion"].as_str().unwrap(), c["platform"].as_str().unwrap());
        assert_eq!(pairs(&client_hints(v, p)), c["out"], "{v} {p}");
    }
    let high = g["high"].as_array().unwrap();
    assert!(high.len() > 500);
    for c in high {
        let s = HintSystem { chrome_version: c["chromeVersion"].as_str().unwrap(), platform: c["platform"].as_str().unwrap(), arch: c["arch"].as_str().unwrap(), system_version: c["systemVersion"].as_str().unwrap() };
        assert_eq!(pairs(&high_entropy_client_hints(&s)), c["out"], "{c}");
    }
}

#[test]
fn accept_ch_tracking_matches_ts() {
    let g = golden();
    let mut h = HintRequests::default();
    let mut seen = 0;
    for s in g["steps"].as_array().unwrap() {
        let url = s["url"].as_str().unwrap();
        if s["op"] == "note" {
            let headers = &s["headers"];
            let values: Option<Vec<String>> = headers.as_object().and_then(|m| m.iter().find(|(k, _)| k.to_lowercase() == "accept-ch")).map(|(_, v)| v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect());
            h.note(url, values.as_deref());
        } else {
            let got = h.requested(url, s["page"].as_str().unwrap()).map(|set| {
                let mut v: Vec<&String> = set.iter().collect();
                v.sort();
                Value::from(v.into_iter().cloned().collect::<Vec<_>>())
            });
            assert_eq!(got.unwrap_or(Value::Null), s["out"], "{s}");
            if !s["out"].is_null() {
                seen += 1;
            }
        }
    }
    assert!(seen > 5, "scenario never hit a stored origin");
}

#[test]
fn chrome_for_testing_identity_params() {
    let v = serde_json::json!({"product": "HeadlessChrome/158.0.8127.107", "userAgent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/158.0.8127.107 Safari/537.36"});
    let id = Identity::from_version(&v, "15.2.1", &["en-US".into(), "de-DE".into()]).unwrap();
    assert_eq!(id.user_agent, "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36");
    assert_eq!(id.accept_language, "en-US,en,de-DE,de");
    let p = id.override_params();
    let m = &p["userAgentMetadata"];
    assert_eq!(m["brands"], serde_json::json!([{"brand": "Not.A/Brand", "version": "24"}, {"brand": "Chromium", "version": "158"}]));
    assert_eq!(m["fullVersionList"], serde_json::json!([{"brand": "Not.A/Brand", "version": "24.0.0.0"}, {"brand": "Chromium", "version": "158.0.8127.107"}]));
    assert_eq!(m["mobile"], false);
    assert_eq!(m["model"], "");
    assert_eq!(m["formFactors"], serde_json::json!(["Desktop"]));
    if cfg!(target_os = "macos") {
        assert_eq!(m["platform"], "macOS");
        assert_eq!(m["platformVersion"], "15.2.1");
    }
    assert_eq!(p["acceptLanguage"], "en-US,en,de-DE,de");
}

#[test]
fn target_hosts_match_ts() {
    let g: Value = serde_json::from_str(include_str!("golden/egress-hosts.ts.json")).unwrap();
    for c in g.as_array().unwrap() {
        let host = c["host"].as_str().unwrap();
        assert_eq!(is_target_host(host), c["ok"].as_bool().unwrap(), "{host:?}");
    }
}
