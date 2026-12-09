//! Lookups and user input across frames, also frames in other processes (127.0.0.1 page, localhost iframe):
//! page text, text lookup, focus, pane input (click, keys, paste, cut, selection), click target read, frame ids for checks.
//! The TS goldens of the same fixture (`engine-targets-oopif.ts.json`) cover resolve/click/type/wait in `tests/engine.rs`.
mod common;
use codebot_browser::{
    pane::PaneInput,
    snapshot,
    tab::{DialogPolicy, Tab, WaitUntil},
    target::{ResolveOpts, Target},
};
use common::*;
use serde_json::json;
use std::time::{Duration, Instant};

async fn input(tab: &Tab, v: serde_json::Value) {
    tab.pane_input(&PaneInput::parse(&v).unwrap()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lookups_and_user_input_reach_frames_in_other_processes() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (b, root) = launch("frames", DialogPolicy::Dismiss).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(&format!("http://127.0.0.1:{port}/24-targets-oopif.html"), WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    // The frame process is attached (its target id is what challenge detection gets as a frame id).
    assert_eq!(tab.child_target_ids().len(), 1);
    tab.snapshot(true).await.unwrap();

    // pageContains: the frame process is read too; text nowhere stays false.
    let soon = || Instant::now() + Duration::from_secs(5);
    assert!(tab.page_contains("Outer visible text", soon()).await.unwrap());
    assert!(tab.page_contains("Inside the other origin", soon()).await.unwrap());
    assert!(!tab.page_contains("nowhere in the page", soon()).await.unwrap());

    // text lookup (findText): button text in the frame, with the frame's target id
    let found = tab
        .semantic_candidates(&Target::Text { text: "Child only".into(), exact: false, nth: None }, &ResolveOpts::default(), 5)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].target_id.as_deref(), Some(tab.child_target_ids()[0].as_str()));
    assert_eq!(found[0].role, "button");

    // pane click into the frame's field: first find where it is (click target read through the frame)
    let rect = tab.eval("JSON.stringify(document.getElementById('f').getBoundingClientRect())").await.unwrap();
    let rect: serde_json::Value = serde_json::from_str(rect.as_str().unwrap()).unwrap();
    let (left, top) = (rect["left"].as_f64().unwrap(), rect["top"].as_f64().unwrap());
    let mut field = None;
    let mut button = None;
    for (step, dx) in (0..40).flat_map(|s| [30.0, 100.0, 170.0, 250.0].map(move |dx| (s, dx))) {
        let (x, y) = (left + dx, top + 4.0 * f64::from(step));
        match tab.click_target_at(x, y, true).await {
            Some((role, name)) if role == "textbox" && name == "Child name" => field = field.or(Some((x, y))),
            Some((role, name)) if role == "button" && name == "Child only" => button = button.or(Some((x, y))),
            _ => {}
        }
    }
    let (fx, fy) = field.expect("click target of the field in the frame");
    assert!(button.is_some(), "click target of the button in the frame");
    for action in ["down", "up"] {
        input(&tab, json!({"type": "pointer", "action": action, "x": fx, "y": fy, "button": "left", "clickCount": 1})).await;
    }
    for ch in ["h", "i"] {
        let code = format!("Key{}", ch.to_uppercase());
        for (action, text) in [("down", ""), ("char", ch), ("up", "")] {
            input(&tab, json!({"type": "key", "action": action, "key": ch, "code": code, "text": text})).await;
        }
    }
    input(&tab, json!({"type": "paste", "text": " x"})).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let log = tab.eval("JSON.stringify(window.__log)").await.unwrap();
    assert!(log.as_str().unwrap().contains("child:input:hi x"), "{log}");

    // focus: the page sees the frame element as the focused one (TS `collectFocus` reads the page session only)
    let focus = snapshot::collect_focus(tab.cdp(), Some(tab.session())).await.unwrap().unwrap();
    assert_eq!(focus["tag"], json!("iframe"));

    // selection and cut read the focused document in the other process
    input(&tab, json!({"type": "key", "action": "down", "key": "a", "code": "KeyA", "text": "", "modifiers": 2})).await;
    input(&tab, json!({"type": "key", "action": "up", "key": "a", "code": "KeyA", "text": "", "modifiers": 2})).await;
    assert_eq!(tab.selection_text(100).await.unwrap().as_deref(), Some("hi x"));
    input(&tab, json!({"type": "cut", "text": "hi x"})).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let log = tab.eval("JSON.stringify(window.__log)").await.unwrap();
    assert!(log.as_str().unwrap().ends_with("\"child:input:\"]"), "{log}");

    // resolve_target through a card scrub: a filled value cannot be named
    tab.scrub().add("4111111111111111", "123");
    let e = tab.resolve_target(&Target::Text { text: "4111111111111111".into(), exact: false, nth: None }, &ResolveOpts::default()).await.unwrap_err();
    assert_eq!(e.to_string(), "A target cannot name a filled card value.");

    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}
