//! `codebot-core`: the Rust sidecar. Speaks newline-delimited JSON on stdin and stdout.
//! Logs go to stderr only. Stdout carries protocol messages and nothing else.
//!
//! Flags: `--stub-fixtures <dir>` answers unknown methods from conformance fixtures (and registers no services).
use codebot_bridge::conformance::load_dir;
use codebot_bridge::sidecar;
use codebot_bridge::stub::stub_registry;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    sidecar::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(dir) = args.iter().position(|a| a == "--stub-fixtures").and_then(|i| args.get(i + 1)) {
        match load_dir(std::path::Path::new(dir)) {
            Ok(fixtures) => sidecar::run(stub_registry(fixtures), async {}).await,
            Err(error) => {
                eprintln!("codebot-core: cannot load fixtures: {error}");
                std::process::exit(2);
            }
        }
    }
    let services = codebot_core::Services::register();
    let registry = services.registry;
    let workspace = services.workspace;
    sidecar::run(registry, async move { workspace.close().await }).await
}
