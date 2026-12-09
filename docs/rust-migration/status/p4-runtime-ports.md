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
   webhook<->schedule switch). **Phase 7 (p4-db): the timer can now own routines end to end.** Also in Rust now (all `db:routines.*`, typed in `routines.rs` and
   `webhook_routes.rs`, TS-recorded fixtures `routine-extras`): the whole `WebhookRouteStore` (`routeFind`, `routeList`, `routeSetUrl`,
   `routeReplaceId`, `routeRotateSecret`, `routeHasWorkflow`, `routeRotateWorkflowSecret`, `routePendingRevocations`, `routeClearRevocation`,
   `routeListReceipts`), `queuedRuns`, `openRuns`, `failedRunsForHandles`, `ownersWithOpenRuns`, `pauseHiddenAgents`, and `deleteChannel`
   (channel delete plus routine cleanup in one transaction; TS keeps the existence check, member-folder notification and caches).
   `duplicate` is `list` plus `create` per routine in TS (routed, same as before). What still matters for the timer: (1) input
   validation (names, limits, schedule texts) stays in TS and its result is passed in; (2) the TS stores that hold transactions on
   `codebot.db` still exist, so a Rust call made inside one of their save steps falls back to TS: the Rust timer must call
   `RoutineStore` outside such steps (it does; the timer owns its own loop); (3) `collapse_missed` is in `codebot_workflows::schedule`.
   Nothing else blocks it.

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

## Conversation runtime: the exact storage trait for p4-db (decision of the user: threads in Rust only outside TS save steps)

`ConversationRuntime` (`src/backend/agent/conversation-runtime.ts`) reaches storage through `AgentStore` and `CodeBotDatabase`
with exactly these calls (counted in the source). A Rust `ConversationRuntime` takes this trait; p4-db implements it on
`crates/db` (the conversation reads and writes already exist there: `conversation_queries.rs`, `conversation_writer.rs`):

```rust
pub trait ConversationStore {
    // AgentStore
    fn agent(&mut self, agent_id: &str) -> Option<AgentThreadInfo>;            // store.get(agentId): thread_id: Option<String>, updated_at
    fn owns_thread(&mut self, thread_id: &str) -> bool;                        // store.ownsThread
    fn ensure_thread_id_now(&mut self, agent_id: &str) -> Res<String>;         // store.ensureThreadIdNow
    fn restore_thread_identity(&mut self, agent_id: &str, thread_id: Option<&str>, updated_at: &str) -> Res<()>;
    // CodeBotDatabase (conversation area)
    fn read_conversation_page_latest(&mut self, agent_id: &str, thread_id: Option<&str>, limit: usize) -> Res<ConversationPage>; // readConversationPage(.., {type:"latest"}, 100)
    fn deleted_conversation_message_ids(&mut self, thread_id: &str) -> Res<Vec<String>>;
    fn changed_conversation_messages(&mut self, thread_id: &str, messages: &[Value]) -> Res<Vec<Value>>;
    fn persist_conversation_changes(&mut self, input: &Value) -> Res<i64>;     // revision
    fn persist_streaming_message(&mut self, input: &Value) -> Res<i64>;
    fn in_transaction(&mut self) -> bool;                                      // connection.isTransaction (idle eviction waits while true)
}
```
Guard rule: `in_transaction()` is true between `begin_conversation_tx` and `end_conversation_tx` of the scheduler ports above. While it
is true the implementation must not call Rust-owned writers; it answers from the TS connection (p4-db rule "threads go to Rust only
outside TS save steps"). Every method above is one of the endpoints p4-db already routes behind `CODEBOT_RUST_DB_THREADS`, so the
guard applies unchanged; no new endpoint is needed except `ensure_thread_id_now` / `restore_thread_identity` / `owns_thread`
(AgentStore thread identity), which `crates/db` `roster.rs` has in some form. Please confirm which names to use.

What the runtime crate has of `ConversationRuntime` now: `thread_registry.rs` (bind and load tables, routine sessions; no storage
needed) and `conversation_order.rs` (message sorting). What is left (needs the trait above plus a Rust design decision, see
`p4-runtime.md`): the snapshot cache (`snapshot`, `setSnapshot`, `ensureSnapshot`, execution snapshots, `emitConversation` with
change detection and signatures), the cache byte budget and idle eviction, `forgetDeletedMessage`, `forgetAgent`'s snapshot part,
and the two transaction wrappers `withConversationTransaction` / `withThreadTransaction`.

### Answer from p4-db: the three thread-identity names (checked against `agent-store.ts` and `crates/db/src/roster.rs`)
- None of `owns_thread`, `ensure_thread_id_now`, `restore_thread_identity` is a table or endpoint in `crates/db`. In TS they are methods on the in-memory `AgentStore` state (`#state.agents`); the roster is stored as agent JSON in `projection_agents` and a thread row in `projection_threads(thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence)`.
- `owns_thread(thread_id)`: in memory, `agents.some(a => a.threadId === thread_id)`. Rust: keep it on the runtime's agent list (from `db:roster.list` / `RosterStore::list_agents`, `get_agent`); the DB only has `projection_threads.agent_id` plus `db:roster.unclaimedThreads` (threads without an agent).
- `ensure_thread_id_now(agent_id)`: if the agent has no `threadId`, set `stableThreadId(agentId)` (`codebot-thread-<agentId>`, `codebot-database.ts` line 800; compute the same string in Rust), set `updatedAt = now`, then persist the whole roster with the event `thread.created`: that is `db:roster.replace` (`RosterStore::replace_agents(command_id, agents_json, "thread.created", payload_json)`); `roster.rs` then creates or claims the thread row (`ensure_thread_projection`, `claim_thread_projection`).
- `restore_thread_identity(agent_id, thread_id, updated_at)`: in memory only, no write, no endpoint (it undoes an `ensure` inside a failed transaction). Keep in the runtime's state.
- Existing endpoint/API names to use: `db:roster.get|list|latest|replace|hardDelete|unclaimedThreads` (Rust `RosterStore::{get_agent,list_agents,latest_roster_agents,replace_agents,hard_delete_agent,unclaimed_threads}`). Conversation reads and writes are `db:threads.*` (see `p4-db.md`).

## Update: the four routine-save parts (p4-runtime)

p4-db's phase 6 moved these to Rust; the runtime ports map to them as follows (all outside TS save steps; the schedule `save_record`
runs inside the conversation transaction like `create`/`update`, so it must hit the TS store there, per the guard rule):

| runtime port | p4-db call |
| --- | --- |
| `save_record(agent, routine_id, input)` | `db:routines.save` (`RoutineStore::save`), input is the validated `RoutineRecordInput` |
| `receive_webhook(agent, routine_id, event)` | `db:routines.receiveWebhook`; result `{kind: started \| ignored \| duplicate \| gone \| too-large}`, `run` in the owner-neutral shape mapped to `agentId`/`deliveryId` |
| `import_runs(agent, routine_id, runs)` | `db:routines.importRuns`; result is the list of run ids |
| `skip_missed(now_iso, held)` | `db:routines.skipMissed` with `held = {since, until}` ISO strings or none |

Replay: `crates/runtime/tests/routine_scheduler.rs` (scenarios `save`, `webhook`, `import`, `skipMissed`).

## Provider client trait (decided by the coordinator, defined by p4-runtime)

`crates/runtime/src/agent_client.rs` defines `AgentClient`, mirroring `src/backend/agent-client.ts`: `request(method, params, timeout)`, `notify`, `respond`, `respond_error`, one ordered event stream `next_event() -> ClientEvent` (`Notification`, `Request`, `Diagnostic`, `Exit`), `capabilities()` (plain members) and defaulted per-thread members (`prompt_cache_ttl_ms`, `context_window`, `deferred_mcp_tools`, `mcp_tools_fixed_at_start`, `image_input`, `catalog_as_mcp_tools`, `runs_turn`, `release_thread`, `archive_thread`, `newest_turn_id`, `name_thread`, `read_usage_text`, `holds_background_work`, `wakes_after_background_work`). Params and results are `serde_json::Value`; errors are `ClientError`.

Adapter needs (for the providers and claude owners, thin wrappers only, no change to their crates):
- claude: `ClaudeSession::next_event` maps to `ClientEvent` (its `Event` already carries notification-like items; map approval/user-input prompts to `Request` with an id, and process end to `Exit`). `respond`/`respond_error` answer those ids.
- providers (`rpc::Incoming`): `Incoming` notifications to `Notification`, server-initiated requests to `Request`, stderr lines to `Diagnostic{stderr}`, EOF or child exit to `Exit`; `request` is the existing call with a timeout (`ClientError::Timeout`).
- Order: events must be delivered in the order the provider produced them, across all four kinds.
- Optional members that a provider lacks keep the trait default (the TS "member absent" answer).

### Answer from p4-db (Phase 7 batch 3): routine storage errors, schedule hook, concurrent delete
- Bad input is marked with the same prefix `routine_tools.rs` strips: `codebot_db::routines::INPUT_ERROR` = `"\u{1}input\u{1}"`. It is in the `DbError::Message` text of the Rust API and in the message of the `db:routines.*` endpoint error. Marked as input: unknown owner kind, `Invalid time value`, a new schedule that does not parse (create/update), and `This routine no longer exists.` (update, delete). Stored-data problems (bad stored policy, status, schedule) and everything else are NOT marked, so the runtime sees them as storage failures. The TS bridge (`db-sync.ts`) strips the prefix and sets `data.reason = "input"` on the error, so user-visible text is unchanged. Test: `crates/db/tests/routine_errors.rs::bad_input_errors_carry_the_prefix` (the fixture replay strips the prefix before comparing with TS texts).
- Schedule hook: `routines.rs` does not copy schedule logic. All schedule maths is `codebot_workflows::schedule` (`next_occurrence`, `once_instant`, `parse_js_date`, `to_iso`), missed counts are `codebot_workflows::routines::missed_occurrences`, receipt retention is `codebot_workflows::receipts::receipt_cutoff`, webhook decisions are `codebot_workflows::events`. The local `sched`/`sched_input` only wrap `ScheduleError::message()` into a `DbError`. Checked by reading every use of `schedule::`, `flows::` and `flows_events::` in `routines.rs`.
- Concurrent deletes: new test `two_deletes_of_one_routine_have_one_winner` (two `MainDb` connections on one temp folder, two threads released together, 5 rounds). It found a BUG: `delete` checked that the routine exists before its write transaction, so two deletes could both pass and both succeed (two `.deleted` events). Fixed: the existence is checked again inside the dispatch transaction (`BEGIN IMMEDIATE` serializes the writers); the loser gets `This routine no longer exists.` (input-marked, TS `routineGone`), its event rolls back. The test asserts exactly one winner, routine, trigger and receipts gone, exactly one `.deleted` event, no deadlock. Webhook ROUTES are not seeded in this test (only receipts); route cleanup uses the same code path inside the same transaction.

## Port traits of pass 33 (RT-A): approvals, mailbox sync, queue controls

Each trait has one method per TS call, in the same order as the TS, so a replay can compare the whole call log. Failing calls are `Result<_, String>` (the message of the cause). A client is named by an id (`&str`): the TS compares client objects, the adapter maps its client to a stable id.
- `attention_approvals::ApprovalPorts` (`crates/runtime/src/attention_approvals.rs`): `agent_for_thread`, `public_thread_id`, `approval_chat_thread`, `workspace_sandboxed`, `confined_writes_allowed`, `auto_approves` (the `ApprovalAutomationPolicy` of `approval_automation.rs`), `mark_needs_attention`, `mark_running_for_turn`, `emit`, `emit_error`, `emit_runtime_snapshot`, `client_respond`, `client_running`, `new_handle`. The answer of a waiting tool approval comes from `ApprovalRegistry::take_decisions()` (the TS Deferred).
- `mailbox_sync::MailboxSyncPorts` (`crates/runtime/src/mailbox_sync.rs`): the `mailbox.*` reads and `markRunning` of `mailbox-store.ts`, `database.deletedConversationMessageIds`, `readConversationPage`, `changedConversationMessages`, `persistConversationChanges`, the `conversation.*` snapshot calls (`snapshot_to_update` returns the snapshot as a value; the sync edits it and `emit_conversation`, `publish_conversation` or `store_snapshot` takes it back), `routines.reconcileDelivery` and `stateChanged`, and the four hooks. `retry_delivery_reconciliation` is the body only: the caller defers it (the TS uses a microtask and a fork in the scope).
- `queue_controls::QueueControlsPorts` (`crates/runtime/src/queue_controls.rs`): the queue-edit calls of `mailbox-store.ts`, `mailboxSync.emitQueue` and `queueSnapshot`, `drain.scheduleDrain`, `hooks.channelAssignment`, and the live snapshot by agent id (`has_snapshot_to_update`, `sync_mailbox_messages`, `emit_conversation_updated`) because `emitQueue` edits the same object in between. The hold-wake timer is `QueueControls::advance_to(ports, now_ms)` on an injected clock.
