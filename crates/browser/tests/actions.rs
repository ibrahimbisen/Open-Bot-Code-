//! Browser tests for the step-5 pieces: press guard, drag, file chooser, settle, target descriptions
//! (compared with the real TS output in `tests/golden/18-cards.targets.ts.json`). Need Chrome; skip without it.
mod common;
use codebot_browser::{
    launch, snapshot,
    tab::{DialogPolicy, Tab, WaitUntil},
};
use common::*;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const T: Duration = Duration::from_secs(20);

async fn text_of(tab: &Tab, id: &str) -> String {
    tab.eval(&format!("document.getElementById('{id}').textContent"))
        .await
        .unwrap()
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn ref_of(snap: &snapshot::Snapshot, name: &str) -> String {
    snap.elements
        .iter()
        .find(|e| e["name"] == name)
        .and_then(|e| e["ref"].as_str())
        .unwrap_or_else(|| panic!("no element named {name}"))
        .to_string()
}

async fn label(tab: &Tab, object_id: &str) -> String {
    let d = tab
        .cdp()
        .send(
            "DOM.describeNode",
            json!({"objectId": object_id, "depth": 0}),
            Some(tab.session()),
        )
        .await
        .unwrap();
    let attrs: Vec<&str> = d["node"]["attributes"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match attrs.iter().position(|a| *a == "aria-label") {
        Some(i) => attrs[i + 1].to_string(),
        None => {
            if attrs.is_empty() {
                d["node"]["localName"].as_str().unwrap_or("").to_string()
            } else {
                attrs.join(",")
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn step5_actions() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found (set CB_BROWSER_ROOT)");
        return;
    }
    let (b, root) = launch("actions", DialogPolicy::Manual).await;
    let profile = root.join("profile");
    let tab = b.open_tab("about:blank").await.unwrap();

    // --- target descriptions vs TS ---
    tab.navigate(&file_url("18-cards"), WaitUntil::Load, T)
        .await
        .unwrap();
    let snap = tab.snapshot(true).await.unwrap();
    let golden: Value = serde_json::from_slice(
        &std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/18-cards.targets.ts.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let refs: Vec<String> = snap
        .elements
        .iter()
        .map(|e| e["ref"].as_str().unwrap().to_string())
        .collect();
    let described = tab.describe_refs(&refs).await.unwrap();
    let got: Vec<Value> = described
        .iter()
        .map(|d| {
            let d = d.as_ref().unwrap();
            json!({"tag": d.tag, "text": d.text, "item": d.item})
        })
        .collect();
    assert_eq!(
        json!(got),
        golden["described"],
        "describeTargetCandidates differs from TS"
    );
    for (key, text, exact) in [
        ("visibleBuy", "buy", false),
        ("visibleExact", "checkout now", true),
    ] {
        let ids =
            snapshot::visible_text_object_matches(tab.cdp(), Some(tab.session()), text, exact, 5)
                .await
                .unwrap();
        let mut names = vec![];
        for id in &ids {
            names.push(label(&tab, id).await);
        }
        assert_eq!(json!(names), golden[key], "{key} differs from TS");
    }
    let sem = snapshot::semantic_ax_matches(
        tab.cdp(),
        Some(tab.session()),
        &snapshot::SemanticTarget::Role {
            role: "button",
            name: Some("buy"),
            exact: false,
        },
        false,
        5,
    )
    .await
    .unwrap();
    assert_eq!(
        json!(
            sem.iter()
                .map(|m| json!({"role": m.role, "name": m.name}))
                .collect::<Vec<_>>()
        ),
        golden["semantic"]
    );

    // --- drag (HTML5 drag and drop through intercepted drag data) ---
    tab.navigate(&file_url("14-drag"), WaitUntil::Load, T)
        .await
        .unwrap();
    let snap = tab.snapshot(true).await.unwrap();
    tab.drag(&ref_of(&snap, "Drag me"), &ref_of(&snap, "Drop zone"))
        .await
        .unwrap();
    assert_eq!(text_of(&tab, "log").await, "dragstart;drop:card-1;");

    // --- file upload: direct input and through the chooser ---
    tab.navigate(&file_url("15-upload"), WaitUntil::Load, T)
        .await
        .unwrap();
    let files = root.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let (a, c) = (files.join("a.txt"), files.join("c.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&c, "c").unwrap();
    let paths = vec![a.display().to_string(), c.display().to_string()];
    let snap = tab.snapshot(true).await.unwrap();
    tab.upload_files(&ref_of(&snap, "Direct files"), &paths)
        .await
        .unwrap();
    assert_eq!(text_of(&tab, "out").await, "direct:a.txt,c.txt");
    tab.upload_files(&ref_of(&snap, "Choose file"), &paths[..1])
        .await
        .unwrap();
    assert_eq!(text_of(&tab, "out").await, "chooser:a.txt");
    let e = tab
        .upload_files(&ref_of(&snap, "Choose file"), &paths)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("only one file"), "{e}");
    let e = tab
        .upload_files(&ref_of(&snap, "Does nothing"), &paths[..1])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("did not open a file chooser"), "{e}");
    let e = tab
        .upload_files(&ref_of(&snap, "Direct files"), &["/no/such/file".into()])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("does not exist"), "{e}");
    assert!(
        tab.upload_files(&ref_of(&snap, "Direct files"), &[])
            .await
            .is_err()
    );

    // --- press guard: the page moves the target when the pointer comes near ---
    tab.navigate(&file_url("16-press"), WaitUntil::Load, T)
        .await
        .unwrap();
    let snap = tab.snapshot(true).await.unwrap();
    tab.click_ref(&ref_of(&snap, "Shy once")).await.unwrap();
    assert_eq!(text_of(&tab, "out").await, "once-clicked;");
    let e = tab
        .click_ref(&ref_of(&snap, "Shy always"))
        .await
        .unwrap_err()
        .to_string();
    assert!(e.starts_with("Nothing was clicked."), "{e}");
    assert!(!text_of(&tab, "out").await.contains("always-clicked"));

    // --- settle: a skeleton disappears after 700 ms ---
    tab.navigate(&file_url("17-busy"), WaitUntil::Load, T)
        .await
        .unwrap();
    let snap = tab
        .snapshot_settled(true, Duration::from_secs(10))
        .await
        .unwrap();
    assert!(
        snap.elements.iter().any(|e| e["name"] == "Loaded button"),
        "settled snapshot lacks the loaded button"
    );

    tab.close().await.unwrap();
    b.close().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        launch::procs_for_profile(&profile).await,
        0,
        "leftover browser processes"
    );
    let _ = std::fs::remove_dir_all(root);
}
