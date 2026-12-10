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
