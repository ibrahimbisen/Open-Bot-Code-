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

## Not in the Tauri app yet (documented gaps)

1. WebRTC gateway (owner S10): `host:start` signed in ends with `error.host.webRtcNotConfigured` after the owner
   check, as an Electron host without a bridge.
2. Remote desktop runtime: no sessions; `ready` is false; locked-screen access is `unsupported`.
3. Team API server (owner p4-team): `LocalTeamApi` has no listener, so a local invite needs a published API
   (`error.host.publishBeforeInvite`).
4. Signal ingress (owner MSG3): `NoIngress`; `events:get-status` says `connected: false`, and no delivery arrives.
5. Workflow webhooks (owner WF-PORT): no port yet; a delivery to a workflow route is `gone`.
6. A damaged team file stops the Electron start; the Rust app logs it and keeps the host unconfigured.
7. A file write error of the team store gives `CODE: description` (the reference `errno/CODE` is the same; the TS
   text also names the system call and the temporary path).
8. `errorName` (a `TypeError` of an input check) is in `data.errorName`; the shell shows it once CORE3 reads it.

## Handoff (2026-12-10, work paused)

State: `host` (22 rows) and `events` (11 rows) are TAURI in the coverage table. `cargo check -p codebot-host -p
codebot-core --all-targets` was clean after the last checked edit. Nothing is committed.

Done:
- Host events: `crates/host/src/events/` (no feature gate now) and core `channels/events.rs` (local and remote).
  `HostApp::attach_events` gives the events to the shared host.
- `SharedHost` (`crates/host/src/app.rs`): the HEADLESS methods (`team_identity`, `configure_team`,
  `start_loopback_only`, `publish_local_server`, `unpublish_local_server`, `refresh_webhook_principal`,
  `reconnect_signal_ingress`) and the WF-B `rotate_workflow_secret`, plus `get_presence` and `set_typing`.
  `HostService::{start_loopback_only, publish_local_server, unpublish_local_server}` are in `service.rs`.
- Electron recordings: `tools/record-events.ts` writes `tests/fixtures/events.json` (28 cases), and
  `tools/record-host.ts` writes `tests/fixtures/host.json` (112 entries). `tests/events.rs` and `tests/host.rs`
  replay them.
- QA-E2E bug 1: the `servers:get-presence` deadlock in `ports.rs` `LocalTeamApi::presence` is fixed (one lock),
  but this fix is not compiled yet.

In progress:
- `crates/host/src/chat.rs` is the `TeamChatStore` port (direct messages over `db:channels.*`). It is NOT wired.
  To wire it:
  1. Add `icu_collator = "2.4"` to `crates/host/Cargo.toml`.
  2. Add `pub mod chat;` to `lib.rs`.
  3. Add a `chat: Option<Arc<TeamChatStore>>` port, made in `HostApp::new` from `MainChatDb(context.db)` (core
     `channels/host.rs` must pass the db).
  4. Add the `HostService` methods `list_direct_threads` (signed out or no team: `[]`), `read_direct_conversation`,
     `read_direct_conversation_page`, `send_direct_message`, `mark_direct_read` and `set_direct_typing`. Each one
     uses `#currentMemberId` (`error.host.teamAccessUnavailable`) and `#requireDirectRecipient` (HttpError 400/403/404
     becomes `HostError` with `status`).
  5. Publish `directMessage` and `directTyping` on `host_events()` for the owner only, and tell SRV1 to forward them
     like `forwardDirectMessage("local", ...)`.
  6. Implement the 6 `SharedHost` trait methods. This fixes QA-E2E bug 2 (`servers:list-direct-threads` answers
     "not ready").

Next steps, in order:
1. `cargo test -p codebot-host --offline --no-fail-fast`. The replay tests are new and not run yet. Fix the
   differences against the recordings (Rust or test setup), never the fixtures by hand. Rerun a recorder with
   `~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/host/tools/record-<host|events>.ts`.
2. Finish `chat.rs` (above).
3. Run clippy `-D warnings` for host and core, `biome check crates/host/tools`, and `e2e/run.sh` (QA-E2E rerun:
   `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-servers`).
4. `git add` only the new files: `crates/host/src/{chat.rs,events/}`, `crates/host/tests/`,
   `crates/host/tools/record-*.ts`, and this doc. Delete `crates/host/tools/probe.ts` (done).
5. Tell QA-E2E (agent `ae9a2477153a1d298`) and HEADLESS (`aaac635e2d0acc433`) when the fixes are in a shell build.

Open requests (integration-health.md, 04:50 SRV2):
- REV-BD: the `AgentService` routine record and agent webhook key methods.
- AUTH: `register_webhook_route` and `revoke_webhook_route`.
- MSG3: a `WebhookIngress` for the signal ingress.
- WF-PORT: the `WorkflowWebhooks` port.
- p4-team: the Team API server.
- S10: the WebRTC gateway.
- HEADLESS: the child's member list must come from `ParentApp::list_members`, which is not done in the host yet.
