//! `codebot-core`: the Rust sidecar. Speaks newline-delimited JSON on stdin and stdout.
//! Logs go to stderr only. Stdout carries protocol messages and nothing else.
//!
//! Flags: `--stub-fixtures <dir>` answers unknown methods from conformance fixtures.
use codebot_bridge::conformance::load_dir;
use codebot_bridge::runtime::{Supervisor, arm_watchdog, cancel_on_signal};
use codebot_bridge::server::{ExitReason, Registry, ServerConfig, serve};
use codebot_bridge::stub::stub_registry;
use std::time::Duration;
use tokio::io::BufReader;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("CODEBOT_CORE_LOG").unwrap_or_else(|_| "info".into()))
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let registry = match args.iter().position(|a| a == "--stub-fixtures").and_then(|i| args.get(i + 1)) {
        Some(dir) => match load_dir(std::path::Path::new(dir)) {
            Ok(fixtures) => stub_registry(fixtures),
            Err(error) => {
                eprintln!("codebot-core: cannot load fixtures: {error}");
                std::process::exit(2);
            }
        },
        None => Registry::with_builtin(),
    };

    let mut supervisor = Supervisor::new();
    supervisor.spawn_service("signals", |cancel| cancel_on_signal(cancel));
    let reason = serve(BufReader::new(tokio::io::stdin()), tokio::io::stdout(), registry, ServerConfig::default(), supervisor.root()).await;
    tracing::info!(?reason, "shutting down");
    arm_watchdog(Duration::from_secs(8), 70);
    supervisor.shutdown(Duration::from_secs(2)).await;
    // A blocked stdin read can hold the runtime open, so end the process directly.
    std::process::exit(if matches!(reason, ExitReason::ReadError) { 1 } else { 0 });
}
