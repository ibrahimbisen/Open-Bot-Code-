//! The agents' browser over its life in the host: a lazy launch starts it with the first tab, an idle close stops it when
//! no tab is left (and the next tab starts it again), a browser that dies is reported and replaced, the person's own
//! browser profiles are refused, and without any browser the host says `NO_BROWSER`. Uses the pinned test Chrome only.
mod common;
use codebot_browser::host::Host;
use common::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc::Receiver;

fn lazy_host(tag: &str, extra: Value) -> (Arc<Host>, Receiver<Value>, Value) {
    let root = temp_dir(tag);
    let (tx, rx) = tokio::sync::mpsc::channel(512);
    let host = Host::new(tx);
    let mut p = json!({"profile": root.join("profile"), "chromeRoot": chrome_root(), "downloadDir": root.join("dl"), "lazy": true});
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        p[k] = v;
    }
    (host, rx, p)
}

/// The next event of `kind` within `ms` (other events are skipped).
async fn next_event(rx: &mut Receiver<Value>, kind: &str, ms: u64) -> Option<Value> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(v)) if v["payload"]["kind"] == kind => return Some(v["payload"].clone()),
            Ok(Some(_)) => {}
            _ => return None,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lazy_browser_starts_with_the_first_tab_and_closes_when_idle() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, mut rx, p) = lazy_host("lazy-idle", json!({"browserIdleCloseMs": 1_500}));
    let launched = host.handle("launch", p).await.unwrap();
    assert_eq!(launched["lazy"], true);
    assert_eq!(launched["browser"]["kind"], "downloaded", "{launched}");
    assert!(next_event(&mut rx, "browser.started", 300).await.is_none(), "nothing starts before a tab");
    assert_eq!(host.handle("tabs", json!({})).await.unwrap(), json!([]));
    assert_eq!(host.handle("downloads", json!({})).await.unwrap(), json!([]));

    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    let started = next_event(&mut rx, "browser.started", 5_000).await.expect("browser.started");
    let first_pid = started["pid"].as_u64().expect("pid");
    assert!(started["product"].as_str().unwrap_or("").contains("Chrome"), "{started}");
    // A tab keeps it running past the idle time.
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    assert!(host.handle("tabs", json!({})).await.unwrap().as_array().is_some_and(|t| !t.is_empty()));
    host.handle("closeTab", json!({"tabId": tab["tabId"]})).await.unwrap();
    let exited = next_event(&mut rx, "exited", 6_000).await.expect("idle close");
    assert_eq!(exited["reason"], "idle");
    assert_eq!(host.handle("tabs", json!({})).await.unwrap(), json!([]));

    // The next tab starts a new browser.
    host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    let again = next_event(&mut rx, "browser.started", 5_000).await.expect("started again");
    assert_ne!(again["pid"].as_u64(), Some(first_pid));
    host.handle("close", json!({})).await.unwrap();
    assert_eq!(next_event(&mut rx, "exited", 5_000).await.expect("closed")["reason"], "closed");
    assert!(host.handle("openTab", json!({})).await.is_err(), "closed: nothing starts again");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_dies_is_reported_and_the_next_tab_starts_a_new_one() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (host, mut rx, p) = lazy_host("crash", json!({}));
    host.handle("launch", p).await.unwrap();
    host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    let pid = next_event(&mut rx, "browser.started", 5_000).await.expect("started")["pid"].as_u64().expect("pid");
    // The test's own browser (its process group), never another one.
    let killed = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{pid}")]).status().unwrap();
    assert!(killed.success());
    assert_eq!(next_event(&mut rx, "exited", 10_000).await.expect("crash seen")["reason"], "crashed");
    assert_eq!(host.handle("tabs", json!({})).await.unwrap(), json!([]));
    let tab = host.handle("openTab", json!({"url": "about:blank"})).await.unwrap();
    assert!(tab["tabId"].is_string());
    assert_ne!(next_event(&mut rx, "browser.started", 5_000).await.expect("new browser")["pid"].as_u64(), Some(pid));
    host.shutdown().await;
}

#[tokio::test]
async fn without_any_browser_the_host_says_no_browser() {
    let empty = temp_dir("no-browser");
    // Lazy: the launch answers that there is no program; the first tab fails with the NO_BROWSER text.
    let (host, _rx, mut p) = lazy_host("no-browser-lazy", json!({}));
    p["chromeRoot"] = json!(empty);
    let launched = host.handle("launch", p.clone()).await.unwrap();
    assert_eq!(launched["browser"], Value::Null);
    let e = host.handle("openTab", json!({})).await.unwrap_err().to_string();
    assert!(e.starts_with(codebot_browser::download::NO_BROWSER), "{e}");
    // Not lazy: the launch itself fails, and the host stays free for another launch.
    let (host, _rx, mut p) = lazy_host("no-browser", json!({}));
    p["chromeRoot"] = json!(empty);
    p["lazy"] = json!(false);
    let e = host.handle("launch", p.clone()).await.unwrap_err().to_string();
    assert!(e.starts_with(codebot_browser::download::NO_BROWSER), "{e}");
    assert!(host.handle("launch", p).await.is_err());
    // An explicit program that is not there is its own error.
    let (host, _rx, mut p) = lazy_host("no-program", json!({}));
    p["chromePath"] = json!(empty.join("chrome"));
    let e = host.handle("launch", p).await.unwrap_err().to_string();
    assert!(e.starts_with("The browser program was not found"), "{e}");
}

#[tokio::test]
async fn a_profile_of_the_persons_own_browser_is_refused() {
    // Only the path is compared (and resolved where it exists); nothing in it is opened or changed.
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else { return };
    let home = std::path::PathBuf::from(home);
    let own = match std::env::consts::OS {
        "macos" => home.join("Library/Application Support/Google/Chrome"),
        "windows" => match std::env::var_os("LOCALAPPDATA") {
            Some(local) => std::path::PathBuf::from(local).join(r"Google\Chrome\User Data"),
            None => return,
        },
        _ => home.join(".config/google-chrome"),
    };
    for profile in [own.clone(), own.join("Default")] {
        let (host, _rx, mut p) = lazy_host("own-profile", json!({}));
        p["profile"] = json!(profile);
        let e = host.handle("launch", p).await.unwrap_err().to_string();
        assert!(e.contains("never uses a profile of your own browser"), "{e}");
    }
}
