//! `runtime:*` (agent runtime rules, state owned here) and `workflows:*` (schedule, node and webhook helpers).
//! Both are plain functions of JSON; nothing runs until a caller names the method, and the TypeScript side only
//! calls them when its own flag is on (`CODEBOT_RUST_RUNTIME`, `CODEBOT_RUST_WORKFLOWS`).
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::Registry;
use codebot_runtime::service::RuntimeService;
use std::sync::Arc;

/// Name prefixes the renderer must not reach through the Tauri shell: they belong to the main process.
/// `os:` is whole (secrets, notifications, idle, launcher, resource): no renderer code calls an `os:` name (checked
/// 2026-12-08: nothing in src/renderer, src/preload or the shell's web shim names one).
pub const MAIN_ONLY_PREFIXES: &[&str] = &["db:", "runtime:", "os:"];

pub fn register_runtime(registry: &mut Registry) {
    codebot_runtime::rpc::register(registry, Arc::new(RuntimeService::new()));
}

pub fn register_workflows(registry: &mut Registry) {
    for method in codebot_workflows::dispatch::METHODS {
        registry.register(method, |call| async move {
            // Cron and webhook work is short and CPU only, so it runs inline.
            codebot_workflows::dispatch::call(&call.method, &call.params)
                .map_err(|e| RpcError::new(e.code, e.message))
        });
    }
}

/// True when the Tauri shell may expose `method` to the renderer.
pub fn renderer_may_call(method: &str) -> bool {
    !method.starts_with("debug.") && !MAIN_ONLY_PREFIXES.iter().any(|prefix| method.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_only_names_are_hidden_from_the_renderer() {
        assert!(!renderer_may_call("db:init"));
        assert!(!renderer_may_call("runtime:planContinuation.init"));
        assert!(!renderer_may_call("os:secrets.keyring.get"));
        assert!(!renderer_may_call("debug.echo"));
        assert!(renderer_may_call("explorer:roots"));
        assert!(!renderer_may_call("os:notify.show"));
        assert!(!renderer_may_call("os:idle.seconds"));
        assert!(!renderer_may_call("os:launcher.request"));
        assert!(renderer_may_call("catalog:skills.slugify"));
    }
}
