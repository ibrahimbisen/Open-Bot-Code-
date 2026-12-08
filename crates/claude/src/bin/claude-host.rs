//! `claude-host`: the sidecar that runs Claude CLI sessions for the app (flag `CODEBOT_RUST_CLAUDE`).
//! Newline-delimited JSON on stdin and stdout like `codebot-core` (see crates/bridge). Logs go to stderr.
use codebot_bridge::sidecar;
use codebot_claude::host::Host;

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    sidecar::init_logging();
    let host = Host::new();
    let mut registry = codebot_bridge::server::Registry::with_builtin();
    host.register(&mut registry);
    sidecar::run(registry, async move { host.close_all().await }).await
}
