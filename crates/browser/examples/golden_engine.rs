//! Record goldens from the REAL TS engine (`tools/ts-engine.ts`, run with bun) for every scenario in
//! `tests/scenarios`. Usage (repo root, under the heavy lock): cargo run -p codebot-browser --example golden_engine
//! Needs `bun` and the Chrome install in the spike folder. Writes `tests/golden/engine-<name>.ts.json`.
#[path = "../tests/common.rs"]
mod common;
use codebot_browser::tab::{DialogPolicy, WaitUntil};
use std::{path::PathBuf, time::Duration};

#[tokio::main]
async fn main() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = dir.join("../..");
    let only = std::env::args().nth(1);
    let (port, server) = common::serve().await;
    let (b, root) = common::launch_with_port("golden-engine", DialogPolicy::Dismiss).await;
    let ws = b.cdp_ws_url().expect("launched with a DevTools port");
    let mut names: Vec<_> = std::fs::read_dir(dir.join("tests/scenarios"))
        .unwrap()
        .filter_map(|e| e.ok()?.path().file_stem().map(|s| s.to_string_lossy().to_string()))
        .collect();
    names.sort();
    for name in names.iter().filter(|n| only.as_ref().is_none_or(|o| o == *n)) {
        let file = dir.join(format!("tests/scenarios/{name}.json"));
        let sc: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let tab = b.open_tab("about:blank").await.unwrap();
        let url = format!("http://127.0.0.1:{port}/{}", sc["fixture"].as_str().unwrap());
        tab.navigate(&url, WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let out = dir.join(format!("tests/golden/engine-{name}.ts.json"));
        let st = std::process::Command::new("bun")
            .args(["run", "--tsconfig-override", "crates/browser/tools/tsconfig.json", "crates/browser/tools/ts-engine.ts", &ws, tab.target_id(), file.to_str().unwrap(), out.to_str().unwrap()])
            .current_dir(&repo)
            .output()
            .unwrap();
        println!("{name}: ts {}", if st.status.success() { "ok".to_string() } else { String::from_utf8_lossy(&st.stderr).lines().take(6).collect::<Vec<_>>().join(" / ") });
        tab.close().await.unwrap();
    }
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}
