//! Cookie banners through the host in a real Chrome: the TS script clicks the reject control of banners an agent's tab
//! shows, with the label list recorded from the real TS regexp (`tests/golden/consent.ts.json`).
mod common;
use common::*;
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn banners_are_refused_like_ts() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (host, _root, _rx) = host("consent", json!({})).await;
    let base = format!("http://127.0.0.1:{port}");
    let open = |url: String, owner: bool| {
        let host = host.clone();
        async move {
            let p = if owner { json!({"url": url, "ownerThreadId": "t1"}) } else { json!({"url": url}) };
            host.handle("openTab", p).await.unwrap()["tabId"].as_str().unwrap().to_string()
        }
    };
    let clicked = |tab: String, ms: u64| {
        let host = host.clone();
        async move { wait_true(&host, &tab, "window.clicked === true", ms).await }
    };

    // Every label of the TS matrix: clicked exactly when the TS regexp accepts it.
    let g: Value = serde_json::from_str(include_str!("golden/consent.ts.json")).unwrap();
    let first = g["matches"].as_array().unwrap().iter().find(|m| !m["text"].as_str().unwrap().is_empty()).unwrap();
    let tab = open(format!("{base}/consent-banner.html?{}", first["text"].as_str().unwrap().replace(' ', "%20")), true).await;
    let (mut yes, mut no) = (0, 0);
    for m in g["matches"].as_array().unwrap() {
        let text = m["text"].as_str().unwrap();
        if text.is_empty() {
            continue;
        }
        let url = format!("{base}/consent-banner.html?{}", text.replace(' ', "%20").replace('!', "%21"));
        host.handle("navigate", json!({"tabId": tab, "url": url})).await.unwrap();
        let want = m["match"].as_bool().unwrap();
        let got = clicked(tab.clone(), if want { 3_000 } else { 400 }).await;
        assert_eq!(got, want, "label {text:?} (normalised {:?})", m["normalised"]);
        if want { yes += 1 } else { no += 1 }
    }
    assert!(yes >= 30 && no >= 5, "{yes} {no}");

    // Known CMP selector: clicked whatever the label says.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-onetrust.html")})).await.unwrap();
    assert!(clicked(tab.clone(), 3_000).await, "onetrust selector");
    // A banner that appears later is found by the mutation observer.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-late.html?Reject%20all")})).await.unwrap();
    assert!(clicked(tab.clone(), 5_000).await, "late banner");
    // No cookie text near the button, or a link that leaves the page: not clicked.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-nobanner.html")})).await.unwrap();
    assert!(!clicked(tab.clone(), 600).await, "no banner");
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-link.html")})).await.unwrap();
    assert!(!clicked(tab.clone(), 600).await, "link with an address");

    // A tab nobody owns (a page the user opened) and a tab where a secret is being filled are left alone.
    let user = open(format!("{base}/consent-banner.html?Reject%20all"), false).await;
    assert!(!clicked(user.clone(), 600).await, "unowned tab");
    host.handle("tabsFlags", json!({"tabId": tab, "secret": true})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-banner.html?Reject%20all")})).await.unwrap();
    assert!(!clicked(tab.clone(), 600).await, "secret tab");
    host.handle("tabsFlags", json!({"tabId": tab, "secret": false})).await.unwrap();

    // The watcher stops on take-over: a banner that shows up afterwards is not clicked.
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-late.html?Reject%20all")})).await.unwrap();
    host.handle("tabsFlags", json!({"tabId": tab, "takeover": true})).await.unwrap();
    assert!(!clicked(tab.clone(), 2_000).await, "stopped by take-over");

    // The switch turns the feature off.
    host.handle("tabsFlags", json!({"tabId": tab, "takeover": false})).await.unwrap();
    host.handle("consentEnable", json!({"enabled": false})).await.unwrap();
    host.handle("navigate", json!({"tabId": tab, "url": format!("{base}/consent-onetrust.html")})).await.unwrap();
    assert!(!clicked(tab.clone(), 600).await, "disabled");

    host.shutdown().await;
    server.abort();
}
