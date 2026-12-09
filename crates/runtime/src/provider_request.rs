//! The provider request seam of the async runtime services (RT-B). Small and stable on purpose: the compaction runner,
//! the turn services and the thread services are written against this trait only.
//!
//! It is the async face of what the TS services use from `AgentClient.request(...)` and `ProviderPort`
//! (`clientForAgent`, `isReady`). The sync `agent_client::AgentClient` trait stays the shape of the event stream; this trait
//! is for request/answer calls from tokio tasks. An adapter over the providers or claude crates implements it (its
//! `request` is already `async`); replay tests implement it with a scripted fake. Params and results are JSON values, as
//! on the wire. Nothing here does I/O and nothing needs tokio, so the trait compiles without the runtime crate's tokio
//! dependency.
//!
//! Decisions:
//! - Futures are boxed (`BoxFuture`) so the trait is object safe: services hold `Arc<dyn ProviderRequest>`.
//! - The decoder of TS (`decodeRecordResponse`) stays with the caller: the answer is a `serde_json::Value`.
//! - A request is cancelled by dropping its future (the runner races it against its cancellation token).
//! - Errors reuse `agent_client::ClientError` (timeout, provider stopped, turn active, other, JSON-RPC error).
//! - `ClientId` is the identity of one client instance. TS compares clients with `===` (a hold names the client that runs
//!   it, `clientEnded(client)` finds the holds of that client). A recreated client gets a new id.
use crate::agent_client::{ClientError, ContextCompaction};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// A boxed, sendable future (the return type of every async method of the seam traits).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Identity of one provider client instance (`client === other` in TS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u64);

/// One provider client, seen by the runtime services: capability members and `request`.
pub trait ProviderRequest: Send + Sync {
    /// Identity of this client instance.
    fn client_id(&self) -> ClientId;

    /// `client.provider` (for example `codex`, `claude`, `acp`).
    fn provider(&self) -> &str;

    /// `client.contextCompaction`; `None` when the client does not say (TS: member absent).
    fn context_compaction(&self) -> Option<ContextCompaction> {
        None
    }

    /// `client.compactsOnDemand === true`.
    fn compacts_on_demand(&self) -> bool {
        false
    }

    /// `client.promptCacheTtlMs?.(externalThreadId) ?? null`.
    fn prompt_cache_ttl_ms(&self, _external_thread_id: &str) -> Option<u64> {
        None
    }

    /// `client.request(method, params, decoder, timeoutMs)`. `timeout` of `None` means the client's own default.
    /// Dropping the returned future abandons the request.
    fn request<'a>(
        &'a self,
        method: &'a str,
        params: Value,
        timeout: Option<Duration>,
    ) -> BoxFuture<'a, Result<Value, ClientError>>;

    /// `client.notify(method, params)`: a request without an answer. Never fails visibly.
    fn notify(&self, _method: &str, _params: Option<Value>) {}
}

/// `ProviderPort`: where the services find the client of an agent.
pub trait ProviderDirectory: Send + Sync {
    /// `providers.clientForAgent(agent)`; `None` when the agent or its client is unknown.
    fn client_for_agent(&self, agent_id: &str) -> Option<Arc<dyn ProviderRequest>>;

    /// `providers.isReady()`.
    fn is_ready(&self) -> bool;
}

/// The message text of a client error, the text TS shows for `error.message` (`ClientError::Rpc` keeps the provider's
/// message).
pub fn client_error_text(error: &ClientError) -> String {
    match error {
        ClientError::Timeout { provider, method } => {
            format!("{provider} request timed out: {method}")
        }
        ClientError::Stopped { message, .. } => message.clone(),
        ClientError::TurnActive { provider } => {
            format!("{provider} is in a turn that it started itself.")
        }
        ClientError::Other(message) => message.clone(),
        ClientError::Rpc(_, message) => message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;

    impl ProviderRequest for Echo {
        fn client_id(&self) -> ClientId {
            ClientId(1)
        }
        fn provider(&self) -> &str {
            "codex"
        }
        fn request<'a>(
            &'a self,
            method: &'a str,
            params: Value,
            _timeout: Option<Duration>,
        ) -> BoxFuture<'a, Result<Value, ClientError>> {
            Box::pin(async move { Ok(serde_json::json!({ "method": method, "params": params })) })
        }
    }

    struct Directory;

    impl ProviderDirectory for Directory {
        fn client_for_agent(&self, agent_id: &str) -> Option<Arc<dyn ProviderRequest>> {
            (agent_id == "a1").then(|| Arc::new(Echo) as Arc<dyn ProviderRequest>)
        }
        fn is_ready(&self) -> bool {
            true
        }
    }

    #[test]
    fn traits_are_object_safe_and_defaults_match_a_missing_member() {
        let directory: Arc<dyn ProviderDirectory> = Arc::new(Directory);
        let client = directory.client_for_agent("a1").expect("client");
        assert!(directory.client_for_agent("a2").is_none());
        assert_eq!(client.provider(), "codex");
        assert_eq!(client.context_compaction(), None);
        assert!(!client.compacts_on_demand());
        assert_eq!(client.prompt_cache_ttl_ms("t"), None);
        client.notify("x", None);
    }

    #[test]
    fn error_text_matches_the_ts_messages() {
        let timeout = ClientError::Timeout {
            provider: "codex".into(),
            method: "thread/compact/start".into(),
        };
        assert_eq!(
            client_error_text(&timeout),
            "codex request timed out: thread/compact/start"
        );
        assert_eq!(
            client_error_text(&ClientError::TurnActive {
                provider: "acp".into()
            }),
            "acp is in a turn that it started itself."
        );
        assert_eq!(
            client_error_text(&ClientError::Rpc(-32000, "busy".into())),
            "busy"
        );
    }
}
