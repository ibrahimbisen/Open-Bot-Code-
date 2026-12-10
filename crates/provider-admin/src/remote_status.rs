//! `readRemoteAgentStatus` (src/main/ipc/remote-agent-status.ts): the agent status of another server, with the
//! model source of each provider when the server reports them.
use crate::contract::{decode_agent_status_from_host, decode_provider_model_sources, with_model_sources};
use codebot_app_services::{RemoteRequestInit, RemoteServers, ServiceError};
use serde_json::{Value, json};

/// `TEAM_API_ROUTES.agents.status`.
pub const AGENT_STATUS_ROUTE: &str = "/v1/agents/status";
/// `PROVIDER_MODEL_SOURCE_CAPABILITY`.
pub const PROVIDER_MODEL_SOURCE_CAPABILITY: &str = "provider-model-source-v1";
/// `PROVIDER_MODEL_SOURCE_ROUTES.list`.
pub const PROVIDER_MODEL_SOURCE_ROUTE: &str = "/v1/providers/model-sources";

/// `readRemoteAgentStatus(remoteServers, serverId)`: the two reads run at the same time; a failed model source read
/// gives no sources, and a failed status read fails the call.
pub async fn read_remote_agent_status(servers: &dyn RemoteServers, server: &str) -> Result<Value, ServiceError> {
    let status = servers.request_decoded(server, AGENT_STATUS_ROUTE, RemoteRequestInit::default(), decode_agent_status_from_host);
    let sources = async {
        if !servers.supports_capability(server, PROVIDER_MODEL_SOURCE_CAPABILITY).await {
            return Vec::new();
        }
        servers
            .request_decoded(server, PROVIDER_MODEL_SOURCE_ROUTE, RemoteRequestInit::post(json!({})), decode_provider_model_sources)
            .await
            .ok()
            .and_then(|sources| sources.as_array().cloned())
            .unwrap_or_default()
    };
    let (status, sources) = tokio::join!(status, sources);
    Ok(with_model_sources(status?, &sources))
}
