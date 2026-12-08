//! Golden-trace replay: the Rust client talks to a fake CLI that replays the TS-SDK trace; the wire
//! trace the client writes must reduce to the same milestones as the golden one.
use codebot_claude::{normalize, scenarios};
use std::path::PathBuf;

fn golden(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("golden/traces").join(format!("{name}.jsonl"))
}

async fn replay(name: &str) {
    let out = tempfile::tempdir().expect("tmp");
    let work = tempfile::tempdir().expect("tmp");
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    env.push(("CLAUDE_PROBE_FAKE".into(), golden(name).display().to_string()));
    let e = scenarios::Env {
        executable: PathBuf::from(env!("CARGO_BIN_EXE_claude-probe")),
        work_root: work.path().to_path_buf(),
        out_dir: out.path().to_path_buf(),
        env,
        segment_env: Some("CLAUDE_PROBE_SEGMENT".into()),
    };
    scenarios::run(&e, name).await.unwrap_or_else(|err| panic!("{name}: {err}"));
    let g = std::fs::read_to_string(golden(name)).expect("golden");
    let t = std::fs::read_to_string(out.path().join(format!("{name}.jsonl"))).expect("trace");
    assert_eq!(normalize::milestones(&g), normalize::milestones(&t), "scenario {name}");
}

macro_rules! scenario_test {
    ($($n:ident),*) => { $( #[tokio::test(flavor = "multi_thread")] async fn $n() { replay(stringify!($n)).await; } )* };
}
scenario_test!(plain, tool_allow, tool_deny, hook_block, interrupt, resume, image, mcp, usage, set_model, set_permission_mode, compaction, elicitation);
