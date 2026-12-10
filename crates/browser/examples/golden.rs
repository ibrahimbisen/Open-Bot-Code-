//! Record golden snapshots from the REAL TS code (`tools/ts-snapshot.ts`, run with bun) for every
//! fixture, plus the Rust output next to it. Usage (from the repo root, under the heavy lock):
//!   cargo run -p codebot-browser --example golden -- [out_dir]
//! Needs `bun` and the Chrome install in the spike folder. Writes `<name>.ts.json` and `<name>.rust.json`.
#[path = "../tests/common.rs"]
mod common;
use codebot_browser::tab::{DialogPolicy, WaitUntil};
use std::{path::PathBuf, time::Duration};

pub const NAMES: &[&str] = &[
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

#[tokio::main]
async fn main() {
    let out: PathBuf = std::env::args()
        .nth(1)
        .map(Into::into)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden"));
    std::fs::create_dir_all(&out).unwrap();
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (port, server) = common::serve().await;
    let (b, root) = common::launch_with_port("golden", DialogPolicy::Dismiss).await;
    let ws = b.cdp_ws_url().expect("launched with a DevTools port");
    for name in NAMES {
        let url = if name.starts_with("11-") {
            format!("http://127.0.0.1:{port}/{name}.html")
        } else {
            common::file_url(name)
        };
        let tab = b.open_tab("about:blank").await.unwrap();
        tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20))
            .await
            .unwrap();
        let snap = tab.snapshot(true).await.unwrap();
        let rust = serde_json::json!({"text": snap.text, "truncated": snap.truncated, "elements": snap.elements.iter().map(codebot_browser_test_view).collect::<Vec<_>>()});
        std::fs::write(
            out.join(format!("{name}.rust.json")),
            serde_json::to_string_pretty(&rust).unwrap(),
        )
        .unwrap();
        let ts = out.join(format!("{name}.ts.json"));
        let st = std::process::Command::new("bun")
            .args([
                "run",
                "--tsconfig-override",
                "crates/browser/tools/tsconfig.json",
                "crates/browser/tools/ts-snapshot.ts",
                &ws,
                tab.target_id(),
                ts.to_str().unwrap(),
            ])
            .current_dir(&repo)
            .output()
            .unwrap();
        println!(
            "{name}: ts {}",
            if st.status.success() {
                "ok".to_string()
            } else {
                String::from_utf8_lossy(&st.stderr)
                    .lines()
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" / ")
            }
        );
        tab.close().await.unwrap();
    }
    // Target lookups (describeTargetCandidates, visible text, semantic) on the cards fixture.
    {
        let tab = b.open_tab("about:blank").await.unwrap();
        tab.navigate(
            &common::file_url("18-cards"),
            WaitUntil::Load,
            Duration::from_secs(20),
        )
        .await
        .unwrap();
        let st = std::process::Command::new("bun")
            .args([
                "run",
                "--tsconfig-override",
                "crates/browser/tools/tsconfig.json",
                "crates/browser/tools/ts-targets.ts",
                &ws,
                tab.target_id(),
                out.join("18-cards.targets.ts.json").to_str().unwrap(),
            ])
            .current_dir(&repo)
            .output()
            .unwrap();
        println!(
            "18-cards targets: ts {}",
            if st.status.success() {
                "ok".to_string()
            } else {
                String::from_utf8_lossy(&st.stderr)
                    .lines()
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" / ")
            }
        );
        tab.close().await.unwrap();
    }
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}

/// The fields compared against TS (refs, bounds and frame are ignored).
fn codebot_browser_test_view(e: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({"role": e["role"], "name": e["name"], "description": e["description"], "tag": e["tag"], "value": e["value"], "disabled": e["disabled"], "states": e["states"]})
}
