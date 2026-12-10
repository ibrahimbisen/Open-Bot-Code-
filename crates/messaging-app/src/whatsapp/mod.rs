//! WhatsApp in the messaging service of the app without TypeScript (owner MSG-B): the 32 WhatsApp channels of
//! src/main/ipc/messaging-handlers.ts (16 local `messaging:*-whatsapp-*`, 16 `messaging:host-*-whatsapp-*` with their
//! remote halves) over `WhatsAppConnect` and the WhatsApp runtime of `codebot-whatsapp`.
//!
//! [`WhatsAppPart`] is what `MessagingService` holds when it has a WhatsApp runtime (`options.whatsapp`): the runtime
//! (from the core's WhatsApp host, `whatsapp:init` with `<userData>/whatsapp`), `WhatsAppConnect` as the runtime's
//! policy and the loop's connection hooks, and the WhatsApp driver of the loop.
mod channels;
mod contracts;
mod inputs;
mod remote;
mod service;
#[cfg(test)]
mod tests;

use codebot_bridge::server::{Call, Registry};
use codebot_messaging::history::MessagingHistoryStore;
use codebot_messaging::service::drivers::DriverRegistry;
use codebot_messaging::service::ports::ConnectionHooks;
use codebot_messaging::store::MessagingStore;
use codebot_whatsapp::app::connect::WhatsAppConnect;
use codebot_whatsapp::app::driver::WhatsAppDriver;
use codebot_whatsapp::app::runtime::WhatsAppRuntime;
use codebot_whatsapp::host::WhatsAppHost;
use serde_json::{Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::task::{Context, Poll, Waker};

use crate::app::MessagingApp;
use crate::error::{AppError, AppResult};

/// The 32 WhatsApp channels, in the order of `IPC_ENDPOINTS.messaging`.
pub(crate) const METHODS: &[&str] = &[
    "messaging:get-whatsapp-overview",
    "messaging:start-whatsapp-link",
    "messaging:get-whatsapp-link-state",
    "messaging:cancel-whatsapp-link",
    "messaging:disconnect-whatsapp-number",
    "messaging:reconnect-whatsapp-number",
    "messaging:set-whatsapp-enabled",
    "messaging:add-whatsapp-orchestrator",
    "messaging:list-whatsapp-groups",
    "messaging:add-whatsapp-sender",
    "messaging:remove-whatsapp-sender",
    "messaging:answer-whatsapp-request",
    "messaging:set-whatsapp-own-number",
    "messaging:set-whatsapp-working-message",
    "messaging:set-whatsapp-status-reactions",
    "messaging:set-whatsapp-sender-read-only",
    "messaging:host-get-whatsapp-overview",
    "messaging:host-start-whatsapp-link",
    "messaging:host-get-whatsapp-link-state",
    "messaging:host-cancel-whatsapp-link",
    "messaging:host-disconnect-whatsapp-number",
    "messaging:host-reconnect-whatsapp-number",
    "messaging:host-set-whatsapp-enabled",
    "messaging:host-add-whatsapp-orchestrator",
    "messaging:host-list-whatsapp-groups",
    "messaging:host-add-whatsapp-sender",
    "messaging:host-remove-whatsapp-sender",
    "messaging:host-answer-whatsapp-request",
    "messaging:host-set-whatsapp-own-number",
    "messaging:host-set-whatsapp-working-message",
    "messaging:host-set-whatsapp-status-reactions",
    "messaging:host-set-whatsapp-sender-read-only",
];

/// Registers the handlers of [`METHODS`]. `call.params` is the renderer's payload (`{ serverId, payload }` for the
/// `host-*` channels, which check their scope themselves: the shell routes them to other servers too).
pub(crate) fn register(registry: &mut Registry, app: &Arc<MessagingApp>) {
    for &method in METHODS {
        let app = Arc::clone(app);
        registry.register(method, move |call: Call| {
            let app = Arc::clone(&app);
            async move { channels::handle(&app, &call.method, &call.params).await.map_err(AppError::into_rpc) }
        });
    }
}

/// The WhatsApp part of the messaging service.
pub(crate) struct WhatsAppPart {
    runtime: Arc<WhatsAppRuntime>,
    connect: Arc<WhatsAppConnect>,
}

impl WhatsAppPart {
    /// The runtime of the core's WhatsApp host on `root` (`<userData>/whatsapp`), `WhatsAppConnect` over the
    /// service's stores as its policy, and the WhatsApp driver of the loop with `WhatsAppConnect`'s hooks. Fails when
    /// the host runs on another folder.
    pub(crate) fn new(
        app: Weak<MessagingApp>,
        host: Arc<WhatsAppHost>,
        root: PathBuf,
        store: Arc<dyn MessagingStore>,
        history: Arc<dyn MessagingHistoryStore>,
        drivers: &Arc<DriverRegistry>,
    ) -> AppResult<Arc<Self>> {
        let runtime = init_runtime(&host, &root)?;
        let ports = Arc::new(service::ConnectPorts { app });
        let connect = WhatsAppConnect::new(Arc::clone(&runtime), store, history, ports);
        drivers.register(
            Arc::new(WhatsAppDriver::new(Arc::clone(&runtime))),
            Some(Arc::clone(&connect) as Arc<dyn ConnectionHooks>),
        );
        Ok(Arc::new(WhatsAppPart { runtime, connect }))
    }

    /// `accounts()` of `WhatsAppConnect`: each number with credentials, its senders, requests and settings.
    pub(crate) fn accounts(&self) -> Vec<Value> {
        self.connect.accounts().iter().filter_map(|account| serde_json::to_value(account).ok()).collect()
    }

    /// `postsAsOwner`: on the owner's own number, a post to another chat than the own one.
    pub(crate) fn posts_as_owner(&self, connection_id: &str, platform_channel_id: &str) -> bool {
        self.connect.posts_as_owner(connection_id, platform_channel_id)
    }

    /// The WhatsApp part of `#pruneHistory`: the saved files of the pruned history, and (while there are WhatsApp
    /// numbers) the files saved before the cutoff.
    pub(crate) fn prune(&self, saved_before_ms: i64, deleted_paths: &[String], has_whatsapp: bool) {
        self.runtime.delete_saved_files(deleted_paths);
        if has_whatsapp {
            self.runtime.prune_files(saved_before_ms);
        }
    }

    /// `cancelLink` (the start of `stop`).
    pub(crate) async fn cancel_link(&self) {
        self.connect.cancel_link().await;
    }

    /// The end of `stop`: `runtime.closeAll()`, and the tasks of `WhatsAppConnect` end.
    pub(crate) async fn stop(&self) {
        self.runtime.close_all();
        self.connect.shutdown().await;
    }
}

/// `whatsapp:init { root }` of the host (it answers at once), then its runtime.
fn init_runtime(host: &WhatsAppHost, root: &Path) -> AppResult<Arc<WhatsAppRuntime>> {
    let init = host.call("whatsapp:init", json!({ "root": root.to_string_lossy() }));
    let mut init = std::pin::pin!(init);
    match init.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(Ok(_)) => {}
        Poll::Ready(Err(error)) => return Err(AppError::new(error.message)),
        Poll::Pending => return Err(AppError::new("The WhatsApp runtime did not start.")),
    }
    host.runtime().map_err(|error| AppError::new(error.message))
}
