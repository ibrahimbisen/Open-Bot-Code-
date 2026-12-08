//! Pane input (user view): pointer, keys, paste, cut, selection, wheel, IME commit. Needs Chrome.
mod common;
use codebot_browser::{
    pane::PaneInput,
    tab::{DialogPolicy, Tab, WaitUntil},
};
use common::*;
use serde_json::json;
use std::time::Duration;

async fn input(tab: &Tab, v: serde_json::Value) {
    tab.pane_input(&PaneInput::parse(&v).unwrap())
        .await
        .unwrap();
}

async fn value(tab: &Tab) -> String {
    tab.eval("document.getElementById('f').value")
        .await
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pane_input_reaches_the_page() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (b, root) = launch("pane", DialogPolicy::Manual).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(
        &file_url("19-pane"),
        WaitUntil::Load,
        Duration::from_secs(20),
    )
    .await
    .unwrap();

    // click into the field with pointer events
    for action in ["move", "down", "up"] {
        input(&tab, json!({"type": "pointer", "action": action, "x": 60, "y": 35, "button": "left", "clickCount": 1})).await;
    }
    assert_eq!(
        tab.eval("document.activeElement.id").await.unwrap(),
        json!("f")
    );

    // typing: down, char, up
    for ch in ["h", "i"] {
        let code = format!("Key{}", ch.to_uppercase());
        input(
            &tab,
            json!({"type": "key", "action": "down", "key": ch, "code": code, "text": ""}),
        )
        .await;
        input(
            &tab,
            json!({"type": "key", "action": "char", "key": ch, "code": code, "text": ch}),
        )
        .await;
        input(
            &tab,
            json!({"type": "key", "action": "up", "key": ch, "code": code, "text": ""}),
        )
        .await;
    }
    assert_eq!(value(&tab).await, "hi");
    assert_eq!(
        tab.eval("document.getElementById('log').textContent")
            .await
            .unwrap(),
        json!("d:h;d:i;")
    );

    // paste, IME commit
    input(&tab, json!({"type": "paste", "text": " there"})).await;
    assert_eq!(value(&tab).await, "hi there");
    input(&tab, json!({"type": "ime", "text": " ✓", "commit": true})).await;
    assert_eq!(value(&tab).await, "hi there ✓");

    // select all (ctrl+a) then read the selection and cut it
    input(&tab, json!({"type": "key", "action": "down", "key": "a", "code": "KeyA", "text": "", "modifiers": 2})).await;
    input(&tab, json!({"type": "key", "action": "up", "key": "a", "code": "KeyA", "text": "", "modifiers": 2})).await;
    assert_eq!(
        tab.selection_text(100).await.unwrap().as_deref(),
        Some("hi there ✓")
    );
    assert_eq!(
        tab.selection_text(3).await.unwrap(),
        None,
        "longer than max"
    );
    input(&tab, json!({"type": "cut", "text": "hi there ✓"})).await;
    assert_eq!(value(&tab).await, "");

    // wheel scrolls the page
    input(&tab, json!({"type": "pointer", "action": "wheel", "x": 300, "y": 300, "button": "left", "deltaX": 0, "deltaY": 400})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        tab.title().await.unwrap().starts_with("scrolled:"),
        "wheel did not scroll"
    );

    b.close().await;
    let _ = std::fs::remove_dir_all(root);
}
