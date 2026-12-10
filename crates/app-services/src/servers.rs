//! The remote servers (`RemoteServerManager` of `src/main/remote-server-manager.ts`) as the other channel groups use
//! them: every scoped call of a group to another server goes through [`RemoteServers::request`].
//!
//! Owner: SRV1 (`servers`, `remoteDesktop`, `hostBorrow`; `crates/servers`). The `servers:*` channels are the owner's
//! own. The methods here are those that other groups call (their `*RemoteServers` interfaces and `Pick`s): `request`
//! and `supportsCapability` (almost every group), `list` and `activeServerId`, the attachment and transfer helpers
//! (REV-BD, AUTH `instanceTransfer`, CATALOG `agentImport`) and the browser computer sharing (PREFS `agentAdmin`).
//!
//! Not ready (the defaults, [`NoRemoteServers`]): no server is known. `list` is empty, the active server is `"local"`,
//! no capability is supported, and a call to a server fails with [`ServiceError::server_not_found`] (as
//! `RemoteServerStore.require` for a server that is not in the list).
use crate::ServiceError;
use crate::error::TEXT_AGENT_SETTINGS_UNSUPPORTED;
use async_trait::async_trait;
use serde_json::Value;

/// `LOCAL_SERVER_ID`: this computer.
pub const LOCAL_SERVER_ID: &str = "local";

/// `RemoteRequestInit` (`src/main/remote-server-client.ts`): `{ method?, body?, timeoutMs? }`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteRequestInit {
    /// `GET` when `None`.
    pub method: Option<String>,
    pub body: Option<Value>,
    pub timeout_ms: Option<u64>,
}

impl RemoteRequestInit {
    pub fn post(body: Value) -> Self {
        Self { method: Some("POST".to_owned()), body: Some(body), timeout_ms: None }
    }
}

fn not_found<T>() -> Result<T, ServiceError> {
    Err(ServiceError::server_not_found())
}

#[async_trait]
#[allow(unused_variables)]
pub trait RemoteServers: Send + Sync {
    /// `list(): ServerSummary[]`. No servers: empty.
    async fn list(&self) -> Vec<Value> {
        Vec::new()
    }

    /// `activeServerId: string`. No servers: `"local"`.
    async fn active_server_id(&self) -> String {
        LOCAL_SERVER_ID.to_owned()
    }

    /// `supportsCapability(serverId, capability: TeamCurrentCapability): boolean`. No servers: false.
    async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
        false
    }

    /// `request(serverId, path, decoder, init?)`: a team API call on the server; the answer is the JSON body (the
    /// caller decodes it, as the TS `decoder` does), with the same errors and connection reports as Electron.
    async fn request(&self, server_id: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `browserComputerSharing(serverId): BrowserComputerSharing | null`. No servers: none.
    async fn browser_computer_sharing(&self, server_id: &str) -> Option<Value> {
        None
    }

    /// `setBrowserComputerSharing(serverId, sharing)`. No servers: fails with
    /// `error.team.agentSettingsUnsupported`, as for a server without browser computer sharing.
    async fn set_browser_computer_sharing(&self, server_id: &str, sharing: bool) -> Result<(), ServiceError> {
        Err(ServiceError::new(TEXT_AGENT_SETTINGS_UNSUPPORTED))
    }

    /// `forgetCachedAttachments(serverId)`. No servers: nothing cached.
    async fn forget_cached_attachments(&self, server_id: &str) {}

    /// `downloadAttachment(attachmentId, serverId?, preview?, size?, queued?): RemoteAttachment`. The last three TS
    /// arguments are `options`: `{ preview, size, queued }` (`Value::Null` when absent).
    async fn download_attachment(
        &self,
        attachment_id: &str,
        server_id: &str,
        options: Value,
    ) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `stopAttachmentDownload(attachmentId, serverId)`. No servers: nothing runs.
    async fn stop_attachment_download(&self, attachment_id: &str, server_id: &str) {}

    /// `uploadAttachment(name, mimeType, bytes, serverId?, requestId?): AttachmentSummary`.
    async fn upload_attachment(
        &self,
        name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        server_id: &str,
        request_id: Option<&str>,
    ) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `downloadSharedFile(sharedPath, serverId?, maxBytes?): { bytes, name }` as `(bytes, name)`.
    async fn download_shared_file(
        &self,
        shared_path: &str,
        server_id: &str,
        max_bytes: Option<u64>,
    ) -> Result<(Vec<u8>, String), ServiceError> {
        not_found()
    }

    /// `downloadWorkspaceFile(agentId, workspacePath, serverId?, maxBytes?, exactPath?): { bytes, name }`.
    async fn download_workspace_file(
        &self,
        agent_id: &str,
        workspace_path: &str,
        server_id: &str,
        max_bytes: Option<u64>,
        exact_path: bool,
    ) -> Result<(Vec<u8>, String), ServiceError> {
        not_found()
    }

    /// `stageAgentImport(serverId, bytes): AgentImportPreview`.
    async fn stage_agent_import(&self, server_id: &str, bytes: Vec<u8>) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `stageAgentImportInParts(serverId, path, size): AgentImportPreview`.
    async fn stage_agent_import_in_parts(&self, server_id: &str, path: &str, size: u64) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `stageInstanceTransfer(serverId, bytes): InstanceTransferPreview`.
    async fn stage_instance_transfer(&self, server_id: &str, bytes: Vec<u8>) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `downloadInstanceTransfer(serverId, input: ExportInstanceInput): Uint8Array`.
    async fn download_instance_transfer(&self, server_id: &str, input: Value) -> Result<Vec<u8>, ServiceError> {
        not_found()
    }

    /// `readInstanceTransferPart(serverId, { exportId, index }): Uint8Array`.
    async fn read_instance_transfer_part(
        &self,
        server_id: &str,
        export_id: &str,
        index: u32,
    ) -> Result<Vec<u8>, ServiceError> {
        not_found()
    }

    /// `sendInstanceTransferPart(serverId, { uploadId, index, sha256 }, bytes, onProgress?)`. The progress callback
    /// is the caller's: it gets the sent byte count.
    async fn send_instance_transfer_part(
        &self,
        server_id: &str,
        part: Value,
        bytes: Vec<u8>,
        on_progress: Option<Box<dyn Fn(u64) + Send + Sync>>,
    ) -> Result<(), ServiceError> {
        not_found()
    }

    /// `notificationLevels(serverId): AgentNotificationLevelsSnapshot`.
    async fn notification_levels(&self, server_id: &str) -> Result<Value, ServiceError> {
        not_found()
    }

    /// `readAgentConversationPage(agentId, anchor?, limit?, serverId?): ConversationPage`. `anchor`: the TS
    /// `ConversationPageAnchor` (`{ "type": "latest" }` when absent).
    async fn read_agent_conversation_page(
        &self,
        agent_id: &str,
        anchor: Value,
        limit: u32,
        server_id: &str,
    ) -> Result<Value, ServiceError> {
        not_found()
    }
}

/// The remote servers before their owner installs them: no server is known.
pub struct NoRemoteServers;

impl RemoteServers for NoRemoteServers {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_methods_are_methods_of_the_typescript_manager() {
        let source =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/remote-server-manager.ts"))
                .unwrap();
        let ours = include_str!("servers.rs");
        let mut checked = 0;
        for line in ours.lines() {
            let Some(name) =
                line.trim_start().strip_prefix("/// `").and_then(|rest| rest.split(['(', ':', '`']).next())
            else {
                continue;
            };
            if !name.chars().next().is_some_and(char::is_lowercase) || !name.chars().all(char::is_alphanumeric) {
                continue;
            }
            let defined =
                [format!("  {name}("), format!("  {name}<"), format!("  readonly {name} ="), format!("get {name}()")];
            assert!(defined.iter().any(|needle| source.contains(needle.as_str())), "{name}");
            checked += 1;
        }
        assert!(checked >= 20, "only {checked} methods checked");
        let host = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/contracts/src/ipc-team-host.ts"
        ))
        .unwrap();
        assert!(host.contains(&format!("export const LOCAL_SERVER_ID = \"{LOCAL_SERVER_ID}\";")));
    }

    #[tokio::test]
    async fn no_server_is_known() {
        let servers = NoRemoteServers;
        assert_eq!(servers.download_attachment("a", "s1", Value::Null).await, Err(ServiceError::server_not_found()));
        assert_eq!(
            servers.set_browser_computer_sharing("s1", true).await,
            Err(ServiceError::new(TEXT_AGENT_SETTINGS_UNSUPPORTED))
        );
        assert_eq!(servers.browser_computer_sharing("s1").await, None);
    }
}
