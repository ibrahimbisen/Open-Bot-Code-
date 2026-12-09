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
pub const MAIN_ONLY_PREFIXES: &[&str] = &["db:", "runtime:", "os:", "catalog:", "workflows:", "services:", "team:"];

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

/// `services:*` (skill state, custom agents, Bitwarden CLI arguments, local model servers, connector stores). Pure
/// functions of JSON plus the files named in the params; used by the main process when `CODEBOT_RUST_SERVICES` is on.
pub fn register_services(registry: &mut Registry) {
    for method in codebot_services::dispatch::METHODS {
        registry.register(method, |call| async move {
            // These read and write small files, so they run off the async workers.
            tokio::task::spawn_blocking(move || codebot_services::dispatch::call(&call.method, &call.params))
                .await
                .map_err(|e| RpcError::internal(format!("The services task failed: {e}")))?
                .map_err(|e| RpcError::new(e.code, e.message))
        });
    }
}

/// The `team:*` names `codebot_team::dispatch::call` answers. The team crate has no list of its own, so this one is
/// pinned by a test that calls every name (an unknown name would come back as "unknown method").
pub const TEAM_METHODS: &[&str] = &[
    "team:support.decode",
    "team:protocol.negotiate",
    "team:capabilities.forProtocol",
    "team:capabilities.headers",
    "team:capabilities.fromHeaders",
    "team:frame.decode",
    "team:frame.encode",
    "team:chunk.encode",
    "team:chunk.decode",
    "team:auth.bearerToken",
    "team:auth.hashToken",
    "team:auth.accessLevel",
];

/// `team:*` (protocol codec, capability registry, auth helpers). Pure functions of JSON; the TypeScript side calls
/// them only when `CODEBOT_RUST_TEAM` is on (today only through `team-probe`; no app caller uses the bridge yet).
pub fn register_team(registry: &mut Registry) {
    for method in TEAM_METHODS {
        registry.register(method, |call| async move {
            codebot_team::dispatch::call(&call.method, &call.params).map_err(|e| RpcError::new(i64::from(e.code), e.message))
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
        for internal in ["catalog:skills.slugify", "workflows:cron.next", "services:agents.parseSave", "team:support.decode"] {
            assert!(!renderer_may_call(internal), "{internal}");
        }
    }
}
