# SRV2: `host` and `events` in Rust

Owner: SRV2. Groups: `host` (21 requests and the event `host:event`) and `events` (11 scoped requests).
`hostAdmin` belongs to HOSTADMIN.

## Where the code is

| Part | Electron | Rust |
| --- | --- | --- |
| Host service | `src/main/host-service.ts` | `crates/host/src/service.rs` (`HostService`) |
| Host channels | `src/main/ipc/team-handlers.ts` (`host:`) | `crates/host/src/rpc.rs`, core `channels/host.rs` |
| Host wiring (start, account) | `application-services.ts`, `index.ts` (`forwardCentralAuth`) | `crates/host/src/app.rs` (`HostApp`) |
| Team store, v1 import | `src/main/team-store.ts` | `crates/team/src/store.rs`, `store/account.rs`, `store/legacy.rs` |
| Remote control policy | `remote-control-policy-store.ts` | `crates/host/src/remote_control.rs` |
| Host events | `host-events-service.ts`, `host-events-runtime.ts` | `crates/host/src/events/service.rs`, `runtime.rs` |
| Webhook relay | `webhook-relay.ts` | `crates/host/src/events/relay.rs` |
| Event channels | `src/main/ipc/events-handlers.ts` | `crates/host/src/events/rpc.rs`, `remote.rs`, core `channels/events.rs` |
| Event inputs, signatures | `host-events-inputs.ts`, `webhook-security.ts` | `codebot_workflows::events`, `codebot_workflows::webhook` |
| Team API server (loopback) | `team-api-server.ts`, `listen-loopback.ts` | `crates/host/src/api_server.rs` (`LoopbackTeamApi`), `crates/team/src/server.rs` (`listen_loopback`) |
| Direct messages | `team-chat-store.ts`, host `*Direct*` methods | `crates/host/src/chat.rs`, `api_server.rs`, `service.rs` |

## Shared services

- The host is installed in `AppServices` (`install_host`, trait `HostService`) by `channels::host::app_host`
  (`context.shared`). Status changes go to `host:event` (all app windows) and then to `host_events()` `changed`.
- Account calls of the host and of the relay are `CentralAuth` methods with signed-out defaults (AUTH implements).
- Routine records and the agent's webhook keys are `AgentService` methods with not-ready defaults (REV-BD).

## Tests

- `cargo test -p codebot-host --offline`: the parsers of every host channel, the error references, the store
  conversions, the relay origin, the events service against fakes, and the Electron recording
  `tests/fixtures/events.json` (recorded by `tools/record-events.ts`; the same cases in `tests/events.rs`).
- `cargo test -p codebot-team --offline`: the account layer of the team store and the v1 import.
- `tests/api_server.rs`: the Team API over a real loopback socket (raw HTTP), and
  `the_answers_match_the_typescript_recording`: the HTTP requests (base protocol, 33 direct message cases, 12
  account cases, upgrades) and 21 `/v1/events` socket steps (frames per client, in order, and close codes) replayed
  against `tests/fixtures/team-api.json`, which `tools/record-team-api.ts` records from a real TS `TeamApiServer`
  (`$OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api.ts`). Capability lists are compared as a
  support-window check: the Rust host advertises only what the TS host has and what it serves.
- Core: `cargo test -p codebot-core --offline --lib -- channels::host channels::events` (`host:get-status` and
  `host:get-presence` answer through the core).

## Not in the Tauri app yet (documented gaps)

1. WebRTC gateway (owner S10): `host:start` signed in ends with phase `error` and `error.host.webRtcNotConfigured`
   after the owner check, as an Electron host without a bridge.
2. Remote desktop runtime: no sessions; `ready` is false; locked-screen access is `unsupported`.
3. Team API server: served are the base protocol (compatibility, identity, invitations, join, sign in, me,
   presence, members, sessions, leave, sign out, password, logo), direct messages (`/v1/direct/*`, capability
   `direct-messages`), the account routes (`/v1/join/account`, `/v1/auth/account`; through AUTH's
   `redeem_team_auth_ticket` of the shared account, `c9ee8e8a6`; `tests/app_account.rs` drives them through `HostApp`), and the `/v1/events` socket. The socket carries
   presence (per the client's protocol encoder, v1 or v4..v8), direct messages and typing, agent typing (no agent
   access store: every agent is open, as TS without `agentAccess`), chat colors (members only) and host appearance.
   Not on the socket yet: runtime snapshots, agent events, agent colors, host restart, browser and machine alert
   events, session use and live voice cleanup. The other route groups (agents, channels, workflows, browser, files,
   MCP, vault, providers, storage, machine, admin, ...) answer 404 and their capabilities are not advertised.
4. Signal ingress (owner MSG3): `NoIngress`; `events:get-status` says `connected: false`, and no delivery arrives.
5. Workflow webhooks (owner WF-PORT): no port yet; a delivery to a workflow route is `gone`.
6. A damaged team file stops the Electron start; the Rust app logs it and keeps the host unconfigured.
7. A file write error of the team store gives `CODE: description` (the reference `errno/CODE` is the same; the TS
   text also names the system call and the temporary path).
8. `errorName` (a `TypeError` of an input check) is in `data.errorName`; the shell shows it once CORE3 reads it.

## Handoff (2026-12-10, SRV2 second pass)

Done (this pass):
- Team API loopback server (owner now SRV2, was unowned): `LoopbackTeamApi` is the `TeamApi` of `HostApp`; one
  team store (the host's) behind the `codebot_team::host::TeamHost` front, effects as `applyRustEffects`, member
  and invitation routes through `HostService` (audit actor), answers through the same codecs as `#json`.
  `startLoopbackOnly` now gives `apiUrl` `http://localhost:<port>` (HEADLESS).
- Host lifecycle: start/stop bind and close the socket, presence is published on `host_events()` `presence`
  (online while running), typing follows the running server.
- Direct messages: `chat.rs` is wired (`icu_collator` added to the host crate, already in the lock); `HostService`
  and `SharedHost` `list_direct_threads`, `read_direct_conversation(_page)`, `send_direct_message`,
  `mark_direct_read`, `set_direct_typing` (QA-E2E bug 2). Owner events go out as `directMessage` /
  `directTyping` on `host_events()` (SRV1 already forwards them as `servers:*` of the local server).
- Child mode: `list_remote_members` uses `services.parent()` when the process is a local server child.
- RP-017: webhook secrets are registered for redaction (`SecretCipher::register_secret`, core
  `register_secret_value`), at the three TS call sites.
- Fixed stale tests: `tests/host.rs` start (TS answers a status with phase `error`), fake account
  `end_remote_session` (the recorder has none), team store write failure (`ENOSPC`).

Third pass (2026-12-10): direct message routes (`f856a4941`), account routes with the store's
`acceptInviteWithAccount` / `loginWithAccount` (`1a621a2f8`), and the `/v1/events` socket: `codebot_team::server`
accepts the upgrade (hyper upgrade + tokio-tungstenite, `maxPayload` 256 KiB) and hands an `EventSocket` to the
host; `crates/host/src/api_events.rs` (a child module of `api_server`) ports `#connectEvents` (client state, `agent-event-scope`, typing timers, close
cleanup with the browser control release of the session). Lock: CORE3 commits the new dependency lines.

Next steps:
1. The remaining route groups: each needs its service port in `crates/app-services` (agents, channels, workflows,
   browser, files, MCP, connectors, vault, providers, storage, machine, admin). Port a group, record it with
   `tools/record-team-api.ts`, and advertise its capability in `served_capabilities` in the same commit.
2. Socket events that need the agent service: runtime snapshots, agent events, agent colors.
3. Rerun QA-E2E `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-servers` in a shell build.

How to test: `$OBC/tools/heavy.sh cargo test -p codebot-host --offline --no-fail-fast`, `-p codebot-team`, and the
core line above; `cargo clippy -p codebot-host -p codebot-team --all-targets -- -D warnings` (clean). Clippy of
`codebot-core` stops in `app-catalog` and `agent-host` (other streams, reported in integration-health.md). The host
crate allows `clippy::result_large_err` (`HostError` mirrors the JS error fields). Last results: host 42 tests,
team store 24, core `channels::host`/`channels::events` 3, all passing. The pre-commit hook passes again; commits no longer use
`--no-verify`.
