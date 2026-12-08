//! Live comparison with the TypeScript client: the same wrapper (tests/ts/tee-cli.cjs) and fake
//! Codex script the TS recorder used (tests/fixtures/fake-codex-ts.cjs) run under `node`. Skipped
//! when `node` is missing. The expected events come from tests/fixtures/ts-crash.events.json.
use std::path::PathBuf;
use std::time::Duration;

use codebot_providers::codex::{CodexClient, CodexConfig, Event};
use serde_json::{Value, json};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn has_node() -> bool {
    std::process::Command::new("node").arg("--version").output().is_ok_and(|o| o.status.success())
}

#[cfg(unix)]
#[tokio::test]
async fn cli_crash_matches_ts_events() {
    if !has_node() {
        eprintln!("node not found: skipped");
        return;
    }
    let wire = std::env::temp_dir().join(format!("tee-{}.jsonl", std::process::id()));
    let mut config = CodexConfig::new(root().join("ts/tee-cli.cjs").to_string_lossy());
    config.extra_env = vec![
        ("TEE_TARGET".into(), root().join("fixtures/fake-codex-ts.cjs").to_string_lossy().into()),
        ("TEE_OUT".into(), wire.to_string_lossy().into()),
        ("CODEBOT_BENCH_CODEX_LOG".into(), std::env::temp_dir().join("tee-fake.log").to_string_lossy().into()),
    ];
    let (client, mut events) = CodexClient::new(config);
    client.start().unwrap();
    client.initialize("codebot", "0.1.0").await.unwrap();
    let failure = client.request("debug/crash", json!({})).await.unwrap_err();
    let mut seen: Vec<Value> = Vec::new();
    while let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(3), events.recv()).await {
        let exit = matches!(event, Event::Exit { .. });
        seen.push(event.to_trace());
        if exit {
            break;
        }
    }
    let expected: Vec<Value> = serde_json::from_str(include_str!("fixtures/ts-crash.events.json")).unwrap();
    assert_eq!(Value::Array(seen), Value::Array(expected));
    assert_eq!(failure.to_string(), "Codex App Server exited with code 101.");
    let _ = std::fs::remove_file(wire);
}
