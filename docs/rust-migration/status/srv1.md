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

- `cargo test -p codebot-servers --offline`: the units of each module, and `tests/servers_parity.rs`. That test
  replays `tests/fixtures/servers.json`, which `tests/ts/record-srv1.ts` records from the Electron handlers and
  manager against a fake host with a signing identity. The test checks results, errors with references, host
  requests and headers, `changed` events, local host calls and the server list file.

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
   reported: Electron reports it only on WebRTC.
5. The agent refresh uses the host's answers as the team HTTP codec decodes them. It does not repeat the extra
   checks of the TypeScript payload decoders (`decodeAgentSummaries`, `decodeQueueSnapshot`).

## Handoff (2026-12-10 03:10, paused by the manager)

Done:
- `servers` channels in core `channels/servers.rs` (30 requests, 7 remote, 4 events); manager, event socket, agent
  refresh, `RemoteServers` impl (`service.rs`).
- New, wired, not yet tested by cargo: `src/attachments.rs` (`RemoteAttachmentCache` port, 4 unit tests),
  `src/files.rs` (`client_fetch`, `throwRemoteResponseError`, upload/download/import/transfer helpers, preview
  decoders, 3 unit tests), `http::fetch_file` + `BodyRead`, `store::io_failure_at`, texts
  `error.attachment.previewTooLarge` and `error.import.exportChanged`, dependency `codebot-account` (V8 JSON
  errors). `manager.rs`: field `files`, `set_agent_notification_level` (asked by AGENT-STORE). `service.rs`: the
  trait's attachment, transfer and `set_agent_notification_level` methods.
- Parity test `tests/servers_parity.rs` + fixture `tests/fixtures/servers.json` (recorder `tests/ts/record-srv1.ts`;
  socket delay 100 ms, settle 160 ms). Last replay before the delay change: 2 timing differences in `joined #29`
  (login); the fixture has been recorded again with the delay since, and the replay has not run since.

Next, in order:
1. `~/Developer/heavy-lock.sh cargo check -p codebot-servers --offline --all-targets` (the last check was running at
   the pause); fix anything in `files.rs` / `attachments.rs`.
2. `cargo test -p codebot-servers --offline` (units + `servers_parity`); clippy `-D warnings` on the crate.
3. `cargo test -p codebot-app-services --offline` (I rewrapped the `requestDirectoryRefresh` doc line that broke
   `the_methods_are_methods_of_the_typescript_manager`); `cargo test -p codebot-core --offline -- channels` when the
   core compiles.
4. `bun crates/tauri-shell/tools/ipc-coverage.ts --write` to flip the `servers` rows to TAURI; tsc, vitest and biome
   where touched; `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-servers` (QA-E2E).
5. Tell the attachments, instance-transfer and agent-import owners: attachment value `{ bytes: <base64>, name,
   mimeType }`; a stopped download fails with `files::ATTACHMENT_DOWNLOAD_STOPPED` and no reference; hub events
   `attachmentDownload` `[progress]`.

Open requests to others:
- SRV2 (integration-health, Open problems 03:04): deadlock in `crates/host/src/ports.rs` `LocalTeamApi::presence`
  (`servers:get-presence` never answers), and the six direct-message `HostService` methods are not implemented
  (`servers:list-direct-threads` answers not-ready). QA-E2E forwarded both to SRV2.
- CORE3 (integration-health, 04:30 SRV1 items 1 to 7): shell hooks `appFocus`, `systemResume`, `mainRendererLoaded`,
  `chatWindowServers`; hub events for other owners.
