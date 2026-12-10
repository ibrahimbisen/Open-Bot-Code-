//! `agentAttachments` (`IPC_ENDPOINTS.agentAttachments`), owner REV-BD. Electron: `src/main/ipc/attachment-handlers.ts`.
//! The checks, the uploads to other servers and the file previews are in `crate::agent_groups::attachments`; the
//! preview pages (`codebot-visual://preview/<uuid>`) in `crate::agent_groups::preview_pages`.
//!
//! Not ported yet (they need `shell.openPath`, `shell.showItemInFolder`, the Downloads folder and
//! `mailbox.resolveAttachment` in the core): `agent:open-attachment`, `agent:open-shared-file`,
//! `agent:open-workspace-file`, `agent:download-attachments`, and the event `agent:attachment-download`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use crate::agent_groups::attachments::AttachmentChannels;
use crate::agent_groups::preview_pages::FilePreviewPages;
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, Registry};
use std::sync::Arc;

const REQUESTS: &[&str] = &[
    "agent:import-attachment-data",
    "agent:choose-attachments",
    "agent:discard-draft-attachment",
    "agent:stop-attachment-download",
    "agent:list-workspace-directory",
    "agent:preview-shared-file",
    "agent:preview-workspace-file",
    "agent:release-file-preview",
    "agent:add-preview-page",
];

/// The channels that take a server (`agentRequest` / `scopedHandler` in TypeScript).
const SCOPED: &[&str] = &[
    "agent:import-attachment-data",
    "agent:choose-attachments",
    "agent:discard-draft-attachment",
    "agent:stop-attachment-download",
    "agent:list-workspace-directory",
    "agent:preview-shared-file",
    "agent:preview-workspace-file",
];

pub const GROUP: Group = Group { name: "agentAttachments", requests: REQUESTS, remote: SCOPED, events: &[], register };

/// The file preview pages of this app: the shell's `codebot-visual` protocol serves them (`page`, `asset`).
pub fn preview_pages(context: &Context) -> Arc<FilePreviewPages> {
    context.shared(|_| FilePreviewPages::default())
}

fn attachment_channels(context: &Context) -> Arc<AttachmentChannels> {
    context.shared(|context| AttachmentChannels::new(context.services.clone(), preview_pages(context)))
}

pub(super) fn register_attachments(registry: &mut Registry, context: &Context, requests: &[&'static str]) {
    let channels = attachment_channels(context);
    for method in requests {
        let channels = Arc::clone(&channels);
        registry.register(method, move |call: Call| {
            let channels = Arc::clone(&channels);
            async move {
                match channels.call(&call.method, &call.params).await {
                    Some(answer) => answer.map_err(RpcError::from),
                    None => Err(RpcError::internal(format!("{} is not an attachment channel.", call.method))),
                }
            }
        });
    }
}

fn register(registry: &mut Registry, context: &Context) {
    register_attachments(registry, context, GROUP.requests);
}
