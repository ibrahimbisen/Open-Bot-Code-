//! `host` (`IPC_ENDPOINTS.host`), owner SRV2. Electron: `src/main/ipc/team-handlers.ts` (the `host:` handlers) over
//! `src/main/host-service.ts`; the Rust host is `codebot_host` (`crates/host`).
//!
//! `register` opens the host of the data folder (`codebot_host::app::HostApp`: the team file, the host service, the
//! remote control policy file), installs it in the shared services (`context.services.install_host`), hangs it on the
//! account (the start and every account change, as Electron main does), sends every new status as `host:event`, and
//! stops it at the shutdown (`TEARDOWN_ORDER.host`, 90).
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group};
use codebot_bridge::server::{Call, Registry};
use codebot_host::app::HostApp;
use codebot_host::service::StatusListener;
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "host",
    requests: &[
        "host:get-status",
        "host:configure",
        "host:update-identity",
        "host:rotate-identity-key",
        "host:get-presence",
        "host:start",
        "host:stop",
        "host:recheck-screen-recording",
        "host:list-members",
        "host:create-invite",
        "host:list-invites",
        "host:revoke-invite",
        "host:update-member",
        "host:remove-member",
        "host:list-sessions",
        "host:revoke-session",
        "host:get-remote-control-policy",
        "host:set-remote-control-policy",
        "host:stop-remote-control",
        "host:get-locked-screen-access",
        "host:set-locked-screen-access",
    ],
    remote: &[],
    events: &["host:event"],
    register,
};

/// `TEARDOWN_ORDER.host` of `src/main/application-services.ts`.
const TEARDOWN_ORDER: f64 = 90.0;

/// The one host of the app (`context.shared`), for the `host` and `events` groups.
pub(super) struct AppHost(pub(super) Arc<HostApp>);

/// The host of the app, made at the first call: installed in the shared services, hung on the account, sending its
/// status as `host:event` to every app window (`forwardHostStatus`), and stopped at the shutdown.
pub(super) fn app_host(context: &Context) -> Arc<HostApp> {
    let shared = context.shared(|context| {
        let sender = context.clone();
        let on_status: StatusListener = Arc::new(move |status| sender.emit(codebot_host::rpc::EVENT, status.clone()));
        let app = HostApp::new(&context.user_data, context.services.clone(), Some(on_status));
        app.bind();
        let stopping = Arc::clone(&app);
        context.on_shutdown(TEARDOWN_ORDER, "host", move || async move { stopping.shutdown().await });
        AppHost(app)
    });
    Arc::clone(&shared.0)
}

fn register(registry: &mut Registry, context: &Context) {
    let app = app_host(context);
    for channel in GROUP.requests {
        let service = Arc::clone(&app.service);
        registry.register(channel, move |call: Call| {
            let service = Arc::clone(&service);
            async move {
                codebot_host::rpc::handle(&service, &call.method, &call.params).await.map_err(|error| error.to_rpc())
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requests_are_those_of_the_host_crate() {
        assert_eq!(GROUP.requests, codebot_host::rpc::REQUESTS);
        assert_eq!(GROUP.events, [codebot_host::rpc::EVENT]);
    }
}
