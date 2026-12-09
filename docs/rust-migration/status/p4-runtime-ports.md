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
   arguments (`now`, `run_id`, `command_suffix`), as in every `crates/db` API. Not covered yet: `collapse_missed` (use
   `codebot_workflows::schedule::collapse_missed`), `receiveWebhook`, `saveRecord`, `importRuns`, `skipMissed`.

p4-workflows already has the delay arithmetic (`routines.rs`); the runtime timer is the whole state machine and agrees with it.
