//! The calls of `AgentService` to `#threads` (the TypeScript `ThreadLifecycle` of
//! `src/backend/agent/thread-lifecycle.ts`) over the Rust thread lifecycle (`runtime:threads.*`).
//!
//! Never call these from an answer of the `threads` port scope: the thread lifecycle holds its engine lock while it
//! waits for its port answers, so a request from there waits for the lock and fails.
//!
//! Owner: AGENT-ENGINES.
use super::{reply_result, start_engines};
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::ports::SharedClient;
use codebot_runtime::agent_client::{Capabilities, ClientMembers};
use codebot_runtime::thread_lifecycle::ThreadLifecycle;
use serde_json::{Value, json};
use std::sync::Arc;

/// One `runtime:threads.<method>` request.
pub async fn request(host: &Arc<AgentHost>, method: &str, params: Value) -> AgentResult<Value> {
    start_engines(host).await?;
    let reply = host
        .engine_call(&format!("runtime:threads.{method}"), params)
        .await
        .map_err(|error| AgentError::new(error.message))?;
    reply_result(host, "threads", method, &reply)
}

/// `#threads.mainRunsBackgroundWork(agent)`: the agent's main provider session still runs background work (a Claude
/// session with background tasks).
pub async fn main_runs_background_work(host: &Arc<AgentHost>, agent: &Value) -> AgentResult<bool> {
    let result = request(host, "mainRunsBackgroundWork", json!({ "agent": agent })).await?;
    Ok(result.as_bool().unwrap_or(false))
}

/// The capabilities and the optional members of a client, without its lock: from the provider runtime, else (a client
/// that the runtime did not make) only when its lock is free.
fn client_parts(host: &AgentHost, client: &SharedClient) -> Option<(Capabilities, ClientMembers)> {
    host.providers().describe_client(client).or_else(|| {
        let guard = client.try_lock().ok()?;
        Some((guard.capabilities().clone(), guard.members()))
    })
}

/// The names of the optional members that the thread lifecycle tests (`Client.methods` of the runtime).
fn method_names(members: &ClientMembers) -> Vec<&'static str> {
    [
        (members.release_thread, "releaseThread"),
        (members.name_thread, "nameThread"),
        (members.holds_background_work, "holdsBackgroundWork"),
        (members.mcp_tools_fixed_at_start, "mcpToolsFixedAtStart"),
        (members.archive_thread, "archiveThread"),
        (members.newest_turn_id, "newestTurnId"),
        (members.catalog_as_mcp_tools, "catalogAsMcpTools"),
        (members.session_mcp_server_name, "sessionMcpServerName"),
        (members.read_history, "readHistory"),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
    .collect()
}

/// The describer of the port host ([`crate::ports::AgentPorts::set_client_describer`]): `turnContext` and `methods`.
fn client_keys(host: &AgentHost, client: &SharedClient) -> Option<Value> {
    let (capabilities, members) = client_parts(host, client)?;
    Some(json!({ "turnContext": capabilities.turn_context, "methods": method_names(&members) }))
}

/// A client as the thread lifecycle reads it (`Client::from_json` of the runtime): `{"$client": id, provider,
/// readsHistory, turnContext, methods}`.
pub fn describe_client(host: &AgentHost, client: &SharedClient) -> Value {
    let (provider, reads_history) = client_parts(host, client)
        .map(|(capabilities, members)| (capabilities.provider, members.read_history))
        .unwrap_or_default();
    host.ports().encode_client(client, &provider, reads_history)
}

/// `loadSessionForCompaction` / `rotateProviderSession` of the compaction runner (a request with the described client).
async fn session_call(host: &Arc<AgentHost>, method: &str, agent_id: &str, client: &SharedClient, thread_id: &str) -> Result<Value, String> {
    let client = describe_client(host, client);
    request(host, method, json!({ "agentId": agent_id, "client": client, "externalThreadId": thread_id }))
        .await
        .map_err(|error| error.message)
}

/// `#threads.rotatesSession(agentId, externalThreadId)`, at once: the session is the active session of the agent's own
/// thread or of a channel thread. It reads only the ports (no state of the thread lifecycle), so it runs here with the
/// `threads` scope answered on the agent thread, without the engine lock that a running thread request holds.
pub fn rotates_session(host: &Arc<AgentHost>, agent_id: &str, thread_id: &str) -> AgentResult<bool> {
    let (agent, thread) = (agent_id.to_string(), thread_id.to_string());
    host.run_blocking(move |host| {
        let mut ports = super::InlinePorts { host: &host, scope: "threads" };
        ThreadLifecycle::default()
            .rotates_session(&mut ports, &agent, &thread)
            .map_err(|error| AgentError::new(super::drain::turn_error_text(error)))
    })?
}

/// Registers `clients.describe` of the `threads` scope and gives the compaction runner its thread lifecycle hooks.
pub(super) fn install(host: &Arc<AgentHost>) {
    let weak = Arc::downgrade(host);
    let describer_host = weak.clone();
    host.ports().set_client_describer(Arc::new(move |client: &SharedClient| -> Option<Value> {
        let host: Arc<AgentHost> = describer_host.upgrade()?;
        client_keys(host.as_ref(), client)
    }));
    host.ports().answer("threads", "clients.describe", super::port_now(&weak, |host, request| {
        let id = request.arg(0).as_str().unwrap_or_default();
        let client = host.ports().client_of_id(id).ok_or_else(|| format!("The client {id} is gone."))?;
        Ok(describe_client(host, &client))
    }));
    host.compaction().set_sessions(crate::compaction::SessionHooks {
        load: Arc::new(|host, agent_id, client, thread_id| {
            Box::pin(async move {
                let loaded = session_call(&host, "loadSessionForCompaction", &agent_id, &client, &thread_id).await?;
                Ok(loaded.as_bool().unwrap_or(false))
            })
        }),
        rotate: Arc::new(|host, agent_id, client, thread_id| {
            Box::pin(async move {
                let rotated = session_call(&host, "rotateProviderSession", &agent_id, &client, &thread_id).await?;
                Ok(rotated.as_str().map(str::to_string))
            })
        }),
        rotates: Arc::new(|host, agent_id, thread_id| match rotates_session(host, agent_id, thread_id) {
            Ok(rotates) => rotates,
            Err(error) => {
                tracing::warn!(agent_id, thread_id, error = %error.message, "The session rotation check failed.");
                false
            }
        }),
    });
}
