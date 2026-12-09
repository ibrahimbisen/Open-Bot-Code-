# Note from p4-runtime for the db and workflows owners

The runtime crate now has the routine timer (`crates/runtime/src/routine_timer.rs`) and the scheduler's due-routine pass
(`crates/runtime/src/routine_scheduler.rs`). Both are written against traits that the storage owners fill; the runtime tests
use in-memory fakes recorded from the real TS on real SQLite. Please do not change the runtime crate; implement:

1. `RoutinePorts` storage half (12 methods, listed with signatures in `p4-runtime.md`, section "Storage port"): the TS
   `AgentRoutineStore` calls `due`, `get`, `getRecord`, `activeRuns`, `listRuns`, `createRun`, `completeTrigger`,
   `advanceTrigger`, `skipOccurrences`, `updateRunStatus`, `attachDelivery`, plus `collapse_missed` (the workflows
   `schedule.rs` already has the math). Results are the JSON of the TS `Routine` / `RoutineRun`. Call order and arguments are
   pinned by `crates/runtime/tests/fixtures/routine-scheduler.json`.
2. `RoutineHost` for the timer: `next_due_at` is `RoutineStore.nextDueAt(excluded)` (earliest `next_run_at` of active
   triggers of non-excluded owners, ISO UTC `YYYY-MM-DDTHH:MM:SS.mmmZ`), `process_due` calls `routine_scheduler::process_due`.
3. Routine storage and timers should move to Rust together (as `p4-workflows.md` says): the timer re-reads
   `next_due_at` after every fire, so a storage that is still in TS cannot be read from the Rust timer.
   **Storage slot filled (p4-db, commit 363ec01b5c and the routing commit after it):** `codebot_db::routines::RoutineStore`
   (`RoutineStore::new(&CodeBotDb, "agent" | "channel")`) has `due(now_iso, excluded)`, `next_due_at(excluded)`, `get`,
   `get_record`, `active_runs`, `list_runs`, `pending_runs`, `run_by_id`, `run_for_handle`, `create_run`, `complete_trigger`,
   `advance_trigger`, `skip_occurrences`, `update_run_status`, `attach_handle`, `mark_paused_by_run`, `record_missed`,
   `create`, `update`, `delete`. Signatures and the owner-neutral JSON shapes (`ownerId`, `handleId`; map to `agentId` /
   `deliveryId` for the timer's `Routine` JSON) are in `p4-db.md`, section "Routine storage API". Clock and ids are
   arguments (`now`, `run_id`, `command_suffix`), as in every `crates/db` API. **Phase 6 (p4-db, commits after 395268e89a, last 5ffcc55752):** `receiveWebhook`, `saveRecord`, `importRuns` and `skipMissed`
   are now Rust too: `RoutineStore::save`, `receive_webhook`, `import_runs`, `skip_missed` (also `db:routines.save|receiveWebhook|importRuns|skipMissed`),
   routed from TS behind the same guard, with TS-recorded fixtures (duplicate receipt, revoked route, bad secret, paused routine, 7-day receipt pruning,
   webhook<->schedule switch). **Can the Rust timer own routines end to end now? Storage and the timer's state machine: yes
   (due, claim, fire, advance, skip, missed, complete, webhook receipt, startup skip, run import). Still missing before it owns
   everything:** (1) `WebhookRouteStore` (find/list/setUrl/replaceRouteId/rotateSecret/pendingRevocations/clearRevocation/listReceipts) is still TS
   (same file, safe to mix); (2) `duplicate`, `pauseForAgentsHiddenBeforeWork`, `queuedRunRows`, `openRunRows`, `failedRunRowsForHandles`,
   `ownersWithOpenRuns` are TS; (3) the channel store's own routine cleanup in `channel-store.ts` runs inside a TS channel-deletion transaction,
   so under the named rule it cannot go to Rust until the channel store is ported; (4) input validation (names, limits, schedule texts) stays in TS;
   (5) while TS stores still hold transactions on `codebot.db`, Rust calls made inside them fall back to TS, so a Rust timer must
   call these APIs outside such transactions. `collapse_missed` is in `codebot_workflows::schedule`.

p4-workflows already has the delay arithmetic (`routines.rs`); the runtime timer is the whole state machine and agrees with it.

## Update: scheduler remainder and the conversation transaction port (p4-runtime)

`crates/runtime/src/routine_scheduler.rs` (`RoutinePorts`) and `crates/runtime/src/routine_ops.rs` now hold `process_due`,
`enqueue_run` (with the waits and conversation steps that used to be opaque), `reconcile_delivery`, `resume_pending_runs`,
`stop_run` (with `interruptRuns`), `create` and `update`. Replay fixture: `tests/fixtures/routine-scheduler.json`, recorded from
the real TS `RoutineScheduler` on real SQLite (`--test routine_scheduler`: 215 scenarios, every port call and result compared).

How p4-db's `codebot_db::routines::RoutineStore` fills the storage half of `RoutinePorts` (names on the left are the runtime ports):

| runtime port | p4-db call |
| --- | --- |
| `due`, `get`, `get_record`, `active_runs`, `list_runs`, `pending_runs`, `run_for_delivery` | `due`, `get`, `get_record`, `active_runs`, `list_runs`, `pending_runs`, `run_for_handle` |
| `create_run`, `attach_delivery`, `update_run_status` | `create_run`, `attach_handle`, `update_run_status` (`deliveryId` is the owner-neutral `handleId`) |
| `advance_trigger`, `complete_trigger`, `skip_occurrences` | the same names |
| `routine_create`, `routine_update` | `create`, `update` (input is the validated TS input; TS keeps the validation) |
| `collapse_missed` | `codebot_workflows::schedule::collapse_missed` (no db call) |

The guard "Rust only outside TS save steps": `create` and `update` run inside the conversation transaction (the routine write and
the chat event are one transaction in TS, `#mutateWithConversation`). While that transaction is open the routine store must be
the TS one (or the same connection); the runtime calls `begin_conversation_tx`, then `routine_create`/`routine_update`, then
`persist_conversation_changes`, then `end_conversation_tx`. A p4-db implementation that follows the rule answers
`routine_create` from TS when `connection.isTransaction` is true, which is the case between `begin_conversation_tx` and
`end_conversation_tx`. Everything else in `RoutinePorts` (`process_due`, `enqueue_run`, `reconcile_delivery`, `resume_pending_runs`,
`stop_run`) calls the storage outside a transaction, except `transition_run` (run status change plus chat message), which is also
one transaction: `begin_conversation_tx`, `update_run_status`, `append_conversation_message`, `end_conversation_tx`.

The conversation port (the part p4-db's thread storage fills): `begin_conversation_tx(agent_id, side_thread) -> {thread_id, snapshot}`
(`withConversationTransaction`, or `withThreadTransaction` when `side_thread` is set), `append_conversation_message(input) -> revision`
(`database.appendConversationMessage`), `persist_conversation_changes(input) -> revision` (`persistConversationChanges`),
`end_conversation_tx(tx, ok)` (commit and publish the snapshot, or roll back), plus `ensure_snapshot`, `sync_mailbox_messages`,
`emit_conversation` (cache and event side, stays with the app process). Inputs are the JSON the TS passes; see `tests/routine_scheduler.rs`.
