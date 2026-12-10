//! `app` (`IPC_ENDPOINTS.app`), owner CORE3. Electron: `src/main/ipc/app-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
//!
//! The preference channels of the group are in `crate::app_prefs` (`RENDERER_METHODS`); the shell answers the window,
//! link and info channels. This module has the channels that read the stores of other parts.
use super::{Context, Group};
use crate::prefs::Prefs;
use codebot_bridge::protocol::RpcError;
use codebot_bridge::server::{Call, Registry};
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};
use std::sync::Arc;

/// `app:get-approval-automation`: `approvalAutomation.current()` (`app-handlers.ts`; the store is PREFS's
/// `prefs::approval`, the one that `agent:admin:update-settings` changes).
pub const GET_APPROVAL_AUTOMATION: &str = "app:get-approval-automation";
/// `app:get-sent-message-stats`: `service.readSentMessageStats()`, the main database's
/// `readSentMessageStats` (`{ firstSentAt, sentCount }` of the user's messages, routine runs not counted).
pub const GET_SENT_MESSAGE_STATS: &str = "app:get-sent-message-stats";

pub const GROUP: Group = Group {
    name: "app",
    requests: &["app:get-approval-automation", "app:get-sent-message-stats"],
    remote: &[],
    events: &[],
    register,
};

fn register(registry: &mut Registry, context: &Context) {
    let prefs = Prefs::shared(context);
    registry.register(GET_APPROVAL_AUTOMATION, move |_call: Call| approval_automation(Arc::clone(&prefs)));
    let db = Arc::clone(&context.db);
    registry.register(GET_SENT_MESSAGE_STATS, move |_call: Call| sent_message_stats(Arc::clone(&db)));
}

/// The file work runs off the runtime threads; the known agents come from the agent service.
async fn approval_automation(prefs: Arc<Prefs>) -> Result<Value, RpcError> {
    tokio::task::spawn_blocking(move || prefs.approval_automation())
        .await
        .map_err(|error| RpcError::internal(format!("The preference task failed: {error}")))?
        .map_err(crate::prefs::fail::Failure::into_rpc)
}

async fn sent_message_stats(db: Arc<MainDb>) -> Result<Value, RpcError> {
    tokio::task::spawn_blocking(move || db.call("db:threads.queries.sentMessageStats", &json!({})))
        .await
        .map_err(|error| RpcError::internal(format!("The database task failed: {error}")))?
        .map_err(|error| RpcError::internal(error.message))
}
