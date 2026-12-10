//! REVIEW-PORT checks of the server routing of the TAURI rows. The bugs are in
//! `docs/rust-migration/status/review-port.md`.
use codebot_core::channels::routes_remote;

/// The TAURI rows whose Electron handler has a `remote` branch (`scopedHandler` / `scopedQueryHandler` that calls
/// `remoteServers.request(serverId, ...)` for another server): `agent-admin-handlers.ts`,
/// `agent-instructions-handlers.ts`, `reply-handlers.ts`.
const TAURI_ROWS_WITH_A_REMOTE_BRANCH: &[&str] = &[
    "agent:admin:get-host-settings",
    "agent:admin:update-host-settings",
    "agent:admin:get-backup-models",
    "agent:admin:update-backup-models",
    "agent:admin:get-new-chat",
    "agent:admin:update-new-chat",
    "agent:admin:get-plan-card",
    "agent:admin:update-plan-card",
    "agent:admin:get-builtin-memory",
    "agent:admin:update-builtin-memory",
    "agent:admin:get-fast-mode",
    "agent:admin:update-fast-mode",
    "agent:admin:get-agent-defaults",
    "agent:admin:update-agent-defaults",
    "agent:admin:set-agent-default-choice",
    "agent:admin:get-browser-computer-sharing",
    "agent:admin:set-browser-computer-sharing",
    "agent:admin:get-settings",
    "agent:admin:update-settings",
    "agent:instructions:read",
    "agent:instructions:save",
    "replies:get-rule",
    "replies:set-rule",
    "replies:get-working-style",
    "replies:set-working-style",
    "replies:read-turn-steps",
];

/// RP-013: the core now registers the `servers` group (the remote server manager, `context.services.install_servers`),
/// so the user's joined servers are listed and can be selected. For a remote server, Electron sends these channels to
/// the host (`remoteServers.request`). In Tauri, their groups have `remote: &[]`. So the shell refuses them with
/// "Remote server not found." (`contract::require_local_server`), and the agent settings, instructions and reply rules
/// of every agent on a joined server do not open. ("Limits of the TAURI rows" in `tauri-ipc.md` says that the shell
/// has no server client yet. That is no longer true.)
#[test]
#[ignore = "RP-013"]
fn rp013_flipped_channels_with_a_remote_branch_route_other_servers() {
    let refused: Vec<&str> = TAURI_ROWS_WITH_A_REMOTE_BRANCH.iter().copied().filter(|channel| !routes_remote(channel)).collect();
    assert!(refused.is_empty(), "the shell refuses another server for {} TAURI rows: {refused:?}", refused.len());
}
