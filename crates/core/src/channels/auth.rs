//! `auth` (`IPC_ENDPOINTS.auth`), owner AUTH. Electron: `src/main/ipc/account-handlers.ts`, and the account of
//! `src/main/application-services.ts` (`createCentralAuthManager`, `centralAuth.initialize()` at the start) and of
//! `src/main/index.ts` (`forwardCentralAuth`, `forwardOwnerTransfersChanged`).
//!
//! The account is `codebot_account::Account`: it answers the `auth:*` channels, sends `auth:event` and
//! `auth:owner-transfers-changed` to the app windows, and is the shared `CentralAuth` of the other groups
//! (`context.services.account()`; its state changes are `changed` events on `context.services.account_events()`).
//!
//! How to add a channel: `docs/rust-migration/status/tauri-ipc.md`, "How to add a channel".
use super::{Context, Group, MAC_SECURE_STORAGE_UNAVAILABLE};
use codebot_account::cipher::AppSessionCipher;
use codebot_account::ports::{ServicesBrowser, ServicesHost};
use codebot_account::profile_refresh::PROFILE_REFRESH_TEARDOWN_ORDER;
use codebot_account::rpc::AUTH_EVENT;
use codebot_account::{Account, AccountConfig};
use codebot_app_services::MAIN_WINDOW_FOCUS;
use codebot_bridge::server::Registry;
use serde_json::{Value, json};
use std::sync::Arc;

pub const GROUP: Group = Group {
    name: "auth",
    requests: &[
        "auth:get-state",
        "auth:retry",
        "auth:sign-in",
        "auth:cancel-sign-in",
        "auth:get-service-settings",
        "auth:set-service-url",
        "auth:update-name",
        "auth:update-avatar",
        "auth:update-chat-color",
        "auth:create-mobile-connect",
        "auth:cancel-mobile-connect",
        "auth:get-mobile-connect-link",
        "auth:create-mobile-connect-link",
        "auth:revoke-mobile-connect-link",
        "auth:list-mobile-connected-devices",
        "auth:list-account-sessions",
        "auth:revoke-account-session",
        "auth:revoke-mobile-connected-device",
        "auth:logout",
        "auth:company-sign-in:get",
        "auth:company-sign-in:test",
        "auth:company-sign-in:cancel-test",
        "auth:company-sign-in:set-enabled",
        "auth:company-sign-in:remove",
        "auth:company-sign-in:create-scim-token",
        "auth:company-sign-in:revoke-scim-token",
        "auth:list-owner-transfers",
        "auth:accept-owner-transfer",
        "auth:decline-owner-transfer",
    ],
    remote: &[],
    events: &["auth:event", "auth:owner-transfers-changed"],
    register,
};

/// `TEARDOWN_ORDER.centralAuth` of `src/main/application-services.ts`.
const TEARDOWN_ORDER: f64 = 115.0;

/// Electron's `forwardCentralAuth(state)`: the account change goes to the other services first (SRV2 and SRV1 hang the
/// host and remote server effects on `account_events()` "changed"), then `auth:event` to the app windows (the chat
/// windows and the main window); `forwardOwnerTransfersChanged()` goes to the main window only. The profile is read
/// again every 15 minutes while the main window has the focus (the shell's `mainWindowFocus`).
fn register(registry: &mut Registry, context: &Context) {
    let mut config = AccountConfig::from_env(context.user_data.clone(), context.packaged);
    config.cipher = Some(Arc::new(AppSessionCipher::from_cipher(context.cipher(MAC_SECURE_STORAGE_UNAVAILABLE))));
    let account = Account::new(config);
    let windows = context.clone();
    account.set_emitter(Arc::new(move |event: &str, payload: Value| {
        if event == AUTH_EVENT {
            windows.services.account_events().publish("changed", &json!([payload]));
            windows.emit(event, payload);
        } else {
            windows.emit_to_main_window(event, payload);
        }
    }));
    account.set_host(Arc::new(ServicesHost(context.services.clone())));
    account.set_opener(Arc::new(ServicesBrowser(context.services.clone())));
    let servers = context.services.clone();
    account.set_refresh_servers(Arc::new(move || {
        let servers = servers.clone();
        tokio::spawn(async move { servers.servers().request_directory_refresh().await });
    }));
    let transfers = Arc::clone(&account);
    context
        .services
        .server_events()
        .subscribe(move |name, _| {
            if name == "directoryInvalidated" {
                transfers.owner_transfers_changed();
            }
        })
        .keep();
    let focus = account.profile_refresh().clone();
    context
        .services
        .shell_events()
        .subscribe(move |name, args| {
            if name == MAIN_WINDOW_FOCUS {
                focus.main_window_focus(args.get(0).and_then(Value::as_bool).unwrap_or(false));
            }
        })
        .keep();
    context.services.install_account(Arc::new(account.central_auth().clone()));
    codebot_account::register(registry, &account);
    account.start();
    let refresh = account.profile_refresh().clone();
    context.on_shutdown(PROFILE_REFRESH_TEARDOWN_ORDER, "account profile refresh", move || async move { refresh.stop() });
    context.on_shutdown(TEARDOWN_ORDER, "the account runtime", move || async move { account.stop().await });
}
