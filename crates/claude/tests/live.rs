//! Live smoke test against the real CLI. Costs tokens; runs only with CLAUDE_LIVE=1 (uses model haiku).
use codebot_claude::{normalize, scenarios};
use std::path::PathBuf;

#[tokio::test(flavor = "multi_thread")]
async fn live_plain_matches_golden() {
    if std::env::var("CLAUDE_LIVE").ok().as_deref() != Some("1") {
        eprintln!("CLAUDE_LIVE not set; skipping");
        return;
    }
    let out = tempfile::tempdir().expect("tmp");
    let work = tempfile::tempdir().expect("tmp");
    let e = scenarios::Env {
        executable: std::env::var("CLAUDE_BIN").map(PathBuf::from).unwrap_or_else(|_| "claude".into()),
        work_root: work.path().to_path_buf(),
        out_dir: out.path().to_path_buf(),
        env: std::env::vars().collect(),
        segment_env: None,
    };
    scenarios::run(&e, "plain").await.expect("live plain");
    let g = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("golden/traces/plain.jsonl")).expect("golden");
    let t = std::fs::read_to_string(out.path().join("plain.jsonl")).expect("trace");
    assert_eq!(normalize::milestones(&g), normalize::milestones(&t));
}
