# Runtime pattern for Rust crates (decision D7)

This is how every CodeBot Rust crate uses tokio. It replaces the Effect scopes and layers of the TypeScript code.
Reference code: `crates/bridge/src/runtime.rs` and `crates/bridge/src/server.rs`.

## The three rules

1. **Own every task.** No bare `tokio::spawn` that nobody joins. Long-lived services go in a `Supervisor`.
   A group of short tasks goes in a `JoinSet` that the owner drains. Each task takes a `CancellationToken`.
2. **Stop in reverse order.** `Supervisor::shutdown(grace)` stops services in the reverse order of start,
   one at a time (like an Effect scope closing). Each stop has a time limit. A service that does not stop is aborted.
3. **Never hang the exit.** After the main loop ends, arm `arm_watchdog(deadline, code)`. It is a plain OS thread, so a
   stuck runtime or a blocked stdin read cannot block it. End `main` with `std::process::exit`.

## Shutdown order (codebot-core)

1. Stop reading input: the client sent `shutdown`, stdin closed, or a stop signal came (`StopSignals`: SIGTERM, SIGINT,
   SIGHUP; on Windows Ctrl+C, Ctrl+Break, console close, log off, system shutdown). A signal cancels the root token
   (`stop_on_signal`); the signals are caught before `$/ready` is sent.
2. Cancel running requests (they answer `CANCELLED`).
3. Wait for request tasks, with a time limit. Abort the rest.
4. Close the output queue, write the messages that are in it and flush (time limit). A service can keep the
   `EventSink` of a call (the runtime link, messaging, WhatsApp), so the writer does not wait for every sender to go:
   from now on `EventSink::emit` returns false. Test: `crates/bridge/tests/server.rs`
   `shutdown_does_not_wait_for_a_kept_event_sink`.
5. Arm the watchdog (8 s, exit code 70), then run the sidecar's cleanup (3 s limit: watchers, child processes).
6. `Supervisor::shutdown`: stop services in reverse order of start.
7. `process::exit` (0; 1 when stdin could not be read). Each way of stopping takes the same steps. Tests:
   `crates/bridge/tests/sidecar_signals.rs` and `sidecar_signals.rs` of `codebot-core`, `claude-host` and
   `catalog-probe`.

## Other rules

- **Fail fast.** A service that ends before it was told to stop cancels the root token, so the process ends instead of running half alive.
- **Panics.** Run each request handler in its own task. A panic becomes an `INTERNAL` error reply, and the process lives.
  A service panic is reported by `shutdown` as `Panicked`.
- **Backpressure.** Bounded channels only. The output queue is bounded (tasks wait). The number of running requests is bounded (extra requests get `BUSY` at once, so `$/cancel` can still be read).
- **Cancellation.** The server races the handler against its token and drops the handler future on cancel. Handlers should still own cleanup in `Drop` guards (kill child process, remove temp files).
- **Stdout is for the protocol only.** Logs go to stderr (`tracing`, filter with `CODEBOT_CORE_LOG`).
- **Runtime size.** `worker_threads = 2` for the sidecar. Blocking work (sqlite, file scans) goes to `spawn_blocking`.
- **Do not call upstream servers.** (Project rule.)

## Mapping from Effect

| Effect | tokio |
| --- | --- |
| `Scope` / `acquireRelease` | `Supervisor` service + `Drop` guard |
| `Layer` start order, reverse release | `spawn_service` order, reverse `shutdown` |
| `Fiber.interrupt` | `CancellationToken::cancel` |
| `Effect.forkScoped` | `JoinSet::spawn` owned by the service |
| `Effect.timeout` on release | `tokio::time::timeout` in `shutdown` |

## One sidecar, several services (decision D8, phase 3)

The binary `codebot-core` now lives in crate `crates/core` (the bridge crate is a library; `bridge::sidecar::run` is the shared main loop).
`codebot_core::Services::register()` puts these into the one endpoint registry:

| Prefix | Crate | Notes |
| --- | --- | --- |
| `explorer:*`, `workspace:*` | codebot-workspace | `Workspace::close()` runs as the cleanup step (watchers, local server children) before the supervisor stops. |
| `catalog:*` | codebot-catalog | Pure functions, run in `spawn_blocking`. |
| `os:<method>` | codebot-os `Host` | Same method names as `codebot-os-host`; launcher output is the event `os:launcher`. |

Why one sidecar and not one process per crate: a single stdio pipe and supervisor, one shutdown order, one restart policy, and less RAM (the target machines are small).
A crate that is risky or needs its own lifetime (the DB host, providers, claude) keeps its own process. The db host already has one.

Routing in TypeScript (`src/main/rust-bridge/index.ts`): `CODEBOT_RUST_CORE=1` starts the sidecar; `CODEBOT_RUST_GROUPS=a,b` names IPC groups.
Most groups are routed by channel (`routeGroupToRust`: the renderer payload goes to the endpoint with the same channel name, TS fallback on "no such endpoint").
`explorer` is routed inside its service (`routeExplorerToRust` -> `withRustExplorer`), because Rust needs the agent's folders and git PATH, which only TypeScript knows.
The IPC handler (sender check, decoder, local or remote server choice) still runs in TypeScript, and every call falls back to the TS service if Rust is not ready.
Known limit: the sidecar keeps one watcher set per agent, so two windows watching the same agent share it (the last `expanded` list wins).
