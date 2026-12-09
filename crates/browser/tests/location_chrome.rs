//! Location through the host in a real Chrome: the page asks, the host raises a permission request, the answer sets
//! the geolocation override and lets the page read it (and the TS rules: decision per tab and origin, "always allow"
//! per owner, drop on navigation to another origin).
mod common;
use codebot_browser::host::Host;
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc::Receiver;

async fn open(host: &Arc<Host>, url: &str, thread: &str) -> String {
    host.handle("openTab", json!({"url": url, "ownerThreadId": thread})).await.unwrap()["tabId"].as_str().unwrap().to_string()
}

/// The next `permission.request` event of `tab` that carries a question.
async fn question(rx: &mut Receiver<Value>, tab: &str) -> Value {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        let ev = tokio::time::timeout(left, rx.recv()).await.expect("a permission request in time").expect("events");
        let p = &ev["payload"];
        if ev["event"] == "browser" && p["kind"] == "permission.request" && p["tabId"] == tab && !p["request"].is_null() {
            return p["request"].clone();
        }
    }
}

async fn result(host: &Arc<Host>, tab: &str, index: usize) -> Value {
    assert!(wait_true(host, tab, &format!("window.results.length > {index}"), 8_000).await, "no result {index}");
    host.handle("eval", json!({"tabId": tab, "expression": format!("window.results[{index}]")})).await.unwrap()["value"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_asks_and_the_answer_sets_the_position() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (host, _root, mut rx) = host("location", json!({})).await;
    let url = format!("http://127.0.0.1:{port}/geo.html");
    let place = json!({"latitude": 48.2082, "longitude": 16.3738, "accuracyMeters": null});

    // Allow with a position: the page gets it, with the default accuracy 50.
    let a = open(&host, &url, "t1").await;
    host.handle("eval", json!({"tabId": a, "expression": "window.start()"})).await.unwrap();
    let q = question(&mut rx, &a).await;
    assert_eq!(q["origin"], format!("http://127.0.0.1:{port}"));
    assert_eq!(q["permission"], "geolocation");
    assert_eq!(host.handle("locationRequest", json!({"tabId": a})).await.unwrap()["request"]["id"], q["id"]);
    host.handle("locationAnswer", json!({"tabId": a, "requestId": q["id"], "allow": true, "location": place})).await.unwrap();
    let r = result(&host, &a, 0).await;
    assert_eq!(r["ok"], true, "{r}");
    assert!((r["lat"].as_f64().unwrap() - 48.2082).abs() < 1e-6 && (r["lon"].as_f64().unwrap() - 16.3738).abs() < 1e-6, "{r}");
    assert_eq!(r["acc"].as_f64().unwrap(), 50.0);
    assert!(host.handle("locationRequest", json!({"tabId": a})).await.unwrap()["request"].is_null());
    // The decision stands for this origin: a second call is answered at once, no new question.
    host.handle("eval", json!({"tabId": a, "expression": "window.start()"})).await.unwrap();
    assert_eq!(result(&host, &a, 1).await["ok"], true);

    // Deny: the page gets PERMISSION_DENIED (1).
    let b = open(&host, &url, "t2").await;
    host.handle("eval", json!({"tabId": b, "expression": "window.start()"})).await.unwrap();
    let q = question(&mut rx, &b).await;
    host.handle("locationAnswer", json!({"tabId": b, "requestId": q["id"], "allow": false})).await.unwrap();
    assert_eq!(result(&host, &b, 0).await, json!({"ok": false, "code": 1}));

    // Always allow for the owner: another tab of the same owner is answered without a question, with the same position.
    let c = open(&host, &url, "t3").await;
    host.handle("tabsFlags", json!({"tabId": c, "held": false})).await.unwrap();
    host.handle("eval", json!({"tabId": c, "expression": "window.start()"})).await.unwrap();
    let q = question(&mut rx, &c).await;
    host.handle("locationAnswer", json!({"tabId": c, "requestId": q["id"], "allow": true, "always": true, "location": {"latitude": 1.5, "longitude": 2.5, "accuracyMeters": 7.0}})).await.unwrap();
    let r = result(&host, &c, 0).await;
    assert_eq!((r["lat"].as_f64(), r["acc"].as_f64()), (Some(1.5), Some(7.0)), "{r}");
    let d = open(&host, &url, "t3").await;
    host.handle("eval", json!({"tabId": d, "expression": "window.start()"})).await.unwrap();
    let r = result(&host, &d, 0).await;
    assert_eq!((r["ok"].as_bool(), r["lon"].as_f64(), r["acc"].as_f64()), (Some(true), Some(2.5), Some(7.0)), "{r}");
    assert!(host.handle("locationRequest", json!({"tabId": d})).await.unwrap()["request"].is_null());

    // Navigating to another origin drops the decision: the next call asks again.
    host.handle("navigate", json!({"tabId": a, "url": format!("http://localhost:{port}/geo.html")})).await.unwrap();
    host.handle("eval", json!({"tabId": a, "expression": "window.start()"})).await.unwrap();
    let q = question(&mut rx, &a).await;
    assert_eq!(q["origin"], format!("http://localhost:{port}"));
    // A tab without an owner and a private/secret tab are refused at once.
    let u = host.handle("openTab", json!({"url": url})).await.unwrap()["tabId"].as_str().unwrap().to_string();
    host.handle("eval", json!({"tabId": u, "expression": "window.start()"})).await.unwrap();
    assert_eq!(result(&host, &u, 0).await, json!({"ok": false, "code": 1}));

    host.shutdown().await;
    server.abort();
}
