//! `hostBorrow` (`IPC_ENDPOINTS.hostBorrow`), owner SRV1-B. Electron: `src/main/ipc/host-borrow-handlers.ts`; the
//! service is `codebot_servers::host_borrow` (`host-borrow-service.ts`).
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::servers::app_servers;
use super::{Context, Group};
use codebot_bridge::server::Registry;
use codebot_servers::host_borrow::{HOST_BORROW_PREFERENCE_FILE, HostBorrowConfig, HostBorrowService, handlers};
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "hostBorrow",
    requests: &[
        "host-borrow:get-status",
        "host-borrow:set-pool",
        "host-borrow:remove-account",
        "host-borrow:get-overview",
        "host-borrow:set-settings",
        "host-borrow:stop-all",
    ],
    remote: &[
        "host-borrow:get-status",
        "host-borrow:set-pool",
        "host-borrow:remove-account",
        "host-borrow:get-overview",
        "host-borrow:set-settings",
        "host-borrow:stop-all",
    ],
    events: &[],
    register,
};

/// `TEARDOWN_ORDER.providerAccountsHost` ("The sharing rule of this computer").
const TEARDOWN_ORDER: f64 = 27.0;

/// The one sharing rule of the app ([`Context::shared`]).
struct SharingRule(Arc<HostBorrowService>);

/// The sharing rule of this computer (`hostBorrow` of `application-services.ts`): made, loaded and checked every 30
/// seconds at the first use, closed at the app's stop. The Team API routes and the agent service use this one.
pub fn service(context: &Context) -> Arc<HostBorrowService> {
    Arc::clone(&context.shared(|context| SharingRule(make(context))).0)
}

/// `powerMonitor.getSystemIdleTime()`: whole seconds; 0 when the system does not tell (as Electron).
fn idle_seconds() -> Option<f64> {
    Some(codebot_os::idle::idle_seconds().map_or(0.0, |seconds| seconds as f64))
}

fn make(context: &Context) -> Arc<HostBorrowService> {
    let borrow = HostBorrowService::new(HostBorrowConfig {
        path: context.user_data.join(HOST_BORROW_PREFERENCE_FILE),
        services: context.services.clone(),
        idle_seconds: Arc::new(idle_seconds),
        now: None,
    });
    // Electron does not start when the file cannot be read (`await runCauseEffect(hostBorrow.load())`); here the
    // other channels go on, and this rule keeps its defaults.
    if let Err(error) = borrow.load() {
        tracing::error!(error = %error, "the sharing rule of this computer could not be read");
    }
    let closing = Arc::clone(&borrow);
    context.on_shutdown(TEARDOWN_ORDER, "The sharing rule of this computer", move || async move { closing.close() });
    borrow
}

fn register(registry: &mut Registry, context: &Context) {
    let borrow = service(context);
    // Electron answers only after the server list is read (`remoteServers.load()` at the start).
    let servers = app_servers(context);
    for channel in GROUP.requests {
        let services = context.services.clone();
        let borrow = Arc::clone(&borrow);
        let servers = Arc::clone(&servers);
        registry.register(channel, move |call| {
            let services = services.clone();
            let borrow = Arc::clone(&borrow);
            let servers = Arc::clone(&servers);
            async move {
                servers.ready().await;
                handlers::answer(&services, &borrow, &call.method, &call.params).await
            }
        });
    }
}
