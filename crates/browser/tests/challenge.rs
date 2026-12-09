//! Challenge detection on local pages (no network) and through the host `challenge` method. Needs Chrome.
mod common;
use codebot_browser::{challenge, host::Host, tab::WaitUntil};
use common::*;
use serde_json::json;
use std::time::Duration;
use tokio::sync::mpsc;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detects_known_check_pages() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (b, _root) = launch("challenge", codebot_browser::tab::DialogPolicy::Manual).await;
    let t = b.open_tab("about:blank").await.unwrap();
    // (page, vendor, kind, signal)
    let cases = [
        ("ch-clean", None),
        ("ch-cloudflare", Some(("cloudflare", "non-interactive", "cloudflare-challenge-markup"))),
        ("ch-incapsula", Some(("imperva", "block", "incapsula-incident"))),
        ("ch-blocked", Some(("generic", "block", "block-text"))),
        ("ch-captcha-text", Some(("generic", "interactive", "captcha-text"))),
        ("ch-recaptcha", Some(("recaptcha", "interactive", "recaptcha-frame"))),
        ("ch-puzzle", Some(("recaptcha", "interactive", "recaptcha-frame"))),
        ("ch-akamai", Some(("akamai", "block", "akamai-reference"))),
    ];
    for (page, want) in cases {
        t.navigate(&format!("http://127.0.0.1:{port}/{page}.html"), WaitUntil::Load, Duration::from_secs(15)).await.unwrap();
        let got = challenge::detect(&t, &[]).await;
        let got = got.as_ref().map(|d| (d.vendor.as_str(), d.kind.as_str(), d.signal.as_str()));
        assert_eq!(got, want, "page {page}");
    }
    // The checkbox of the reCAPTCHA widget: 8 px margin + 28, vertical middle of the 78 px frame (top 50 below the paragraph).
    t.navigate(&format!("http://127.0.0.1:{port}/ch-recaptcha.html"), WaitUntil::Load, Duration::from_secs(15)).await.unwrap();
    let d = challenge::detect(&t, &[]).await.unwrap();
    assert_eq!(d.checkbox.map(|c| (c.x, c.y)), Some((36.0, 89.0)));
    assert!(!d.puzzle);
    // The puzzle frame is large and visible.
    t.navigate(&format!("http://127.0.0.1:{port}/ch-puzzle.html"), WaitUntil::Load, Duration::from_secs(15)).await.unwrap();
    let d = challenge::detect(&t, &[]).await.unwrap();
    assert!(d.puzzle && d.checkbox.is_none());
    // Only http(s) pages are checked.
    t.navigate(&file_url("ch-incapsula"), WaitUntil::Load, Duration::from_secs(15)).await.unwrap();
    assert!(challenge::detect(&t, &[]).await.is_none());
    b.close().await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_challenge_method_describes_and_remembers() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let root = temp_dir("challenge-host");
    let (tx, mut rx) = mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let host = Host::new(tx);
    host.handle("launch", json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl")})).await.unwrap();
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    let id = tab["tabId"].as_str().unwrap().to_string();
    let go = |page: &str| json!({"tabId": id, "url": format!("http://127.0.0.1:{port}/{page}.html"), "waitUntil": "load"});
    host.handle("navigate", go("ch-blocked")).await.unwrap();
    let r = host.handle("challenge", json!({"tabId": id, "wait": true, "document": 1})).await.unwrap();
    assert_eq!(r["challenge"]["status"], "blocked");
    assert_eq!(r["challenge"]["vendor"], "generic");
    host.handle("navigate", go("ch-recaptcha")).await.unwrap();
    let r = host.handle("challenge", json!({"tabId": id, "wait": true, "document": 2})).await.unwrap();
    assert_eq!(r["challenge"]["status"], "click-once");
    assert_eq!(r["challenge"]["target"], json!({"kind": "point", "x": 36, "y": 89}));
    host.handle("navigate", go("ch-clean")).await.unwrap();
    let r = host.handle("challenge", json!({"tabId": id, "wait": true, "document": 3})).await.unwrap();
    assert!(r["challenge"].is_null());
    let r = host.handle("challenge", json!({"tabId": id, "wait": true, "document": 3, "httpSignIn": true})).await.unwrap();
    assert_eq!(r["challenge"]["vendor"], "http-sign-in");
    host.shutdown().await;
    server.abort();
}
