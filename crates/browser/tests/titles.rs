//! The title of a tab reaches the app: Chrome sends `Target.targetInfoChanged` for navigations only (its title then is
//! the address, `127.0.0.1:<port>/page.html`), so the host reads the title again when the page has loaded and every
//! two seconds while there are tabs, and sends `tab.updated` for each change. Regression test for the e2e `browser`
//! check (a hosted tab kept the address as its title). Uses the pinned test Chrome only.
mod common;
use codebot_browser::host::Host;
use common::*;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc::Receiver;

/// The first `tab.updated` of `tab` whose title is `title`, within `ms`.
async fn title_event(rx: &mut Receiver<Value>, tab: &Value, title: &str, ms: u64) -> Option<Value> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(v)) if v["payload"]["kind"] == "tab.updated" && v["payload"]["tabId"] == *tab && v["payload"]["title"] == title => {
                return Some(v["payload"].clone());
            }
            Ok(Some(_)) => {}
            _ => return None,
        }
    }
}

async fn listed_title(host: &std::sync::Arc<Host>, tab: &Value) -> String {
    let tabs = host.handle("tabs", json!({})).await.unwrap();
    tabs.as_array().unwrap().iter().find(|t| t["tabId"] == *tab).map(|t| t["title"].as_str().unwrap_or("").to_string()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_title_reaches_the_app_after_load_and_when_the_page_changes_it() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, _server) = serve().await;
    let root = temp_dir("titles");
    let (tx, mut rx) = tokio::sync::mpsc::channel(512);
    let host = Host::new(tx);
    host.handle("launch", json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl"), "lazy": true}))
        .await
        .unwrap();
    // As the app opens a hosted tab: a blank tab first, then the page.
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap()["tabId"].clone();
    let url = format!("http://127.0.0.1:{port}/01-form.html");
    host.handle("navigate", json!({"tabId": tab, "url": url, "waitUntil": "load"})).await.unwrap();
    // Load: at once, long before the two-second read.
    let loaded = title_event(&mut rx, &tab, "01-form", 1_500).await.expect("tab.updated with the page title after the load");
    assert_eq!(loaded["url"], url.as_str());
    assert_eq!(listed_title(&host, &tab).await, "01-form");

    // A title the page's script sets later (no navigation): within the two-second read.
    host.handle("eval", json!({"tabId": tab, "expression": "document.title = 'Set by the page'"})).await.unwrap();
    assert!(title_event(&mut rx, &tab, "Set by the page", 5_000).await.is_some(), "tab.updated after document.title changed");
    assert_eq!(listed_title(&host, &tab).await, "Set by the page");

    // The next page of the same tab.
    host.handle("navigate", json!({"tabId": tab, "url": format!("http://127.0.0.1:{port}/02-links.html"), "waitUntil": "load"}))
        .await
        .unwrap();
    assert!(title_event(&mut rx, &tab, "02-links", 1_500).await.is_some(), "tab.updated with the next page's title");

    // Nothing more while nothing changes (the reads report changes only).
    let quiet = tokio::time::timeout(Duration::from_millis(4_500), async {
        loop {
            match rx.recv().await {
                Some(v) if v["payload"]["kind"] == "tab.updated" => return v,
                Some(_) => {}
                None => std::future::pending::<()>().await,
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "no tab.updated without a change: {quiet:?}");
    host.handle("close", json!({})).await.unwrap();
    let _ = std::fs::remove_dir_all(root);
}
