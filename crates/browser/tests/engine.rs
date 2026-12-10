//! Hover, check/uncheck and frames in other processes: the Rust tab replays scenarios (tests/scenarios)
//! and must produce what the REAL TS engine produced (goldens `engine-<name>.ts.json`, recorded by
//! `cargo run -p codebot-browser --example golden_engine` with `tools/ts-engine.ts`).
mod common;
mod scenario;
use codebot_browser::tab::{DialogPolicy, WaitUntil};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

/// The pointer path is random: how often the page sees `move`/`over`/`hover` in a row differs from run to run
/// (in TS too), so repeated pointer entries are collapsed. Clicks, changes and input stay exact.
fn norm_log(v: &Value) -> Value {
    let Some(s) = v.as_str() else { return v.clone() };
    let items: Vec<String> = serde_json::from_str(s).unwrap_or_default();
    let mut out: Vec<String> = vec![];
    for i in items {
        let pointer = i.contains("move:") || i.contains("over:") || i.contains("hover");
        if pointer && out.last() == Some(&i) {
            continue;
        }
        out.push(i);
    }
    json!(out)
}

/// Node ids differ between sessions.
fn norm_error(v: &Value) -> Value {
    let Some(s) = v.as_str() else { return v.clone() };
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("backendNodeId ") {
        out.push_str(&rest[..i + 14]);
        rest = &rest[i + 14..];
        out.push('N');
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out.push_str(rest);
    // Ref tokens in ambiguity lists: the revision counter is browser-wide here, per tab in TS; node ids differ per session.
    let mut refs = String::new();
    let mut rest = out.as_str();
    while let Some(i) = rest.find("ref=") {
        refs.push_str(&rest[..i + 4]);
        rest = &rest[i + 4..];
        let end = rest.find([' ', '\n']).unwrap_or(rest.len());
        let parts: Vec<&str> = rest[..end].split(':').collect();
        refs.push_str(&format!("R:{}:N", parts.get(1).copied().unwrap_or("")));
        rest = &rest[end..];
    }
    refs.push_str(rest);
    let out = refs;
    // Frame target ids (`<revision>:<32 hex>:<node>`) are different in every run.
    let b: Vec<char> = out.chars().collect();
    let mut norm = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == ':' && i + 33 < b.len() && b[i + 1..i + 33].iter().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()) && b[i + 33] == ':' {
            norm.push_str(":FRAME");
            i += 33;
        } else {
            norm.push(b[i]);
            i += 1;
        }
    }
    json!(norm)
}

fn norm(step: &Value) -> Value {
    let mut s = step.clone();
    if let Some(l) = s.get("log") {
        s["log"] = norm_log(l);
    }
    if let Some(e) = s.get("error") {
        s["error"] = norm_error(e);
    }
    if let Some(r) = s.get("result").and_then(|r| r.as_str())
        && r.starts_with('[')
    {
        s["result"] = norm_log(&json!(r));
    }
    s
}

const SCROLLBARS_15PX: &str = "(() => { const s = document.createElement('style'); \
    s.textContent = '::-webkit-scrollbar { width: 15px; height: 15px; }'; document.head.appendChild(s); })()";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_scenarios_match_ts() {
    if common::chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    // The same pointer path on every run (the TS path is random too; norm_log still collapses repeated pointer entries).
    codebot_browser::input::set_test_seed(0x9e37_79b9_7f4a_7c15);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (port, server) = common::serve().await;
    let (b, root) = common::launch("engine", DialogPolicy::Dismiss).await;
    let mut problems = vec![];
    for name in ["hover", "checks", "oopif", "targets", "targets-oopif", "recheck", "typing", "typing-oopif", "shots", "hover-oopif"] {
        let sc: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("tests/scenarios/{name}.json"))).unwrap()).unwrap();
        let golden: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("tests/golden/engine-{name}.ts.json"))).unwrap()).unwrap();
        let tab = b.open_tab("about:blank").await.unwrap();
        let url = format!("http://127.0.0.1:{port}/{}", sc["fixture"].as_str().unwrap());
        tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
        // The goldens were recorded with classic scrollbars (always there, 15 px). macOS uses overlay scrollbars (no
        // width) while a trackpad is in use, which changes the viewport size and the place of right-aligned elements:
        // the page gets 15 px scrollbars here whatever the computer's setting.
        tab.eval(SCROLLBARS_15PX).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let steps = sc["steps"].as_array().unwrap();
        let got = scenario::run(&tab, steps).await;
        let want = golden["steps"].as_array().unwrap();
        if got.len() != want.len() {
            problems.push(format!("{name}: {} steps, golden {}", got.len(), want.len()));
        }
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            if norm(g) != norm(w) {
                problems.push(format!("{name} step {i} ({}):\n  rust={}\n  ts  ={}", w["op"], norm(g), norm(w)));
            }
        }
        tab.close().await.unwrap();
    }
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
    assert!(problems.is_empty(), "differences from TS:\n{}", problems.join("\n"));
}

/// Frame processes follow the page: after a reload and after a trip to another site the frame is read again,
/// and a ref of a frame that is gone reports the TS text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frames_follow_reloads_and_gone_frames_are_reported() {
    if common::chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = common::serve().await;
    let (b, root) = common::launch("engine-frames", DialogPolicy::Dismiss).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    let url = format!("http://127.0.0.1:{port}/20-oopif.html");
    let frame_names = |s: &codebot_browser::snapshot::Snapshot| -> Vec<String> {
        s.elements.iter().filter(|e| !e["frame"].is_null() && e["ref"].as_str().is_some_and(|r| !r.contains(":main:"))).map(|e| e["name"].as_str().unwrap_or("").to_string()).collect()
    };
    tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let first = tab.snapshot(true).await.unwrap();
    assert_eq!(frame_names(&first), ["Child button", "Child agree", "Child name", "Child pick"]);
    let child_ref = first.elements[1]["ref"].as_str().unwrap().to_string();
    // Another site and back: the old frame session is gone, the new one is attached.
    tab.navigate(&format!("http://127.0.0.1:{port}/12-actions.html"), WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let plain = tab.snapshot(true).await.unwrap();
    assert!(frame_names(&plain).is_empty());
    let stale = tab.click_ref(&child_ref).await.unwrap_err().to_string();
    assert!(stale.contains("Take a fresh snapshot"), "{stale}");
    tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let again = tab.snapshot(true).await.unwrap();
    assert_eq!(frame_names(&again).len(), 4);
    tab.close().await.unwrap();
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}
