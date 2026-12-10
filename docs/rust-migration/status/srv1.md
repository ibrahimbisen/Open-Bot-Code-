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
4. The attachment and transfer helpers of `RemoteServers` keep their defaults. These are `download_attachment`,
   `upload_attachment`, shared and workspace files, agent import staging and instance transfers.
5. The agent refresh uses the host's answers as the team HTTP codec decodes them. It does not repeat the extra
   checks of the TypeScript payload decoders (`decodeAgentSummaries`, `decodeQueueSnapshot`).
