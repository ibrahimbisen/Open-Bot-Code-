//! [`HostEnv`]: the router's services on the Rust host. Each method answers from the part of the host that has it; the
//! parts the host does not have yet keep the not-ready default of [`ToolEnv`] (`agent-host.md` lists them).
use super::client::ToolClient;
use super::engine::RustOutcome;
use super::env::{Fut, Res, ToolEnv};
use super::request::ToolRequest;
use crate::host::{AgentHost, ReportedError};
use crate::ports::SharedClient;
use codebot_runtime::attention_approvals::registry::SurfacedUiBlock;
use codebot_runtime::conversation_runtime::ConversationRuntime;
use codebot_runtime::tool_catalog::Gate;
use codebot_runtime::tools::ToolError;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_util::sync::CancellationToken;

/// The services of one request: the host and the provider client of the request.
pub struct HostEnv {
    host: Arc<AgentHost>,
    client: SharedClient,
}

impl HostEnv {
    pub fn new(host: &Arc<AgentHost>, client: &SharedClient) -> Self {
        Self { host: Arc::clone(host), client: SharedClient::clone(client) }
    }

    fn conversation<R>(
        &self,
        work: impl FnOnce(&mut ConversationRuntime<crate::conversation::HostConversationStore>) -> R,
    ) -> Res<R> {
        self.host.conversation().with(&self.host, work).map_err(ToolError::Failed)
    }

    fn client_id(&self) -> String {
        self.host.ports().client_id(&self.client)
    }
}

/// A failure of the attention registry: the text of what the TS threw.
fn thrown(message: String) -> ToolError {
    ToolError::Failed(message)
}

/// A failure of a host part: its message, as the TS error.
fn failed(error: crate::error::AgentError) -> ToolError {
    ToolError::Failed(error.message)
}

impl ToolEnv for HostEnv {
    fn now_ms(&self) -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_millis() as f64)
    }

    fn random_uuid(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }

    fn gate(&self) -> Gate {
        self.host.tools().gate()
    }

    fn browser_allowed(&self) -> bool {
        self.gate().browser
    }

    fn emit_error(&self, code: &str, error: &ToolError, agent_id: Option<&str>) {
        let reported = match error {
            ToolError::Failed(message) => ReportedError::error(message.clone(), None),
            ToolError::Invalid(_) => ReportedError::error(error.message(), None),
            ToolError::Other(text) => ReportedError::text(text.clone()),
        };
        self.host.emit_error(code, &reported, agent_id, None, None);
    }

    fn redact_text(&self, text: &str) -> String {
        self.host.parts().redact_text(text)
    }

    fn redact_mcp(&self, text: &str) -> String {
        self.host.redact_mcp(text)
    }

    fn register_secret_value(&self, value: &str) {
        self.host.parts().register_secret_value(value);
    }

    fn agent_for_thread(&self, thread_id: &str) -> Res<Option<String>> {
        self.conversation(|runtime| runtime.registry.agent_for_thread(thread_id).map(str::to_string))
    }

    fn public_thread_id(&self, agent_id: &str, thread_id: &str) -> Res<String> {
        self.conversation(|runtime| runtime.public_thread_id(agent_id, thread_id))
    }

    fn history_scope(&self, thread_id: &str, _client: &dyn ToolClient) -> Res<Option<(String, String)>> {
        let client = self.client_id();
        self.conversation(|runtime| runtime.registry.history_scope(thread_id, &client))
    }

    fn is_execution_thread(&self, thread_id: &str) -> Res<bool> {
        self.conversation(|runtime| runtime.is_execution_thread(Some(thread_id)))
    }

    fn is_task_thread(&self, thread_id: &str) -> Res<bool> {
        self.conversation(|runtime| runtime.is_task_thread(Some(thread_id)))
    }

    fn task_for_thread(&self, thread_id: &str) -> Res<Option<String>> {
        crate::threads::tasks::task_for_thread(&self.host, thread_id).map_err(failed)
    }

    fn task_has(&self, agent_id: &str, task_id: &str) -> Res<bool> {
        crate::threads::tasks::has(&self.host, agent_id, task_id).map_err(failed)
    }

    fn task_require(&self, agent_id: &str, task_id: &str) -> Res<Value> {
        crate::threads::tasks::require(&self.host, agent_id, task_id).map(|task| task.to_json()).map_err(failed)
    }

    fn task_thread_id(&self, task_id: &str) -> Res<Option<String>> {
        crate::threads::tasks::thread_id(&self.host, task_id).map_err(failed)
    }

    fn is_person_thread(&self, agent_id: &str, thread_id: &str) -> Res<bool> {
        crate::threads::tasks::is_person_thread(&self.host, agent_id, thread_id).map_err(failed)
    }

    fn is_side_thread(&self, agent_id: &str, task_id: &str) -> Res<bool> {
        crate::threads::tasks::is_side_thread(&self.host, agent_id, task_id).map_err(failed)
    }

    fn is_routine_thread(&self, task_id: &str) -> Res<bool> {
        crate::threads::tasks::is_routine_thread(&self.host, task_id).map_err(failed)
    }

    fn tasks_handle_tool<'a>(&'a self, params: &'a Value, caller: &'a Value) -> Fut<'a, Option<Value>> {
        Box::pin(async move {
            let caller = crate::threads::tasks::TaskCaller {
                agent_id: caller.get("agentId").and_then(Value::as_str).unwrap_or_default().to_string(),
                in_execution_thread: caller.get("inExecutionThread") == Some(&Value::Bool(true)),
                requester_ids: caller
                    .get("requesterIds")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default(),
            };
            crate::threads::tasks::handle_tool(&self.host, params, &caller).await.map_err(failed)
        })
    }

    fn waits_for(&self, agent_id: &str) -> Res<Vec<Value>> {
        crate::attention::waits_for(&self.host, agent_id)
            .map(|kinds| kinds.into_iter().map(|kind| Value::String(kind.to_string())).collect())
            .map_err(failed)
    }

    fn has_local_skill_tools(&self) -> bool {
        // The app always gives `localSkillTools`; until the part is ported its tools fail as not ready.
        true
    }

    fn store_list(&self) -> Res<Vec<Value>> {
        let store = self.host.store().map_err(|error| ToolError::Failed(error.message))?;
        Ok(store.list().into_iter().map(Value::Object).collect())
    }

    fn surface_approval(&self, _client: &dyn ToolClient, request: &ToolRequest, kind: &str) -> Res<()> {
        crate::attention::surface_approval(&self.host, &self.client, &request.server_request(), kind).map_err(thrown)
    }

    fn surface_legacy_approval(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        crate::attention::surface_legacy_approval(&self.host, &self.client, &request.server_request()).map_err(thrown)
    }

    fn surface_prompt(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        crate::attention::surface_prompt(&self.host, &self.client, &request.server_request()).map_err(thrown)
    }

    fn surface_mcp_elicitation(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        crate::attention::surface_mcp_elicitation(&self.host, &self.client, &request.server_request()).map_err(thrown)
    }

    fn surface_dynamic_prompt(&self, _client: &dyn ToolClient, request: &ToolRequest) -> Res<()> {
        crate::attention::surface_dynamic_prompt(&self.host, &self.client, &request.server_request()).map_err(thrown)
    }

    fn surface_ui_block(
        &self,
        _client: &dyn ToolClient,
        request: &ToolRequest,
        block: &Value,
        auto_action: Option<&Value>,
    ) -> Res<()> {
        let surfaced = SurfacedUiBlock {
            block_id: block.get("blockId").and_then(Value::as_str).unwrap_or_default().to_string(),
            spec: block.get("spec").cloned().unwrap_or(Value::Null),
            api_key: block.get("apiKey").map(|key| {
                (
                    key.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    key.get("vault").and_then(Value::as_bool) == Some(true),
                )
            }),
            vault_kind: block.pointer("/vault/kind").and_then(Value::as_str).map(str::to_string),
            location: block.get("location").and_then(Value::as_bool) == Some(true),
        };
        let auto = auto_action.map(|auto| {
            (
                auto.get("actionId").and_then(Value::as_str).unwrap_or_default().to_string(),
                auto.get("afterMs").and_then(Value::as_f64).unwrap_or(0.0),
            )
        });
        let client = self.client_id();
        let request = request.to_json();
        crate::attention::step(&self.host, |registry, ports| {
            registry.surface_ui_block(ports, &client, &request, surfaced, auto.as_ref().map(|(id, ms)| (id.as_str(), *ms)))
        })
        .map_err(|error| ToolError::Failed(error.message))?
        .map_err(thrown)
    }

    fn rust_tool_owns<'a>(&'a self, tool: &'a str) -> Fut<'a, bool> {
        Box::pin(async move {
            let owned = self
                .host
                .tools()
                .engine_tools
                .get_or_try_init(|| async {
                    let reply = self.host.engine_call("runtime:tools.list", json!({})).await?;
                    let tools: HashSet<String> = reply
                        .get("tools")
                        .and_then(Value::as_array)
                        .map(|tools| tools.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    Ok::<_, codebot_runtime::host_ports::engines::EngineError>(tools)
                })
                .await;
            match owned {
                Ok(owned) => Ok(owned.contains(tool)),
                Err(error) => {
                    // `RustToolRoute` is `null` when the engine does not start: the TS keeps its own path.
                    tracing::warn!(error = %error.message, "The Rust tools engine did not list its tools.");
                    Ok(false)
                }
            }
        })
    }

    fn rust_tool_call<'a>(&'a self, params: &'a Value, signal: &'a CancellationToken) -> Fut<'a, RustOutcome> {
        Box::pin(async move {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = format!("tool-{}", SEQ.fetch_add(1, Ordering::Relaxed) + 1);
            let thread_id = params.get("threadId").and_then(Value::as_str).unwrap_or_default();
            let agent_id = self.agent_for_thread(thread_id)?;
            let gate = self.gate();
            let features: serde_json::Map<String, Value> =
                gate.features.iter().map(|(name, on)| (name.clone(), Value::Bool(*on))).collect();
            let request = json!({
                "id": id,
                "call": params,
                "agentId": agent_id,
                "gate": { "features": features, "browser": gate.browser },
                "sidebar": true,
                "tables": true,
            });
            let call = self.host.engine_call("runtime:tools.call", request);
            tokio::pin!(call);
            let reply = tokio::select! {
                reply = &mut call => reply,
                () = signal.cancelled() => {
                    if let Err(error) = self.host.engine_call("runtime:tools.cancel", json!({ "id": id })).await {
                        tracing::warn!(error = %error.message, "The Rust tools engine did not take a cancellation.");
                    }
                    call.await
                }
            };
            match reply {
                Ok(reply) => Ok(RustOutcome::from_reply(&reply)),
                Err(error) => {
                    let reason = error.message;
                    let tool = params.get("tool").and_then(Value::as_str).unwrap_or_default();
                    tracing::warn!(tool, error = %reason, "The Rust tool router did not answer a tool call.");
                    Ok(RustOutcome::Error(format!("Error: The Rust tool router did not answer: {reason}")))
                }
            }
        })
    }
}
