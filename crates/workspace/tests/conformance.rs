//! Replays `ws-*.json` fixtures (recorded from the TypeScript explorer by tests/conformance/record-workspace.ts)
//! against the Rust implementation, through the real bridge server loop.
//!
//! Per fixture: build the `setup` tree in a temp folder, replace `${ROOT}` with its real path, add
//! `folders: [root]` to the params (the TS adapter does this in production), and compare events and outcome.
use base64::Engine;
use codebot_bridge::conformance::{Fixture, replay_through_server};
use codebot_bridge::server::Registry;
use codebot_workspace::{Workspace, WorkspaceConfig, register};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MTIME_MS: u64 = 1_760_000_000_000;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/fixtures")
}

fn set_mtime(path: &Path) {
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(MTIME_MS);
    let file = std::fs::File::open(path).expect("open for mtime");
    file.set_modified(time).expect("set mtime");
}

fn build(setup: &Value, root: &Path) {
    let mut dirs = Vec::new();
    for (path, content) in setup["files"].as_object().expect("setup.files") {
        let full = root.join(path.trim_end_matches('/'));
        if path.ends_with('/') {
            std::fs::create_dir_all(&full).unwrap();
            dirs.push(full);
            continue;
        }
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        let bytes = match content {
            Value::String(text) => text.clone().into_bytes(),
            other => base64::engine::general_purpose::STANDARD.decode(other["base64"].as_str().unwrap()).unwrap(),
        };
        std::fs::write(&full, bytes).unwrap();
        set_mtime(&full);
    }
    for dir in dirs {
        set_mtime(&dir);
    }
}

#[tokio::test]
async fn recorded_workspace_fixtures_replay() {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("ws-")))
        .collect();
    paths.sort();
    assert!(paths.len() >= 40, "expected the recorded workspace fixtures, found {}", paths.len());
    let mut problems = Vec::new();
    for path in &paths {
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap().join("project");
        std::fs::create_dir(&root).unwrap();
        build(&raw["setup"], &root);
        let root_text = root.to_string_lossy().into_owned();
        let escaped = serde_json::to_string(&root_text).unwrap();
        let escaped = &escaped[1..escaped.len() - 1];
        let mut value: Value = serde_json::from_str(&serde_json::to_string(&raw).unwrap().replace("${ROOT}", escaped)).unwrap();
        value.as_object_mut().unwrap().remove("setup");
        value["params"]["folders"] = serde_json::json!([root_text]);
        let fixture: Fixture = serde_json::from_value(value).unwrap();
        let workspace = Workspace::new(WorkspaceConfig::default());
        let mut registry = Registry::with_builtin();
        register(&mut registry, workspace.clone());
        problems.extend(replay_through_server(registry, &[fixture]).await);
        workspace.close().await;
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
