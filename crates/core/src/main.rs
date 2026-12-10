//! `codebot-core`: the Rust sidecar. Speaks newline-delimited JSON on stdin and stdout.
//! Logs go to stderr only. Stdout carries protocol messages and nothing else.
//!
//! Flags: `--stub-fixtures <dir>` answers unknown methods from conformance fixtures (and registers no services).
//! `--codebot-voice-host <kind>` runs a voice host instead (`codebot_voice::host`; the voice service starts its own
//! executable so).
use codebot_bridge::conformance::load_dir;
use codebot_bridge::sidecar;
use codebot_bridge::stub::stub_registry;

fn main() {
    // A voice host started from this executable runs that host only, before any runtime or log starts.
    if codebot_voice::host::run_if_requested() {
        return;
    }
    // Only the Electron app starts the sidecar with `--system-key-store` (its keys are "OpenBot Code Safe Storage").
    // Tests and tools start it without the argument, so it uses test keys and never opens a key store (review W-11).
    if codebot_os::system_key_store::requested_by(std::env::args().skip(1)) {
        codebot_core::channels::use_system_keys();
    }
    serve();
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn serve() {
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
    sidecar::run(services.registry, services.background.shutdown()).await
}
