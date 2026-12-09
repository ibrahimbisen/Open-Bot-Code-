//! The location request state machine against a trace recorded from the real TS `BrowserLocationRequests`
//! (`tools/ts-location.ts`, 400 seeded random operations on 4 tabs, 3 owners, 3 origins).
use codebot_browser::location::*;
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[test]
fn replays_the_ts_trace() {
    let g: Value = serde_json::from_str(include_str!("golden/location.ts.json")).unwrap();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let l2 = log.clone();
    let mut r = LocationRequests::new(move |t| l2.lock().unwrap().push(format!("changed {t}")));
    let (ops, trace) = (g["ops"].as_array().unwrap(), g["trace"].as_array().unwrap());
    assert_eq!(ops.len(), trace.len());
    for (i, (op, want)) in ops.iter().zip(trace).enumerate() {
        log.lock().unwrap().clear();
        let tab = op["tab"].as_str().unwrap_or("").to_string();
        let s = |k: &str| op[k].as_str().unwrap_or("").to_string();
        let mut result = Value::Null;
        match op["op"].as_str().unwrap() {
            "ask" => {
                let (l, name) = (log.clone(), s("name"));
                r.ask(&tab, &s("owner"), &s("origin"), 0, Box::new(move |granted| l.lock().unwrap().push(format!("{name}={granted}"))));
            }
            "decide" => {
                let id = if op["bad"] == true { "no-such-request".to_string() } else { r.request(&tab).map(|p| p.id).unwrap_or("no-pending".into()) };
                result = r.decide(&tab, &id, op["allow"] == true, op["always"].as_str()).into();
            }
            "navigated" => result = r.navigated(&tab, op["origin"].as_str()).into(),
            "forget" => r.forget(&tab),
            "allowed" => result = r.allowed(&tab, &s("owner"), &s("origin")).into(),
            "request" => result = r.request(&tab).map(|p| p.origin).into(),
            "clear" => r.clear(),
            other => panic!("op {other}"),
        }
        assert_eq!(result, want["result"], "step {i} {op}");
        assert_eq!(Value::from(log.lock().unwrap().clone()), want["log"], "step {i} {op}");
        assert_eq!(r.request(&tab).map(|p| p.origin).into_iter().collect::<Vec<_>>(), want["request"].as_str().into_iter().map(String::from).collect::<Vec<_>>(), "step {i}");
    }
    let h = &g["helpers"];
    assert_eq!(always_key("agent:a", "https://x.test"), h["key"].as_str().unwrap());
    let origins: Vec<Option<String>> = ["https://a.test:8443/x?y#z", "file:///x", "not a url", "http://h.test/", "ftp://h.test/"].iter().map(|u| origin_of(u)).collect();
    assert_eq!(Value::from(origins.iter().map(|o| o.clone().map(Value::from).unwrap_or(Value::Null)).collect::<Vec<_>>()), h["origins"]);
    let owners = [owner_of(Some("a"), Some("t")), owner_of(None, Some("t")), owner_of(None, None)];
    assert_eq!(Value::from(owners.iter().map(|o| o.clone().map(Value::from).unwrap_or(Value::Null)).collect::<Vec<_>>()), h["owners"]);
}
