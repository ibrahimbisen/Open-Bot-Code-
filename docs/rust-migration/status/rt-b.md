# RT-B status: compaction runner, usage gate runner, waits (tokio services)

All code is in `crates/runtime`. Every service keeps its decisions in a recorded state machine (or, for the waits, in a class over ports) and only adds time and I/O: an injected clock, a pump task, tasks owned in a `JoinSet`, drop guards for `Effect.onInterrupt`. Nothing is wired to a TS call site or an rpc endpoint yet (no `runtime:*` method was added), so nothing here changes behaviour while every `CODEBOT_RUST_*` flag is off. Whoever wires it chooses the flag.

## Done

| Area | Rust | Recorder | Fixture | Replay test |
|---|---|---|---|---|
| Provider-request seam for RT-C | `src/provider_request.rs` | | | 2 unit tests |
| Timer toolkit (clocks, `OrderedMap`, `TimerQueue`, pump) | `src/service_clock.rs` | | | 3 unit tests |
| Compaction runner (`ContextCompaction`: deadline, grace, refusal holds, cache expiry, interrupt, rotation) | `src/compaction_runner.rs` | `tools/record-compaction.ts` | `tests/fixtures/compaction.json` (70 traces, 3,080 ops) | `tests/compaction.rs` (3 tests) |
| Usage gate runner (`UsageLimitGate` + `UsageReadGate`) | `src/usage_gate_runner.rs` | existing `tools/record-usage-gate.ts` | existing `tests/fixtures/usage-gate.json` | `tests/usage_gate_runner.rs` (3 tests) |
| Waits (`AgentWaits`, `ProviderSignInWaits`, tokio `WaitsService`) | `src/waits_runner.rs` | `tools/record-waits.ts` | `tests/fixtures/waits.json` (36 traces, 2,160 ops, plus 40 sign-in traces) | `tests/waits_runner.rs` (5 tests) |

`lib.rs` got `pub mod provider_request; compaction_runner; service_clock; usage_gate_runner; waits_runner;`. `Cargo.toml` got `tokio` (rt, sync, time, macros; dev: test-util) and `tokio-util` (already in the lock file, so `--offline` works).

### Provider-request trait (`provider_request.rs`) - what RT-C builds on
`ProviderRequest` (one provider client: `client_id`, `provider`, `context_compaction`, `compacts_on_demand`, `prompt_cache_ttl_ms`, async `request(method, params, timeout)`, `notify`) and `ProviderDirectory` (`client_for_agent`, `is_ready`). Answers are `Result<Value, agent_client::ClientError>`; `client_error_text` gives the text TS shows. `BoxFuture` and `ClientId` live here too.

### Timer design (`service_clock.rs`)
A service owns a `TimerQueue` (due time in ms, creation order breaks ties) and reads a `Clock` (`SystemClock`, `TokioClock` which follows `tokio::time::pause`, `ManualClock` for tests). One pump task (`run_pump`) sleeps until the earliest due time (capped at 30 s, woken by a `Notify` when the queue changes) and fires what is due. Tests use `ManualClock` and fire timers by hand, one at a time, like the TS fake `setTimeout` of the recorders, so they do not depend on tokio's paused time. `timer_delay_ms` is the Node rule (delay outside 1..=2^31-1 becomes 1).

### Compaction runner (`CompactionRunner`)
`new(host, providers, clock, options)` inside a tokio runtime; `run(cancel)` is the supervisor service body. The host trait `CompactionHost` has the TS hooks (`emit_error`, `schedule_drain`, `changed`, `compacted`, cache-expiry start, `is_stopping`, `rotates_session`, async `load_session` and `rotate_session`). All the synchronous reads and writes of `ContextCompaction` exist with the TS names in snake case. `request(agent, thread)` is async; a drop guard runs the `Effect.onInterrupt` clean up when the future is dropped or aborted. State sits behind one `std::sync::Mutex`, never held across `.await` or while a host hook runs: each call collects host calls and runs them after unlocking, in TS order. Hooks that are read under the lock (`is_stopping`, `new_compaction_id`, `cache_expiry_enabled`, `rotates_session`, `working_directory`) must be quick and must not call the runner.
Known differences from TS, both invisible to callers: `held_threads` is sorted (the budget keeps a hash map), and the cache-expiry timer fires after other timers when they are due in the same millisecond.
Extra tests: the real pump on tokio paused time (run deadline, stop request, grace, abandon) and an aborted `request` releasing its reservation.

### Usage gate runner (`UsageGateRunner`)
Wraps `UsageLimitGate` in a `Mutex`. Every call refreshes the agent list from the host, fires the timers that came due (one at a time, clock at their due time), runs the method, then applies the hook calls (`Effect`s) to a `UsageGateHost` in order. `Effect::ReadUsage` calls `read_usage` at once and awaits the future in a task of the runner; the answer goes back with `read_done` (a failed read counts as null). `UsageReadService` is `UsageReadGate` with a tokio mutex (one read at a time) and tickets that carry the generation. The replay runs all recorded gate traces through the runner under a `ManualClock`, plus the pump on tokio time (a failure hold ends by itself) and the read service.

### Waits (`waits_runner.rs`)
`AgentWaits` is the whole TS class on three ports (`WaitStore`, `WaitMailbox`, `WaitsHooks`): list, cancel, `side_thread_of_wait`, `wake_for_run`, `mark_woken`, `count_by_agent`, `woken_by` and `handle_tool` for `await_event`, `close_wait`, `list_waits` (argument checks with the zod port `tools/zod.rs`, so the error texts are zod's; texts from `waits.rs`). The recording logs every port call (name, arguments, answer or error) of the real class in order; the replay checks order and arguments of each call and all answers (4,200 calls and over 1,900 operations, all failure branches, limit, near limit, continued waits, faulty store). `ProviderSignInWaits` sends its event over a broadcast channel. `WaitsService` runs each call with `spawn_blocking` (SQLite), sends `waits-changed` snapshots over a broadcast channel (`subscribe`), and its `run(cancel)` ends after the calls in flight.
Ports map one to one onto `codebot_db::agent_waits::AgentWaitStore` (store; values are the same JSON `AgentWait`), the mailbox store and the agent service; the adapters belong to the code that wires it.

## Not done / next steps
- No `runtime:*` rpc endpoints and no TS call sites for the three services (their hosts are the TS agent service today). When wired: flag per service, off by default.
- No production `UsageGateHost`, `CompactionHost` or `WaitsHooks` implementation (core or shell must write them; `ProviderDirectory` comes from the provider crates).
- `read_gate.rs`/`UsageReadService` is not yet used by a usage endpoint.
- The `ProviderSignInWaits` replay uses a recorded call list of `agentExists`, so a host that is slow there would hold nothing (no lock is held while it runs).

## Open problems
- Commits: the permission system denied `git commit` for this stream (twice), so everything of RT-B is still uncommitted in the shared tree, with `provider_request.rs` staged. Risk: another worker's pathspec commit of `lib.rs` or `Cargo.toml` would carry my `pub mod` and tokio lines without my files. Paths to commit: `crates/runtime/src/{provider_request,service_clock,compaction_runner,usage_gate_runner,waits_runner}.rs`, `crates/runtime/src/lib.rs`, `crates/runtime/Cargo.toml`, `crates/runtime/tools/{record-compaction,record-waits}.ts`, `crates/runtime/tests/{compaction,usage_gate_runner,waits_runner}.rs`, `crates/runtime/tests/fixtures/{compaction,waits}.json`, this file. Never `Cargo.lock`.
- `context_budget.rs` `held_threads` has no insertion order (the runner sorts).

## How to test
```
. ~/.cargo/env
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
# only this stream
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test compaction --test usage_gate_runner --test waits_runner
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --lib provider_request service_clock
# re-record (needs node_modules; real TS classes, fake clock)
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-compaction.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-waits.ts
```
