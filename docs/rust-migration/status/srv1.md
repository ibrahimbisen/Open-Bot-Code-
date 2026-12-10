# SRV1: `servers` in Rust

Owner: SRV1. Group: `servers` (30 requests and the events `servers:event`, `servers:presence`,
`servers:direct-message`, `servers:direct-typing`). `servers:invite` and `servers:take-pending-invite` are deep links
of the shell (SHELL-FEAT). `remoteDesktop` and `hostBorrow` are SRV1-B's.

## Where the code is

| Part | Electron | Rust (`crates/servers/src`) |
| --- | --- | --- |
| Manager | `remote-server-manager.ts` | `manager.rs` (`RemoteServerManager`) |
| Server list file | `remote-server-store.ts` | `store.rs` |
| Connection states | `remote-server-connections.ts`, `remote-server-connection-status.ts` | `connections.rs`, `status.rs` |
| HTTP client of a host | `remote-server-client.ts`, `remote-server-http.ts` | `client.rs`, `http.rs` |
| Event socket | `remote-server-event-stream.ts` | `events.rs` |
| Agent event refresh | `remote-server-event-refresh.ts` | `refresh.rs` |
| Agent notification levels | `agent-notification-level-store.ts` | `levels.rs` |
| Attachment caches | `remote-attachment-cache.ts` | `attachments.rs` |
| File, transfer and picture helpers | the manager's `upload*`, `download*`, `stage*`, `*InstanceTransfer*` | `files.rs` |
| Saved remote pictures | `remote-picture-cache.ts` | `pictures.rs` |
| Channels | `ipc/team-handlers.ts` (`servers`), `ipc/server-inputs.ts` | `rpc.rs`, `inputs.rs`; core `channels/servers.rs` |
| Shared service | the manager's `Pick`s in other groups | `service.rs` (`impl RemoteServers`) |

## Wiring (core `channels/servers.rs`)

- One manager (`app_servers`, `context.shared`). It reads the server list, and the channels wait for that read. Then
  it is installed with `install_servers` and stopped at the shutdown (order 60).
- `servers:event`: the manager's `changed` and each host `changed` (`forwardServers`, `forwardHostStatus`). These
  go through one ordered queue, and the local entry is `withLocalHostSummary`.
- `servers:presence` goes to the app windows. `servers:direct-*` go to the main window, from the manager hub and
  from `host_events()`.
- Focus uses `shell_events()` `mainWindowFocus` (Electron uses any app window).

## Tests

Run from `$OBC/repo` after `. $OBC/tools/env.sh`:

- `$OBC/tools/heavy.sh cargo test -p codebot-servers --offline`: the units of each module (47), and three replays:
  - `tests/servers_parity.rs` replays `tests/fixtures/servers.json`, which `tests/ts/record-srv1.ts` records from the
    Electron handlers and manager against a fake host with a signing identity. It checks results, errors with
    references, host requests and headers, `changed` events, local host calls and the server list file.
  - `tests/servers_files_parity.rs` replays `tests/fixtures/servers_files.json` (`tests/ts/record-srv1-files.ts`,
    the TS manager called as its callers call it) through the Rust `RemoteServers` impl. It covers the attachment
    caches (upload kept, cached, forgotten, stopped download, previews), shared and workspace files, agent import
    (whole and in parts), instance transfers, the picture downloads with their saved files, and
    `setAgentNotificationLevel` (remote, and local with the level store). Request bodies that are not JSON are
    compared by size and SHA-256.
  - `tests/host_borrow_parity.rs`, `tests/remote_desktop_parity.rs` (SRV1-B).
- To record again: `TZ=UTC $OBC/tools/heavy.sh bun --preload ./crates/servers/tests/ts/srv1b-electron-stub.ts
  crates/servers/tests/ts/record-srv1.ts` (or `record-srv1-files.ts`).
- Core: `channels::servers::tests::list_and_presence_answer_through_the_core` calls `servers:list`,
  `servers:get-presence` and `servers:list-direct-threads` through the registered core (10 s limit each).

## Gaps (documented)

1. There is no WebRTC transport. A `webrtc-v2` server fails with `error.remote.webRtcUnavailable`, and
   `servers:set-hidden` is refused. Joins and previews go over HTTP, and the account's host directory is not
   synchronized (no hidden flags, no key change times, no member limit of the local host).
2. Missing shell hooks (asked of CORE3): `wake` on system resume, `setChatWindowServers`, and
   `refreshRuntimeSnapshots` on the main window's load. The sockets start when the list is read, not after the
   renderer loads.
3. The computer activity report (`computer-activity-v1`) is not sent. It needs the idle seconds of the OS and the
   notification preference.
4. The upload progress of `upload_attachment` (`requestId`) and `send_instance_transfer_part` (`on_progress`) is not
   reported: Electron reports it only on WebRTC. For the same reason `has_active_transfers` is always false.
5. The agent refresh uses the host's answers as the team HTTP codec decodes them. It does not repeat the extra
   checks of the TypeScript payload decoders (`decodeAgentSummaries`, `decodeQueueSnapshot`).

## Handoff (2026-12-10, new session on the new Mac)

Done (commits `d145e9a37`, `020314b98`, `590ae791e`):
- The crate compiles on this Mac (shown by the test runs and clippy `--all-targets -D warnings`, clean for
  codebot-servers and codebot-app-services). `servers_parity` passes against the new recording (the old `joined #29`
  timing differences are gone), and the app-services `refreshServers` doc test passes.
- New parity replay `servers_files_parity` (see Tests). It passed against Electron on its first run, so the
  attachment cache, file and transfer helpers and `set_agent_notification_level` match. One difference was fixed
  first: a stopped download carries the reference `error/AttachmentDownloadStopped`, as Electron's
  `errorReference` gives it (before: none).
- New: `download_attachment_preview` (manager and `RemoteServers`), used by SHELL-FEAT's `codebot-remote-attachment`.
- New: `pictures.rs` (`RemotePictureCache`), `download_agent_avatar`, `download_channel_image`,
  `download_server_logo`, `forget_saved_pictures`, and `has_active_transfers` (always false). SHELL-FEAT asked for
  these on 04:35. `forget_saved_pictures` is a new trait method with a no-op default. Electron calls it at sign-out
  (`index.ts`), and that wiring is the account owner's.
- Core test `list_and_presence_answer_through_the_core` (`crates/core/src/channels/servers.rs`), not run yet. The
  core did not build in two tries: first `channels/computer_use.rs:361` (E0053), then `agent-host` `analytics.rs:238`
  and `workflow-app` `workflows/engine.rs`, `db.rs`. None of these files are SRV1's.
- `get-presence`: checked by reading the source only. The double lock in `crates/host/src/ports.rs` is gone (SRV2's
  fix, one guard now). The core test above checks it through the core once the core compiles.
- Coverage: `ipc-coverage.ts --write` regenerated `tauri-ipc.md` (only RT-WIRE3's `agent:session-settings:*` rows
  changed), and `--check` exits 0. All 30 `servers` requests are TAURI.
- "Connecting… Reconnecting to Local" in the app: QA-E2E's entry says the app stops at `agent:list-models`
  (RT-WIRE3), not at `servers:list`.
- Not compared yet: the hub `agent` event `agent-notification-levels-changed` that a local level change sends
  (only `changed` is compared).

Next, in order:
1. When the core compiles, run `$OBC/tools/heavy.sh cargo test -p codebot-core --offline --lib channels::servers`.
2. QA-E2E: `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-servers`, with its data in
   `$OBC/data/srv1/`, to see `servers:list` and `get-presence` answer in the app.
3. Gap 1 (WebRTC) stays open. Remote desktop stays off by decision (`CODEBOT_RUST_REMOTE`).

Open requests to others:
- SRV2: the six direct-message `HostService` methods in `crates/host/src/app.rs` are still not implemented
  (`servers:list-direct-threads` answers not-ready; Electron: `[]`).
- The AgentService owner: `crates/app-services/src/agents.rs` (an uncommitted edit) fails
  `the_methods_are_methods_of_the_typescript_agent_service`: `initializeAgent is not in agent-service.ts`.
- The account / sign-out owner (AUTH-B, CORE3): call `services.servers().forget_saved_pictures()` at sign-out, as
  Electron's `index.ts` does.
- CORE3: the shell hooks of the earlier list (`appFocus`, `systemResume`, `mainRendererLoaded`,
  `chatWindowServers`).
