//! claude-probe: runs the 10 WP4 scenarios against a `claude` CLI (or the replay fake) and compares
//! the resulting wire trace with a golden trace.
//!   claude-probe run <scenario|all> --out DIR [--exe PATH]
//!   claude-probe compare GOLDEN TRACE
//! With CLAUDE_PROBE_FAKE=<golden.jsonl> this binary acts as the fake CLI instead (segment from CLAUDE_PROBE_SEGMENT).
use codebot_claude::{normalize, replay, scenarios};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    if let Ok(golden) = std::env::var("CLAUDE_PROBE_FAKE") {
        let seg = std::env::var("CLAUDE_PROBE_SEGMENT").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let text = std::fs::read_to_string(golden).expect("golden trace");
        let record = std::env::var("CLAUDE_PROBE_RECORD").ok();
        std::process::exit(replay::run_fake_cli_recording(&text, seg, record.as_deref()));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => {
            let which = args.get(1).cloned().unwrap_or_else(|| "all".into());
            let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
            let out_dir = PathBuf::from(flag("--out").unwrap_or_else(|| "probe-out".into()));
            std::fs::create_dir_all(&out_dir).expect("out dir");
            let env = scenarios::Env {
                executable: flag("--exe").map(PathBuf::from).unwrap_or_else(|| "claude".into()),
                work_root: scenarios::work_root_default(),
                out_dir,
                env: std::env::vars().collect(),
                segment_env: None,
            };
            let names: Vec<&str> = if which == "all" { scenarios::SCENARIOS.to_vec() } else { vec![which.as_str()] };
            let mut failed = 0;
            for n in names {
                match scenarios::run(&env, n).await {
                    Ok(()) => println!("ok   {n}"),
                    Err(e) => {
                        failed += 1;
                        println!("FAIL {n}: {e}");
                    }
                }
            }
            std::process::exit(i32::from(failed > 0));
        }
        Some("compare") => {
            let g = std::fs::read_to_string(&args[1]).expect("golden");
            let t = std::fs::read_to_string(&args[2]).expect("trace");
            let (a, b) = (normalize::milestones(&g), normalize::milestones(&t));
            if a == b {
                println!("match");
            } else {
                println!("MISMATCH\ngolden: {a:#?}\nactual: {b:#?}");
                std::process::exit(1);
            }
        }
        _ => {
            eprintln!("usage: claude-probe run <scenario|all> --out DIR [--exe PATH] | compare GOLDEN TRACE");
            std::process::exit(2);
        }
    }
}
