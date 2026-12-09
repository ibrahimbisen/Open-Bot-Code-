# RT-C status: turn lifecycle and thread lifecycle (agent brain core)

All code is in `crates/runtime`. Every module is a state machine over `serde_json::Value`. It talks to the rest of the app through ONE generic port, `TurnPorts::call(name, args)`, where `name` is `dependency.method` exactly as the TS dependency is called. No new feature flag is needed: nothing is wired into the TS app yet. A host (core or the Tauri shell) must implement `TurnPorts` before any of this runs.

## Wave 2 (RT-C2)
### Done in wave 2
- **Turn loop: zero `Unsupported` branches.** Ported: usage-limit requeue (also after work and on a channel), provider failover to a backup, refused sessions, safety blocks (revert kept or not), the finish-check pause and poll (`poll_finish_check`, `finish_check_done`, `pending_finish_checks`), plan / next-step / provider-exit / compaction continuations, no-answer holds, teammate result relays, task results, quiet routine runs (`request_no_update`, `report_routine_failure`, quiet-end timers), `interrupt_turns_of`, `settle_orphaned_turn`, generated media, Claude and Codex subagents, background processes and lost background work, compaction deadlines, usage collection, skill loads, instruction and memory changes. Whole-turn recorder: **61 scenarios, 5236 calls** (`tools/whole-turn-scenarios.ts`), all replayed.
- **Boot recovery:** media and subagent messages (`markIncompleteMediaGeneration`, `stopRunningSubagents`) ported; **15 scenarios** replayed.
- **Drain scheduler: `startDelivery` ported** (`src/drain_scheduler/start.rs`): the rest of `#drainLane` (plan-continuation claim, `endPlanContinuation`, new-chat requests, compaction reserve), `startDelivery`, every start-error branch, busy-session retries, resume-timeout retries, routine start retries (`#retryRoutineStart`), unconfirmed starts and `#settleUnstarted`. New recorder `tools/record-start-delivery.ts`, fixture `tests/fixtures/start-delivery.json` (**45 scenarios, 5462 calls**, including routine start retries and `providerResumed`), replay `tests/start_delivery.rs`.
- `tests/no_unsupported.rs` fails if any of these modules gets an `Unsupported("...")` branch again (RT-WIRE hand-over rule: an `Unsupported` must come before the turn's first write).

### New API and port conventions (for RT-WIRE / the host)
- `TurnPorts::current_snapshot(agent, thread) -> Option<Value>`: new default method (answers `None`), backward compatible. The finish-check resume reads the live snapshot with it.
- `SourceInfo` has new fields (`has_context_window`, `wakes_after_background_work`, `wakes_after_lost_work`, `compacts_on_demand`, `compacts_itself`, `model_address_variable`). Literals need `..SourceInfo::default()`.
- `TurnLifecycle`: `interrupt_turns_of`, `settle_orphaned_turn`, `poll_finish_check` (every 250 ms while a check waits), `finish_check_done`, `pending_finish_checks`, `fire_timer`, `request_no_update`, `report_routine_failure`, `forget_agent`, `complete_turn` (5 args, unchanged) and `complete_turn_then`. RT-WIRE's own interrupt loop in `host_ports/engines.rs` should call `lc.interrupt_turns_of`: it ends child turns, resumes finish checks, shows held failover errors and keeps safety blocks.
- Ports added in the turn loop: `client.contextWindow`, `client.wakesAfterBackgroundWork`, `client.wakeAfterLostWork`, `handoffToolSteps.readCapturedSteps`, `skillLoads.skillLoadTokens`, `workspaceSandbox.codexSandboxMode`, `usage.collect`, `timers.set [ms]` / `timers.clear [handle]`. A failed port call is recorded as `e`.
- `DrainScheduler`: `set_now(ms)` (call before each operation), `start_delivery`, `end_plan_continuation`, `fire_timer(handle)`, `settle_unconfirmed_start`, `provider_resumed`, `model_for_turn`, `has_starting_deliveries`. `run_scheduled` no longer stops at a queued delivery.
- Start errors come back as a `PortError` whose text is the JSON `{kind, message, providerName?, method?, code?, data?}` (`kind` = the TS error class: `ProviderTurnActiveError`, `ProviderSessionBusyError`, `ProviderSettingsConflictError`, `ProviderStoppedError`, `ProviderModelNotOfferedError`, `ProviderModelLimitedError`, `RequestTimeoutError`, `AppServerError`, `MissingClaudeSessionError`, `ProviderSignInError`). Plain text counts as `Error`.
- Ports added in the delivery start (TS module functions that need the machine or a catalog): `workspace.checkAgentFolders|agentWorkingDirectory|workspaceWritableRoots|codexSandboxPolicy`, `sessionSettings.sessionSettingsOverrides`, `projectContext.chatRuntimeOverride`, `projectProviderUse.block`, `personAccounts.accountBlock`, `crypto.randomUUID`, `deliveryContent.deliveryPromptInput` (display references read files), `userErrors.classifyUserError`, `i18n.matchingSourceKeys`, `i18n.isFixedSourceText`, `store.sharedRoot`, `hooks.redactMcp`. Release functions: `memory.releaseTurn [handle]` and `threads.releaseRuntimeRefresh [handle]`. `providers.ensureAgentClient` answers the client id, or `{id, provider}`.

### Left (not done in wave 2)
- **Thread start and resume parameters** (`thread-lifecycle.ts`: `#startParams`, `#startProviderThread`, `threadParams`, `resumeThread`, `#instructions`, MCP config, tool manifests, skills, `ensureThread`, `startRoutineThread`, `requestWithArchivedThreadRecovery`) are not ported. The delivery start reaches them through the `threads.*` ports, so the host must keep the TS `ThreadLifecycle` for them. Next owner: about 700 lines of TS plus a recorder.
- Host-timed pieces: the 30 s deadline of the finish check and every `timers.set` delay are run by the host's clock (`fire_timer`, `poll_finish_check`).

## Done

Every item has a recorder that runs the REAL TS class with logging fakes for all its dependencies. The Rust code must make the same calls (name, arguments, order) from the recorded answers. The replay tests compare every call, the final conversation snapshots and the probes.

| Area | Rust | Recorder | Fixture | Replay test |
|---|---|---|---|---|
| Turn loop (whole-turn recorder, 8 scenarios, 804 calls) | `src/turn_lifecycle.rs` + `src/turn_lifecycle/{notify,complete,causes,answer_files,file_history,util}.rs` | `tools/record-whole-turn.ts` | `tests/fixtures/whole-turn.json` | `tests/turn_lifecycle.rs` |
| Boot recovery (12 scenarios, 342 calls) | `src/boot_recovery.rs` | `tools/record-boot-recovery.ts` | `tests/fixtures/boot-recovery.json` | `tests/boot_recovery.rs` |
| Handoff history (8 histories, 144 renders, 22 digests, 110 unsent checks) | `src/thread_lifecycle/handoff_history.rs` | `tools/record-handoff-history.ts` | `tests/fixtures/handoff-history.json` | `tests/thread_lifecycle.rs` |
| Thread rotation and handoff (15 scenarios, 100 calls) | `src/thread_lifecycle.rs` | `tools/record-thread-lifecycle.ts` | `tests/fixtures/thread-lifecycle.json` | `tests/thread_lifecycle.rs` |
| Drain scheduler holds and scheduling (41 scenarios, 1990 calls) | `src/drain_scheduler.rs` | `tools/record-drain-scheduler.ts` | `tests/fixtures/drain-scheduler.json` | `tests/drain_scheduler.rs` |

### Turn loop (`turn_lifecycle.rs`)
`TurnLifecycle` is the state of one agent turn. Entry points: start a turn (delivery start), `handle_notification` (every provider event: usage, turn started, item events, token usage, compaction, steers, background work, rate limits, thread archived), `complete`, `error_event`, `lose_background_work`. Probes: `turn_started_at`, `has_ended`, `is_completing`, `failed_turns`, `last_event_at`, `take_turn_timing`.
Rust helpers reused from other modules: plan continuation, finish check, turn traces, thread items, step details, quiet runs, provider errors, redaction.

### Boot recovery (`boot_recovery.rs`)
`BootRecovery`: `recover_persisted_turns`, `orphan_deliveries_of`, `orphan_deliveries_of_agent`, `has_orphaned_own_chat_delivery`, `reconcile_unresolved_deliveries` (history read, completed or failed or interrupted, requeue after restart, cut answer, cut answer that continues after a provider exit, provider stopped before it answered, unreadable history). Host inputs: `set_provider_name(provider, display name)` (for the "stopped before it answered" text) and `set_project_workspace(agent, workspace)`.
A failed history read whose provider error is "unreadable" (`LineTooLongError`, missing Codex rollout, missing Pi session) must come back as a `PortError` whose text starts with `unreadable-history:`. The recorder logs a failing port call with an `e` field.

### Thread lifecycle (`thread_lifecycle.rs`)
`ThreadLifecycle` (rotation and handoff part only): `build_provider_handoff`, `rotates_session`, `retire_provider_session`, `rotate_provider_session`, `drop_refused_provider_session`, the pending-handoff table (`consume_pending_handoff`, `set_pending_handoff`, `delete_pending_handoff`).
`handoff_history.rs` is the whole `handoff-history.ts`: `read_handoff_history`, `has_earlier_chat`, `render_provider_handoff`, `render_routine_handoff`, `append_routine_digest`, `unsent_handoff`, `handoff_has_history`, `render_handoff_message`. UTF-16 lengths and the no-split-of-surrogate-pairs rule are kept.

### Drain scheduler (`drain_scheduler.rs`)
`DrainScheduler`: `may_drain`, `own_chat_hold`, `task_hold`, `channel_turn_limit`, `channel_turn_full`, `messaging_turn_active`, `awaits_endpoint_reload`, `schedule_drain`, `schedule_drains`, `retry_slot_waiters`, `hold_session_settings` and its release, `forget_agent`, `drain_agent`, `run_scheduled`. All hold reasons of `#heldBy` and the provider holds, the machine slots (`turn_slots.rs`) and the idle part of `drainLane`.
The TS microtask queue is a FIFO in Rust: a lane that passed its holds goes to the queue and `run_scheduled` runs it. The TS forks (`staleTurnSettlement`, `orphanedDeliveryRecovery`) become `Action`s for the host (`take_actions`, then `finish_settling_turn` / `finish_recovery`).

## Not done (stays in TS or needs a host)
Turn loop: nothing (no `Unsupported` branch is left; see Wave 2).
Not ported at all: `backfillProviderHistory` and the six-hourly event compaction (boot recovery); thread start/resume parameters, MCP and instruction building, runtime refresh, idle release, routine threads and work-step files (thread lifecycle, reached through `threads.*` ports).
Unverified by a recorder (written from the TS source): `delete_pending_handoff` file work and the `release_provider_session` failure branch (thread lifecycle).

## Needs from other owners (not done here)
- RT-A: add `pub mod boot_recovery; pub mod drain_scheduler; pub mod thread_lifecycle; pub mod turn_lifecycle;` to `crates/runtime/src/lib.rs` (already present in the working tree, but lib.rs also holds other workers' uncommitted lines, so RT-C did not commit it). `thread_lifecycle` needs `display_references` and `redaction` to be committed too.
- Host (core or shell): a production `TurnPorts` implementation. Notes: `conversation.ensureSnapshot` gets the external or the public thread id and must map external to public; `mailboxSync.syncDeliveryMessage` and `syncMailboxMessages` answer the edited snapshot (or null); `usage.collect` is a port (the TS code calls `collectProviderUsage`); `hooks.redactMcp` is NOT a port (Rust redacts with `Redactor`; the MCP token registration stays in the host).
- A TS bridge in `src/main/rust-bridge` (not RT-C's file) once the host exists; flag name suggestion `CODEBOT_RUST_TURNS`, off by default.

## How to test
```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test turn_lifecycle --test boot_recovery --test thread_lifecycle --test drain_scheduler --test start_delivery --test no_unsupported
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
```
Regenerate a fixture (needs bun at `~/.bun/bin/bun`, run from the repo root, each through the lock):
```
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-whole-turn.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-boot-recovery.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-handoff-history.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-thread-lifecycle.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-drain-scheduler.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-start-delivery.ts'
```
No real model calls anywhere: the recorders use fakes only.

## Next steps
1. Record more whole-turn scenarios (agent-sender relay, quiet routine, task thread, channel, plan updates, finish-check poll, usage limit) and replace the `Unsupported` gates one by one.
2. Port `startDelivery` of the drain scheduler (largest remaining piece, about 600 lines of TS) and `settleUnstarted`.
3. Port the thread start/resume parameters and `refreshAgentRuntime` of `thread-lifecycle.ts`.
4. Write the production `TurnPorts` in the host and the TS bridge behind a flag.
