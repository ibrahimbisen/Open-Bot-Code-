//! The engine routes of the drain scheduler, boot recovery and the thread lifecycle: the `drain`, `boot` and `threads`
//! scopes of the engines' port calls, and the host's API over `runtime:drain.*`, `runtime:boot.*` and
//! `runtime:threads.*` (the calls that `AgentService` makes to `#drain`, `#boot` and `#threads`).
//!
//! How the ports are answered (the rule of `docs/rust-migration/status/agent-host.md`): the owner of each TypeScript
//! object writes `register_ports(host, scope)`; [`install`] calls them for the three scopes, then registers the
//! answers of these routes (the hooks of the constructors in `agent-service.ts` that are AgentService code, `crypto`,
//! `i18n`, `userErrors`, the `fs.*` of the thread lifecycle, the `store.database.*` reads). A port with no owner yet
//! stays unanswered: the engine fails with "The app has no port X.", and the gap is listed in `agent-host.md`.
//!
//! The host rule: all state changes on the agent thread ([`crate::agent_thread`]). The drain requests go through one
//! queue ([`drain::DrainRoute`]); the synchronous reads of the TypeScript `DrainScheduler` and `BootRecovery` read the
//! engine state at once ([`codebot_runtime::host_ports::engines::Engines::drain_read`]).
//!
//! Owner: AGENT-ENGINES.
pub mod boot;
pub mod drain;
pub mod fs;
pub mod user_errors;

use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::ports::{PortRequest, PortResult};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The port scopes of these routes.
pub const SCOPES: [&str; 3] = ["drain", "boot", "threads"];

/// The state of the routes (one per host, [`AgentHost::engine_routes`]).
#[derive(Default)]
pub struct EngineRoutes {
    drain: drain::DrainRoute,
    /// The engines got their construction values (`runtime:threads.init`, `runtime:drain.init`).
    started: tokio::sync::OnceCell<()>,
    /// The thread lifecycle values that the app gives (`serverHost`, `agentCursorDrawn`, `computerUseOnWayland`,
    /// `computerUseForegroundInput`; the `AgentService` options of `application-services.ts`). None given: false, as
    /// in a TypeScript app without them.
    thread_options: Mutex<Map<String, Value>>,
}

impl EngineRoutes {
    /// The drain route (`#drain`).
    pub fn drain(&self) -> &drain::DrainRoute {
        &self.drain
    }

    /// Sets the thread lifecycle values of the app (before the first engine request; later values are not used).
    pub fn set_thread_options(&self, options: Map<String, Value>) {
        *self.thread_options.lock().unwrap_or_else(PoisonError::into_inner) = options;
    }
}

/// Registers the answers of the `drain`, `boot` and `threads` scopes and the `turns` ports of these routes, and starts
/// the drain queue. Called by [`crate::install_parts`] before the turn engine starts.
pub fn install(host: &Arc<AgentHost>) {
    // The owners' answers (each ignores the names its object does not have in a scope).
    for scope in SCOPES {
        crate::conversation::ports::register_ports(host, scope);
        crate::lifecycle::register_ports(host, scope);
        crate::threads::register_ports(host, scope);
        crate::ports::database::register_ports(host, scope);
        #[cfg(feature = "mailbox-wip")]
        crate::mailbox::ports::register_ports(host, scope);
    }
    for scope in ["drain", "boot"] {
        crate::providers::register_ports(host, scope);
    }
    crate::usage_limits::register_ports(host, "drain");
    // The answers of these routes.
    fs::register_ports(host, "threads");
    user_errors::register_ports(host, "drain");
    boot::register_hooks(host);
    drain::install(host);
}

/// `process.platform`.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The construction values of the thread lifecycle (`ThreadLifecycle` options of `agent-service.ts`).
fn thread_config(host: &Arc<AgentHost>) -> AgentResult<Value> {
    let store = host.store()?;
    let mut config = host.engine_routes().thread_options.lock().unwrap_or_else(PoisonError::into_inner).clone();
    config.insert("userDataPath".into(), json!(host.user_data().display().to_string()));
    config.insert("sharedRoot".into(), json!(store.shared_root().display().to_string()));
    config.insert("platform".into(), json!(platform()));
    Ok(Value::Object(config))
}

/// Gives the engines their construction values once, before the first request of these routes: the thread lifecycle
/// config, then the drain scheduler with its `threads.*` ports on the thread lifecycle (`nativeThreads`). A failure is
/// tried again at the next request.
pub(crate) async fn start_engines(host: &Arc<AgentHost>) -> AgentResult<()> {
    host.engine_routes()
        .started
        .get_or_try_init(|| async {
            let config = thread_config(host)?;
            let reply = host.engine_call("runtime:threads.init", config).await.map_err(|error| AgentError::new(error.message))?;
            reply_result(host, "threads", "init", &reply)?;
            let reply = host
                .engine_call("runtime:drain.init", json!({ "nativeThreads": true }))
                .await
                .map_err(|error| AgentError::new(error.message))?;
            reply_result(host, "drain", "init", &reply)?;
            Ok::<(), AgentError>(())
        })
        .await
        .map(drop)
}

/// The result of an engine reply (`{status, result | message | reason, quietFailures}`); its quiet failures (the port
/// failures that the engine could not report to the operation) are logged.
pub(crate) fn reply_result(_host: &Arc<AgentHost>, engine: &str, method: &str, reply: &Value) -> AgentResult<Value> {
    for failure in reply.get("quietFailures").and_then(Value::as_array).into_iter().flatten() {
        tracing::warn!(engine, method, failure = %failure, "A port call of a Rust engine failed.");
    }
    let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match reply.get("status").and_then(Value::as_str) {
        Some("ok") => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
        Some("failed") => Err(AgentError::new(text("message"))),
        Some("unsupported") => {
            Err(AgentError::new(format!("The Rust {engine} engine does not run this case: {}", text("reason"))))
        }
        _ => Err(AgentError::new(format!("The Rust {engine} engine sent no status for {method}."))),
    }
}

/// A port answer that needs the host (`error.app.notReady` when it is gone).
pub(crate) fn port_now(
    host: &Weak<AgentHost>,
    answer: impl Fn(&Arc<AgentHost>, &mut PortRequest<'_>) -> PortResult + Send + Sync + 'static,
) -> impl Fn(&mut PortRequest<'_>) -> PortResult + Send + Sync + 'static {
    let host = host.clone();
    move |request| {
        let host = host.upgrade().ok_or_else(|| AgentError::text("error.app.notReady").message)?;
        answer(&host, request)
    }
}
