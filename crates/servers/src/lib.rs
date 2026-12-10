//! The app channels of the groups `servers`, `remoteDesktop` and `hostBorrow` for an app without a TypeScript main
//! process (the Tauri shell).
//!
//! - [`manager::RemoteServerManager`] is `remote-server-manager.ts`: the list of joined servers
//!   (`codebot-remote-servers-v1.json`, [`store`]), their connection states ([`connections`], [`status`]), the HTTP
//!   client of a host ([`http`], [`client`]), the event socket of each host ([`events`]), presence ([`presence`]) and
//!   the team directory ([`team`]). Every scoped call of another group to a joined server goes through
//!   [`manager::RemoteServers::request`].
//! - [`desktop::RemoteDesktopManager`] is `remote-desktop-manager.ts`.
//! - [`borrow::HostBorrowService`] is `host-borrow-service.ts`.
//! - [`rpc::register`] answers the renderer channels ([`RENDERER_METHODS`]) with the payloads, results, errors and
//!   events of `team-handlers.ts` and `host-borrow-handlers.ts`.
//!
//! The parts that other streams own come in through the traits of [`ports`]: the local host (`HostService`), the
//! central account (`CentralAuthManager`), the WebRTC transport, the local servers of this computer, the agent
//! service and the app's notification levels. Each has a default that answers as Electron does without that part.

pub mod connections;
pub mod decode;
pub mod error;
pub mod http;
pub mod invite;
pub mod js;
pub mod levels;
pub mod ports;
pub mod status;
pub mod store;
pub mod texts;
pub mod urls;

/// `LOCAL_SERVER_ID`.
pub const LOCAL_SERVER_ID: &str = "local";

/// `REMOTE_SERVERS_FILE` (application-services.ts).
pub const REMOTE_SERVERS_FILE: &str = "codebot-remote-servers-v1.json";

/// The renderer channels this crate answers (the request channels of the groups `servers`, `remoteDesktop` and
/// `hostBorrow`).
pub const RENDERER_METHODS: &[&str] = &[
    "servers:list",
    "servers:select",
    "servers:reorder",
    "servers:set-muted",
    "servers:set-hidden",
    "servers:set-notification-level",
    "servers:join",
    "servers:preview-invite",
    "servers:take-pending-invite",
    "servers:login",
    "servers:retry-connection",
    "servers:remove",
    "servers:get-presence",
    "servers:get-presence-for",
    "servers:refresh-identity",
    "servers:list-members",
    "servers:update-member",
    "servers:remove-member",
    "servers:list-invites",
    "servers:revoke-invite",
    "servers:create-invite",
    "servers:get-owner-transfer",
    "servers:start-owner-transfer",
    "servers:cancel-owner-transfer",
    "servers:set-typing",
    "servers:list-direct-threads",
    "servers:read-direct-conversation",
    "servers:read-direct-conversation-page",
    "servers:send-direct-message",
    "servers:mark-direct-read",
    "servers:set-direct-typing",
    "remote-desktop:check-setup",
    "remote-desktop:open-setup",
    "remote-desktop:test",
    "remote-desktop:list",
    "remote-desktop:connect",
    "remote-desktop:select-display",
    "remote-desktop:disconnect",
    "host-borrow:get-status",
    "host-borrow:set-pool",
    "host-borrow:remove-account",
    "host-borrow:get-overview",
    "host-borrow:set-settings",
    "host-borrow:stop-all",
];

/// The renderer events this crate sends (`renderer-forwarders.ts`).
pub const RENDERER_EVENTS: &[&str] = &[
    "servers:event",
    "servers:presence",
    "servers:direct-message",
    "servers:direct-typing",
    "remote-desktop:event",
];

/// The scoped channels (`{ serverId, payload }`) that answer for other servers themselves: the shell must not refuse
/// a `serverId` other than `local` for them (`require_local_server`).
pub const REMOTE_ROUTED: &[&str] = &[
    "servers:update-member",
    "servers:remove-member",
    "servers:revoke-invite",
    "servers:create-invite",
    "servers:get-owner-transfer",
    "servers:start-owner-transfer",
    "servers:cancel-owner-transfer",
    "host-borrow:get-status",
    "host-borrow:set-pool",
    "host-borrow:remove-account",
    "host-borrow:get-overview",
    "host-borrow:set-settings",
    "host-borrow:stop-all",
];
