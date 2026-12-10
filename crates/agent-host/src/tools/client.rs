//! The provider client as the tool router uses it (`AgentClient` of `src/backend/agent-client.ts`): the provider name,
//! `running`, `respond`, `respondError` and the optional per-thread members that the router reads.
//!
//! [`HostClient`] is a client of the host ([`SharedClient`]); the parity tests use a fake that logs each call.
use crate::ports::SharedClient;
use codebot_runtime::agent_client::{RequestId, RpcError};
use codebot_runtime::tools::ToolError;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::PoisonError;

/// A future of the agent thread (not `Send`).
pub type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What the router needs of the client that sent a request.
pub trait ToolClient {
    /// `client.provider`.
    fn provider(&self) -> String;
    /// `client.running`.
    fn running(&self) -> bool;
    /// `client.respond(id, result)`.
    fn respond(&self, id: &RequestId, result: Value);
    /// `client.respondError(id, { code, message })`. `Err` is what the TypeScript client throws (a stopped process).
    fn respond_error(&self, id: &RequestId, code: i64, message: &str) -> Result<(), String>;
    /// `client.deferredMcpTools?.(threadId)`: true when the client defers the user's MCP tools.
    fn deferred_mcp_tools(&self, thread_id: &str) -> bool;
    /// `client.relaysMcpServer?.(threadId, config)`; `None` when the client does not have the member.
    fn relays_mcp_server(&self, _thread_id: &str, _config: &Value) -> Option<bool> {
        None
    }
    /// `client.callRelayedMcpTool?.(threadId, config, tool, arguments)`; `None` when the client does not have the
    /// member (the TypeScript then uses `Effect.succeed(null)`).
    #[allow(clippy::type_complexity)]
    fn call_relayed_mcp_tool<'a>(
        &'a self,
        _thread_id: &'a str,
        _config: &'a Value,
        _tool: &'a str,
        _arguments: &'a Value,
    ) -> Option<LocalFuture<'a, Result<Option<Value>, ToolError>>> {
        None
    }
}

/// A provider client of the host.
pub struct HostClient {
    client: SharedClient,
}

impl HostClient {
    pub fn new(client: &SharedClient) -> Self {
        Self { client: SharedClient::clone(client) }
    }

    pub fn shared(&self) -> &SharedClient {
        &self.client
    }

    fn with<R>(&self, work: impl FnOnce(&mut Box<dyn codebot_runtime::agent_client::AgentClient + Send>) -> R) -> R {
        let mut client = self.client.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut client)
    }
}

impl ToolClient for HostClient {
    fn provider(&self) -> String {
        self.with(|client| client.capabilities().provider.clone())
    }

    fn running(&self) -> bool {
        self.with(|client| client.running())
    }

    fn respond(&self, id: &RequestId, result: Value) {
        self.with(|client| client.respond(id, result));
    }

    fn respond_error(&self, id: &RequestId, code: i64, message: &str) -> Result<(), String> {
        let error = RpcError { code, message: message.to_string(), data: None };
        self.with(|client| client.respond_error(id, error));
        Ok(())
    }

    fn deferred_mcp_tools(&self, thread_id: &str) -> bool {
        self.with(|client| client.deferred_mcp_tools(thread_id))
    }
}
