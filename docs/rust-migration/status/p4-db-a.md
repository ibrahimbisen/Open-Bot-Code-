# DB-A: channels leftovers, mailbox (area 4), agent state (area 5)

Stream DB-A of the main-db finish (one of 10 parallel workers). Same pattern as every db area: per-area switch off by
default, Rust only outside TS save steps (`areaGoesToRust`), TS keeps validation, ids and the clock, Rust runs SQL and
every multi-step write as one endpoint in one transaction. Nothing here is on by default.

## Done

| Area | Switch | Endpoints | Rust | TS routing |
|---|---|---|---|---|
| Agent waits | `CODEBOT_RUST_DB_AGENTSTATE` | `db:agentstate.waits.{list,get,open,count,countByAgent,delete,forRoutineRun,markWoken,wokenBy}` | `agent_waits.rs` (limit-guarded `INSERT .. SELECT`, so the 20-wait limit holds inside one statement) | `agent-wait-store.ts` |
| Agent thread records | same | `db:agentstate.threads.*` (25 ops: reads, `create`, `rename`, `setOutcome`, `setError`, `touch`, `close`, `park`, `reopen`, `delete`, `deleteForAgent`, `branch*`) | `agent_threads.rs` (`branch` is one dispatch of two events, idempotent) | `agent-thread-store.ts` |
| Channel store reads (rest) | `CODEBOT_RUST_DB_CHANNELS` | `db:channels.q` catalogue grown by about 35 statements (`chArchivedIds`, `chSummaryRows`, `chThreads`, `chUnreadCount`, `chTaskCounts`, `chOlderExtent`, `chAssignmentsInStates`, `chAgentWork`, `chContext*`, `chSummary`, `chMemberFolders`, ...) | `channels.rs` | `channel-store.ts` (`#all` / `#get`) |
| Channel store writes | same | `db:channels.{commit,deleteMessage,deleteHistory,createContext,clearAgentContexts,acceptContext,saveSummary,markRead}` | `channel_writes.rs` (wired into `channels::call`; every event takes TS `now`) | `channel-store.ts`: `commit`, `update`, `captureMessage` (the `written` callback became `supersede.prefix`), `deleteMessage`, `deleteHistory`, `context`, `clearAgentContexts`, `acceptContext`, `resetContextsForSession`, `saveSummary`, `adoptReads`, `markRead` |
| Mailbox-adjacent SQL | `CODEBOT_RUST_DB_MAILBOX` (new) | `db:mailbox.q` (9 named statements) | `mailbox.rs` | `agent-history-transfer.ts`, `claude-session-resume.ts`, `provider-history-persistence.ts`, `provider-history-import.ts`, through `database/mailbox-route.ts` (`MAILBOX_SQL`, `mailboxRows`, `mailboxRow`) |

How the channel writes keep the TS rules: TS reads the stored row first (`#planMessages`) and sends `flags[i]`, true when
message `i` replaces a stored row and changes its model content (`changesModelContent`). Rust only appends the event and
runs the projection (reset of summary and context positions when the flag is true). The caches and member-folder
notification of `project` run in TS before the Rust call (`#projectEffects`); `completedMessageChanges` is counted after it.
`rebuild` stays TS (it replays events through the TS decoders).

## Decisions and findings

- `mailbox-store.ts` (4426 lines) has NO SQL. It keeps `StoredState` in memory; its only `.connection` uses are two
  `isTransaction` checks. Its persistence is already Rust (`mailbox_projection.rs`, `db:threads.mailbox.*`). So there are
  no rows to port there: the state machine belongs to the runtime port (RT streams), not to the database. The four
  sibling files of area 4 had 9 single read statements: those are `db:mailbox.q`.
- `conversation-runtime.ts` has the same shape: its 2 `.connection` uses are transaction-scope checks
  (`withDatabaseTransaction`, `evictIdleSnapshots`). Its rows live in the thread stores, already routed. Nothing to port.
- Threads and waits are registered under one area, `agentstate`, because RT-C needs both together.
- A wait `open` call that hits the limit answers `{status:"limit"}`; TS throws its own `AgentWaitLimitError`.
- Non-thread events written by Rust take the TS `now` for `occurred_at` where the endpoint has a `now` input (all new
  ones do). `db:roster.replace` (not mine) still writes Rust wall-clock time, so the parity dump filters its event out.

## How to test

```sh
# Rust (no Node): 24 test binaries, the new ones are slices_a and channel_writes_area
~/Developer/heavy-lock.sh cargo test -p codebot-db --offline
~/Developer/heavy-lock.sh cargo build -p codebot-db --bin codebot-main-db   # build BEFORE the routing tests
# TS routing and parity (Node 24 first on PATH; the routing tests skip silently when the helper binary is missing)
node node_modules/vitest/vitest.mjs run src/main/rust-bridge/db-agentstate-routing.test.ts \
  src/main/rust-bridge/db-channelstore-routing.test.ts src/main/rust-bridge/db-mailbox-routing.test.ts \
  src/main/rust-bridge/db-agentstate-parity.test.ts src/main/rust-bridge/db-channels-routing.test.ts
# regenerate the waits and threads fixtures (run twice, the second run must change nothing)
CODEBOT_DB_WRITE_SLICE_FIXTURES=1 node node_modules/vitest/vitest.mjs run src/main/rust-bridge/db-agentstate-parity.test.ts
```

- `crates/db/tests/slices_a.rs` replays the TS-recorded scenarios `agent-waits` and `agent-threads` (results and table
  dumps; a `where` per table limits the dump to the rows the scenario owns).
- `db-agentstate-routing.test.ts` (5 tests), `db-channelstore-routing.test.ts` (3), `db-mailbox-routing.test.ts` (3):
  (a) on equals a TS-only copy (results, tables, events), (b) inside a TS transaction falls back with no Rust call and
  rolls back, (c) off sends nothing to Rust. Random ids (`randomUUID`) are compared by first appearance.
- `crates/db/tests/channel_writes_area.rs`: Rust-only pins of the channel writes, the new channel reads and the mailbox
  catalogue (no Node needed).

## Open problems and next steps

- No recorded TS fixture for the channel writes (the mailbox catalogue has one since P4-DB cbff509ea:
  `slices_a/mailbox.json`): their TS equality is proven by the routing tests against a real helper, and the Rust side
  by `channel_writes_area.rs`. A `channel-writes` scenario in
  `db-agentstate-parity.test.ts` would need the helper binary at fixture time; not done.
- `channel-store.ts` `commit(operationId, change, written)` with a caller-supplied `written` callback still runs on TS
  (only `captureMessage`'s callback has a Rust form). No other caller passes one today.
- When the guard is lifted (all 43 stores ported, see `p4-db.md`), the TS fallbacks of these stores can be deleted.
- The runtime port (RT-C) can start on `db:agentstate.waits.*` and `db:agentstate.threads.*` now.

## Commits

See the final report of the worker; the work was written in the shared tree on `rust-rewrite`.
