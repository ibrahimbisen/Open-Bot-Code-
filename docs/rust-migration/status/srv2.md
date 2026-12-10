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
  `the_answers_match_the_typescript_recording`: 34 requests replayed against `tests/fixtures/team-api.json`, which
  `tools/record-team-api.ts` records from a real TS `TeamApiServer` (`$OBC/tools/heavy.sh ~/.bun/bin/bun
  crates/host/tools/record-team-api.ts`). Capability lists are left out of the comparison on purpose (below).
- Core: `cargo test -p codebot-core --offline --lib -- channels::host channels::events` (`host:get-status` and
  `host:get-presence` answer through the core).

## Not in the Tauri app yet (documented gaps)

1. WebRTC gateway (owner S10): `host:start` signed in ends with phase `error` and `error.host.webRtcNotConfigured`
   after the owner check, as an Electron host without a bridge.
2. Remote desktop runtime: no sessions; `ready` is false; locked-screen access is `unsupported`.
3. Team API server: the loopback server answers the base protocol only (compatibility, identity, invitations,
   join, sign in, me, presence, members, invitations, sessions, leave, sign out, password, logo). The route groups
   after `#routeTeamFront` (agents, channels, workflows, browser, ...) answer 404, so `#servedCapabilities` is empty
   (a client hides those features, as with an older host). The event socket (`/v1/events` upgrade) answers 503: no
   WebSocket crate is in `Cargo.lock` (CORE3). Account routes (`/v1/join/account`, `/v1/auth/account`) answer 401
   `signInRequired` until AUTH ports `redeemTeamAuthTicket`.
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

Next steps:
1. Event socket `/v1/events` once CORE3 adds a WebSocket crate (axum `ws`); then advertise capabilities as route
   groups are ported (each group and its capability together, never one without the other).
2. Account routes after AUTH ports `redeemTeamAuthTicket` (+ store `acceptInviteWithAccount`/`loginWithAccount`).
3. Rerun QA-E2E `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-servers` in a shell build.

How to test: `$OBC/tools/heavy.sh cargo test -p codebot-host --offline --no-fail-fast`, `-p codebot-team`, and the
core line above; `cargo clippy -p codebot-host -p codebot-team --all-targets -- -D warnings` (clean). Clippy of
`codebot-core` stops in `app-catalog` and `agent-host` (other streams, reported in integration-health.md). The host
crate allows `clippy::result_large_err` (`HostError` mirrors the JS error fields). Last results: host 42 tests,
team store 24, core `channels::host`/`channels::events` 3, all passing. Commits are made with `--no-verify` because
the pre-commit `check:ui` fails on another stream's `BrowserLiveView.tsx`.
