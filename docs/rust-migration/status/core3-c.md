# CORE3-C: M2 service lifecycle (Tauri app)

Owner: CORE3-C. Module: `crates/core/src/lifecycle/` (`mod.rs`, `host_retry.rs`, `local_servers.rs`, `tests.rs`).
Spec: `src/main/application-services.ts` (start order, `TEARDOWN_ORDER`), `src/main/index.ts`, `src/main/host-start-retry.ts`.

## What it does

`lifecycle::start(&context)` runs once per core, right after the channel groups are registered. It adds the stops to the
core's `channels::Teardown` (by `TEARDOWN_ORDER`; the shell's quit runs them through `Core::shutdown`), then runs the
start list one step after the other. A step that fails or panics is logged and the next one still runs.

| Service | Start | Stop | Flag |
| --- | --- | --- | --- |
| Messaging loop, WhatsApp runtime | `messaging` group `register` (MSG3) | 85, 85.5, 86 (MSG3) | app mode |
| Machine alert check | not started (Electron stopped it in 436338c2a) | 21 (here) | `MACHINE_RESOURCES_SHOWN = false` |
| Servers on this computer | `load`, `initialize`, `accountChanged` (port `LocalServerLife`, WS installs) | 57 (here) | not in a local server child |
| Routine scheduler | not started: nobody answers `workflows:scheduler.enqueue` yet | `Background::shutdown` | `ROUTINE_SCHEDULER_CONSUMER = false` |
| Team host launch retry | `HostStartRetry` (5 s, 10 s ... 10 min) on `AppServices` | 14.5 (here); host 90 (SRV2) | not in a local server child |
| Team host launch publish, account changes | `HostApp::bind` (SRV2) | 90 (SRV2) | app mode |
| Velm | `velm:*` | shell quit steps (7) | `CODEBOT_VELM=1` |

## Tests

`crates/core/src/lifecycle/tests.rs`: start order, a failing or panicking step does not block the others, the retry
delays and reset, a tick while one runs, timer start/stop (stop waits for a running start), the app host gate
(`shouldAutoStartHost` + signed in), the whole core (start once, quit runs the stops in order), a local server child.

## Open

- CORE3: `pub mod lifecycle;` and `lifecycle::start(&context);` in `lib.rs` (asked 2026-12-10 10:40). The module does not
  compile or run until then.
- WF-B / REV-BD: the consumer of the scheduler's enqueue event; then `ROUTINE_SCHEDULER_CONSUMER` goes on.
- WS: `LocalServers` in Rust, installed with `lifecycle::local_servers::install_local_servers`.
- AUTH: `CentralAuth::retry()` for the retry's `auth_api_unavailable` case.
- SRV2: Electron's `publishOnLaunch` skips the local server child; `HostApp::startup` does not.
