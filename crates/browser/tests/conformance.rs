//! Snapshot conformance: Rust output vs golden JSON recorded from the real TS `collectBoundedSnapshot`
//! (`cargo run -p codebot-browser --example golden` re-records them). Needs Chrome; skips without it.
mod common;
use codebot_browser::tab::{DialogPolicy, WaitUntil};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const NAMES: &[&str] = &[
    "01-form",
    "02-links",
    "03-hidden",
    "04-aria",
    "05-shadow",
    "06-iframe",
    "07-longlist",
    "08-offscreen",
    "09-dialogstates",
    "10-canvas",
    "11-iframe-http",
    "13-ghost",
];

fn view(e: &Value) -> Value {
    json!({"role": e["role"], "name": e["name"], "description": e["description"], "tag": e["tag"], "value": e["value"], "disabled": e["disabled"], "states": e["states"]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn snapshots_match_ts_goldens() {
    if common::chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let (port, server) = common::serve().await;
    let (b, root) = common::launch("conf", DialogPolicy::Dismiss).await;
    let mut problems = vec![];
    for name in NAMES {
        let Ok(raw) = std::fs::read(golden.join(format!("{name}.ts.json"))) else {
            problems.push(format!("{name}: golden missing"));
            continue;
        };
        let ts: Value = serde_json::from_slice(&raw).unwrap();
        let url = if name.starts_with("11-") {
            format!("http://127.0.0.1:{port}/{name}.html")
        } else {
            common::file_url(name)
        };
        let tab = b.open_tab("about:blank").await.unwrap();
        tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20))
            .await
            .unwrap();
        let s = tab.snapshot(true).await.unwrap();
        let (re, te) = (
            s.elements.iter().map(view).collect::<Vec<_>>(),
            ts["elements"].as_array().unwrap().clone(),
        );
        if s.text != ts["text"].as_str().unwrap_or("") {
            problems.push(format!(
                "{name}: text rust={:?} ts={:?}",
                s.text, ts["text"]
            ));
        }
        if json!(s.truncated) != ts["truncated"] {
            problems.push(format!(
                "{name}: truncated rust={} ts={}",
                s.truncated, ts["truncated"]
            ));
        }
        if re.len() != te.len() {
            problems.push(format!(
                "{name}: element count rust={} ts={}",
                re.len(),
                te.len()
            ));
        }
        for (i, (x, y)) in re.iter().zip(&te).enumerate() {
            if x != y {
                problems.push(format!("{name}: element {i} rust={x} ts={y}"));
            }
        }
        tab.close().await.unwrap();
    }
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
    assert!(
        problems.is_empty(),
        "differences from TS:\n{}",
        problems.join("\n")
    );
}
