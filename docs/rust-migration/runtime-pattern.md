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

1. Stop reading input (client sent `shutdown`, stdin closed, or SIGTERM/Ctrl+C).
2. Cancel running requests (they answer `CANCELLED`).
3. Wait for request tasks, with a time limit. Abort the rest.
4. Drop the output queue and flush the writer.
5. `Supervisor::shutdown`: stop services in reverse order (signals handler last started, stopped first).
6. `process::exit`. The watchdog ends the process if any step hangs.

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
