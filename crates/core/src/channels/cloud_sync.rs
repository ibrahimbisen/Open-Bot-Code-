//! `cloudSync` (`IPC_ENDPOINTS.cloudSync`), owner AUTH-B. Electron: `src/main/ipc/cloud-sync-handlers.ts`.
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group, SECRET_STORAGE_UNAVAILABLE};
use codebot_bridge::protocol::{RpcError, code};
use codebot_bridge::server::Registry;
use codebot_cloud_sync::effects::AppShell;
use codebot_cloud_sync::{App, AppConfig};
use serde_json::{Value, json};
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "cloudSync",
    requests: &["cloud-sync:status", "cloud-sync:connect", "cloud-sync:cancel", "cloud-sync:disconnect"],
    remote: &[],
    events: &["cloud-sync:changed"],
    register,
};

/// `TEARDOWN_ORDER.cloudSync` of `src/main/application-services.ts`.
const TEARDOWN_CLOUD_SYNC: f64 = 106.9;

/// The Cloud Sync sign-in, the live pages and their shares of the app: one for the groups `cloudSync`, `livePages`
/// and `livePageShares`.
pub(crate) struct LiveApp(pub(crate) Arc<App>);

/// The app's [`LiveApp`]: made at the first call, with the app's secret cipher and the shell's link opener.
pub(crate) fn app(context: &Context) -> Arc<App> {
    let shared = context.shared(|context| {
        let config = AppConfig::new(context.user_data.clone(), Arc::new(context.cipher(SECRET_STORAGE_UNAVAILABLE)));
        config.effects.set(Arc::new(AppShell(context.services.clone())));
        let app = App::new(config);
        let events = context.clone();
        app.cloud_sync.on_changed(Arc::new(move |status: &Value| events.emit("cloud-sync:changed", status.clone())));
        let stopping = Arc::clone(&app);
        context.on_shutdown(TEARDOWN_CLOUD_SYNC, "Cloud Sync", move || async move { stopping.stop() });
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let loading = Arc::clone(&app);
            runtime.spawn(async move { loading.ready().await });
        }
        LiveApp(app)
    });
    Arc::clone(&shared.0)
}

/// A rejected call as Electron's `withReference` shows a plain `Error` (`src/main/trusted-ipc.ts`): the text, and the
/// reference that `errorReference` finds in it.
pub(crate) fn failure(message: impl Into<String>) -> RpcError {
    let message = message.into();
    let reference = crate::agent_groups::reference::error_reference(&message, None, None);
    let mut error = RpcError::new(code::INTERNAL, message);
    if let Some(reference) = reference {
        error.data = Some(json!({ "reference": reference }));
    }
    error
}

fn register(registry: &mut Registry, context: &Context) {
    let app = app(context);
    let status = Arc::clone(&app);
    registry.register("cloud-sync:status", move |_call| {
        let app = Arc::clone(&status);
        async move {
            app.ready().await;
            Ok(app.cloud_sync.status())
        }
    });
    let connect = Arc::clone(&app);
    registry.register("cloud-sync:connect", move |call| {
        let app = Arc::clone(&connect);
        async move {
            let server_url = codebot_cloud_sync::inputs::cloud_sync_connect(&call.params).map_err(failure)?;
            app.ready().await;
            app.cloud_sync.connect(&server_url).await.map_err(|error| failure(error.0))
        }
    });
    let cancel = Arc::clone(&app);
    registry.register("cloud-sync:cancel", move |_call| {
        let app = Arc::clone(&cancel);
        async move {
            app.ready().await;
            Ok(app.cloud_sync.cancel())
        }
    });
    registry.register("cloud-sync:disconnect", move |_call| {
        let app = Arc::clone(&app);
        async move {
            app.ready().await;
            app.cloud_sync.disconnect().await.map_err(|error| failure(error.0))
        }
    });
}
