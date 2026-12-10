//! The server requests of the providers: `CodeBotToolRouter` (`src/backend/agent/codebot-tool-router.ts`) and the
//! abort listener of `AgentService` that `app-server-client.ts` starts for each request.
//!
//! RT-WIRE3's `bindClient` listener calls [`on_request`] for each server request of a client (inside
//! `turns().after_earlier_events(..)`) and [`on_request_cancelled`] when the provider stops waiting for one
//! (`request.signal` of the TS; only Codex sends it, for `item/tool/call`).
//!
//! | Part | Module | TypeScript |
//! | --- | --- | --- |
//! | `handle`: approvals, prompts, elicitations, the current time, unknown methods | [`dispatch`] | `handle` |
//! | `item/tool/call`: the request shape, the subagent parent, the gates, the namespaces | [`call`] | `handle` |
//! | `tool_search`, `tool_describe`, `tool_call` | [`catalog`] | `handle`, `#deferredMcpNote`, `#userMcpTool`, `#searchSignIns` |
//! | `history_search`, `history_read` | [`history`] | `handle` |
//! | the `codebot_browser` namespace | [`browser`] | `handle` (`codebot_browser`) |
//! | `ask_ui`, `acknowledge_request`, `request_location`, the screen capture, the API keys, the MCP servers | [`prelude`] | `#askUi`, `#acknowledgeRequest`, `#locationTool`, `#screenCaptureTool`, `#apiKeyTool`, `#mcpServerTool` |
//! | the tools of the Rust tools engine (Velm, sidebar, data) | [`engine`] | `#rustTool`, `RustToolRoute` |
//! | every other `codebot` tool | [`codebot`] | `#handleCodeBotTool` |
//! | the wording of failures for the model | [`errors`] | `profileToolErrorMessage`, `channelAgentToolErrorMessage` |
//!
//! The router reaches the rest of the service through [`env::ToolEnv`]: one method for each call of the TS. The host's
//! environment ([`host_env::HostEnv`]) answers what the Rust host has; a part it does not have yet fails as a not-ready
//! app (`error.app.notReady`, see [`env::not_ready`]); `docs/rust-migration/status/agent-host.md` lists those parts.
//!
//! Cancellation (the TS `AbortSignal`): a request that is already aborted when it comes is not handled. Else the abort
//! listener (`attention.cancelRequest(client, id, providerStoppedWaiting)`) stays for the life of the request, also
//! after `handle` ends (a prompt or an approval waits after it). While `handle` runs, the abort cancels the request's
//! token and the registry step in one step ([`codebot_runtime::tools::net::browser::attention::RegistryAttention::abort_request`]).
pub mod agents;
pub mod browser;
pub mod call;
pub mod catalog;
pub mod client;
pub mod codebot;
pub mod dispatch;
pub mod engine;
pub mod env;
pub mod errors;
pub mod history;
pub mod host_env;
pub mod names;
pub mod prelude;
pub mod request;
pub mod schema;
pub mod state;
pub mod turn;

use crate::host::AgentHost;
use crate::ports::SharedClient;
use codebot_runtime::agent_client::{RequestId, ServerRequest};
use codebot_runtime::tool_catalog::Gate;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::Context;
use tokio_util::sync::CancellationToken;

/// Requests whose abort listener stays after `handle` ended; the oldest are dropped past this number.
const ARRIVED_LIMIT: usize = 4096;
/// Cancellations that came before their request; the oldest are dropped past this number.
const EARLY_LIMIT: usize = 256;

/// A request of a client: the client's registry id and [`request::id_key`].
type Key = (String, String);

/// The advanced-feature switches and the browser gate (`toolGate()` of the TS).
pub type GateReader = Arc<dyn Fn() -> Gate + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A bounded set in arrival order.
#[derive(Default)]
struct Bounded {
    order: VecDeque<Key>,
    members: HashSet<Key>,
}

impl Bounded {
    fn insert(&mut self, key: Key, limit: usize) {
        if self.members.insert(key.clone()) {
            self.order.push_back(key);
        }
        while self.order.len() > limit {
            if let Some(old) = self.order.pop_front() {
                self.members.remove(&old);
            }
        }
    }

    fn take(&mut self, key: &Key) -> bool {
        if !self.members.remove(key) {
            return false;
        }
        self.order.retain(|member| member != key);
        true
    }
}

/// The router's state on the host (`AgentHost::tools`).
#[derive(Default)]
pub struct Tools {
    /// The state of `CodeBotToolRouter` (tool failures, browser primer, feedback searches, routine runs).
    pub state: state::RouterState,
    /// The requests whose `handle` runs, with their tokens.
    running: Mutex<HashMap<Key, CancellationToken>>,
    /// The requests whose `handle` ended and whose abort listener has not fired.
    arrived: Mutex<Bounded>,
    /// Cancellations that came before their request (`signal.aborted` when it comes).
    early: Mutex<Bounded>,
    /// The tool names of the Rust tools engine (`runtime:tools.list`), read at the first engine route.
    pub(crate) engine_tools: tokio::sync::OnceCell<HashSet<String>>,
    /// `toolGate()`.
    gate: OnceLock<GateReader>,
}

impl Tools {
    /// Sets the source of the advanced-feature switches and the browser gate (`configureAdvancedFeatureGate`,
    /// `configureBrowserGate` of the TS). Until it is set, the TS defaults hold (`DEFAULT_ADVANCED_FEATURES`; the
    /// browser is allowed).
    pub fn set_gate(&self, reader: GateReader) -> bool {
        self.gate.set(reader).is_ok()
    }

    /// `toolGate()`.
    pub fn gate(&self) -> Gate {
        match self.gate.get() {
            Some(reader) => reader(),
            None => default_gate(),
        }
    }
}

/// `{ features: DEFAULT_ADVANCED_FEATURES, browser: true }`.
pub fn default_gate() -> Gate {
    let features = [
        ("routines", false),
        ("channels", false),
        ("marketplace", false),
        ("chatApps", false),
        ("computerUse", false),
        ("remoteDesktop", true),
    ];
    Gate { features: features.iter().map(|(name, on)| ((*name).to_string(), *on)).collect(), browser: true }
}

/// `router.handle(client, request)` with the abort listener of the TS: runs the request on the agent thread.
pub fn on_request(host: &Arc<AgentHost>, client: &SharedClient, request: ServerRequest) {
    let key = (crate::attention::client_id(host, client), request::id_key(&request.id));
    let tools = host.tools();
    if lock(&tools.early).take(&key) {
        // `if (request.signal?.aborted) return;`: no listener, no answer.
        return;
    }
    let token = CancellationToken::new();
    lock(&tools.running).insert(key.clone(), token.clone());
    let client = SharedClient::clone(client);
    let run = move |host: Arc<AgentHost>| async move {
        let request = request::ToolRequest::new(request, token);
        let tool_client = client::HostClient::new(&client);
        let env = host_env::HostEnv::new(&host, &client);
        let cx = dispatch::Cx { env: &env, state: &host.tools().state, client: &tool_client };
        dispatch::handle(&cx, &request).await;
        let tools = host.tools();
        let token = lock(&tools.running).remove(&key);
        if token.is_some_and(|token| !token.is_cancelled()) {
            lock(&tools.arrived).insert(key, ARRIVED_LIMIT);
        }
    };
    if host.on_agent_thread() {
        start_immediately(run(Arc::clone(host)));
    } else {
        host.spawn(run);
    }
}

/// The abort listener: the provider stopped waiting for a request (`provider_stopped_waiting`: the reason is
/// `PROVIDER_STOPPED_WAITING`).
pub fn on_request_cancelled(
    host: &Arc<AgentHost>,
    client: &SharedClient,
    id: &RequestId,
    provider_stopped_waiting: bool,
) {
    let client_id = crate::attention::client_id(host, client);
    let key = (client_id.clone(), request::id_key(id));
    let tools = host.tools();
    let token = lock(&tools.running).get(&key).cloned();
    if let Some(token) = token {
        if token.is_cancelled() {
            return;
        }
        crate::attention::browser(host).abort_request(&client_id, &request::id_json(id), &token, provider_stopped_waiting);
        return;
    }
    if lock(&tools.arrived).take(&key) {
        if let Err(error) = crate::attention::cancel_request(host, client, id, provider_stopped_waiting) {
            tracing::warn!(error = %error.message, "A request could not be cancelled in the attention registry.");
        }
        return;
    }
    lock(&tools.early).insert(key, EARLY_LIMIT);
}

/// `Effect.forkIn(scope, { startImmediately: true })`: the work runs at once up to its first wait, then as a task of the
/// agent thread.
fn start_immediately(work: impl Future<Output = ()> + 'static) {
    let mut work = Box::pin(work);
    let mut context = Context::from_waker(futures_util::task::noop_waker_ref());
    if work.as_mut().poll(&mut context).is_pending() {
        tokio::task::spawn_local(work);
    }
}

/// Installs the router on the host (from `install_parts`): the ports of the Rust tools engine (scope `tools`, see
/// [`engine::register_ports`]) and the handler of the provider requests of the client readers.
pub fn install(host: &Arc<AgentHost>) {
    engine::register_ports(host);
    host.client_readers().set_request_handler(Arc::new(on_request));
}
