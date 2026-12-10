# RT-WIRE status: the Rust agent runtime wired into the app (RT-WIRE, RT-WIRE2)

The Rust turn engine can own turns in the running app. It is behind `CODEBOT_RUST_RUNTIME`, which takes a comma
list of parts. All parts are off by default. With the flag off, nothing changes: AgentService builds the TypeScript
`TurnLifecycle` exactly as before.

| Part | What it does |
| --- | --- |
| `1` | Plan chains, context budgets and text builders run in Rust (as before). |
| `turns` | The Rust turn engine runs new turns (also turns on `1`). |
| `channels` | With `turns`: channel turns and messaging-lane turns also run on the Rust turn engine. |
| `data` | The engines read the conversation, session and usage tables from the sidecar's own app database. |

Example: `CODEBOT_RUST_RUNTIME=1,turns,channels,data`.

## Done

### Reverse calls: Rust calls app ports (`crates/runtime/src/host_ports/`)
- A port call is the event `runtime:host.call {id, scope, ctx, name, args}`. The app answers with the request
  `runtime:host.reply {id, result | error}`. `HostLink` gives each call a time limit (120 s) and fails waiting calls
  on detach. The ported state machines call ports synchronously from `spawn_blocking` (`call_blocking`).
- `remote.rs`: `HostTurnPorts` implements the ports over the link. Port names are `dep.method`, the names that the
  TypeScript recorders log. Ports that only announce are queued and sent only when the operation succeeds.
- `native.rs`: Rust answers the `planContinuation.*` ports (`RuntimeService`) and, with the `data` part, the data
  ports (below).
- `timers.rs`: `timers.set` and `timers.clear` run on tokio. The turn engine and the drain engine each have their own
  timers.
- `engines.rs`: one lock for each engine. Endpoints:
  - `runtime:turns.*`: the turn loop, with `interruptTurnsOf`, `settleOrphanedTurn`, `dropTurn`, finish checks,
    `probe` and `stats`. A fired timer sends `runtime:turns.changed`.
  - `runtime:boot.*`: boot recovery.
  - `runtime:threads.*`: thread rotation and handoff.
  - `runtime:drain.*`: the whole `DrainScheduler` of RT-C2 (see below).
  - `runtime:data.init`, `runtime:data.status`: the data ports.
  - `runtime:host.reply`, `runtime:host.detach`, `runtime:host.status`.
- `rpc.rs`: `register(registry, service)` (no database) and `register_with_db(registry, service, db)` (core uses it).

### Drain engine (`runtime:drain.*`)
- Requests: `init`, `mayDrain`, `ownChatHold`, `taskHold`, `channelTurnLimit`, `channelTurnFull`,
  `messagingTurnActive`, `awaitsEndpointReload`, `scheduleDrain`, `scheduleDrains`, `retrySlotWaiters`, the three
  session-settings hold requests, `forgetAgent`, `drainAgent`, `runScheduled`, `finishSettlingTurn`, `finishRecovery`,
  `markRequeuedAtLimit`, `drainCalls`, `startDelivery`, `endPlanContinuation`, `fireTimer`,
  `settleUnconfirmedStart`, `providerResumed`, `modelForTurn`, `hasStartingDeliveries`, `stats`.
- Each request sets the scheduler clock (`now`, else the sidecar clock). Then it runs the operation and the lanes that
  the operation scheduled (`run_scheduled`, the microtasks of the TypeScript scheduler). Then it answers.
- The reply carries `actions`: `settleStaleTurn` (the app runs it, then sends `finishSettlingTurn`) and
  `recoverOrphans` (the app runs it, then sends `finishRecovery`).
- The scheduler timers (busy-session retries, unconfirmed starts, routine start retries) run on tokio. A due timer
  runs `fireTimer` and sends `runtime:drain.changed {cause: "timer", reply | error}`. The app can also send
  `fireTimer {handle}`. Then the armed timer does not fire again.
- `init {nativePlan?}` starts a new scheduler: lanes, holds and armed timers go, the counters stay. With
  `nativePlan: false`, the plan ports go to the app.
- Start errors cross the port as the JSON text `{kind, message, providerName?, method?, code?, data?}`, as RT-C2
  asked (`StartError::of` in `drain_scheduler/start.rs`).
- TypeScript: `runtime.drain.call(method: DrainMethod, params)` and `runtime.onDrainChanged(listener)`.

### Data ports run in Rust (`host_ports/data.rs`, part `data`)
- Core gives the runtime its `MainDb` (`crates/core`: `domain_endpoints::register_runtime(registry, main_db)`).
- `runtime:data.init {userData, appVersion}` opens `codebot.db` in the app's data folder (`db:init`) and turns the
  data ports on. `runtime:data.status` gives `{database, enabled, answered, passed, failed, lastError}`.
- Rust answers these 10 read ports from the database: `store.database.activeProviderSession`,
  `listProviderSessions`, `readActiveTurnId`, `readRunningTurnIds`, `readConversationRuntime`,
  `readConversationRecoveryMessages`, `readConversationMessages`, `readAgentHistory`, `usage.turnModel` and
  `usage.readTurnTotals`.
- A table whose `CODEBOT_RUST_DB_<AREA>` switch is off stays on the app's port (`passed`). A database error also goes
  to the app's port, and Rust counts it (`failed`, `lastError`). All writes stay on the app's ports.
- TypeScript: `runtime.data.init` and `runtime.data.status`. `createRustRuntime` calls `init` when the part is on,
  and again after a sidecar restart. Main gives the data folder and the app version (`application-services.ts`).

### Channel and messaging-lane turns (part `channels`)
- Without `channels`, these turns stay on the TypeScript loop. With `channels`, the route gives them to Rust.
- The probe carries `channelNotes` and `quietChannel`, so `channelNote` and `quietChannelTurn` read from it.
  `requestNoUpdate` and `reportRoutineFailure` send `channelRun`.

### Finish checks
- The engine does not call `hooks.checkFinish` itself. A reply names the checks that it started. The route runs each
  check and sends `turns.finishCheckDone`. The engine runs the 250 ms abort poll and the 30 s time limit.

### Velm tools (coordinator request, `docs/rust-migration/status/velm-tools.md`)
- Core: the dependency `codebot-velm-tools` (feature `host`), and `codebot_velm_tools::rpc::register(&mut registry,
  &velm)` after the velm-host line. The Tauri shell uses the same `Services::register_with`. `velm:tools.*` is not on
  a renderer allow-list.
- Rust catalog (`tool_catalog.rs`): while `CODEBOT_VELM` is on, the catalog puts the Velm entries back after the last
  CRM tool. The generator keeps them apart in the data file (`velm`), whatever its shell's switch is.
- Rust router: `tools/net/velm.rs` (`VelmTools`, a `NetHandler`, with the port trait `VelmGuard`). It claims the
  tools only while the switch is on. It refuses as the CRM does, then runs the tool on a blocking thread.
- TypeScript: `codebot-tools.ts` (`...velmToolDefinitions()` after the CRM tools), the router block in
  `codebot-tool-router.ts` (the refusals are in `velm-tool-guard.ts`), and `useRustVelmTools` in
  `application-services.ts`.

### QA findings in this stream, fixed (`qa-runtime.md`, `e2e.md`)
- Bug #1: the closing `codebot/background-work` event of a thread goes to the engine while the engine keeps that
  thread as waiting, also after its turn ended. Before, it went to the TypeScript loop, and the work stayed listed.
- Bug #2: a `codebot/background-process` event goes to the engine while the engine lists that process of the agent.
  Before, an exit after the turn went to the TypeScript loop, and the engine's old `running` entry hid it.
- Bug #5: when an engine request fails (for example the 30 s request time limit), the port server refuses every late
  port call of that request (`HostPortServer` keeps the ended contexts), and the route gives its running turns to the
  TypeScript loop with their last state (`adoptTurn`, counted as `engineFailed`). Before, the late calls of the engine
  still wrote (for example a second `mailbox.markTerminal`), and the TypeScript loop completed a turn that it did not
  know.
- Bug #11: `backgroundWork()` gives at most the last 100 entries (`INPUT_LIMITS.agents`), as the TypeScript loop
  does. Before, more than 100 waiting task threads made the runtime snapshot fail its check in the preload.
- The QA tests of these bugs are now plain tests (`qa-runtime-turn-route.test.ts`); their "as it is today" twins are
  gone. The other QA bugs are in other streams' code (see "Requests").
- QA-E2E run `full-3` (`.codebot-build/e2e/runs/full-3`, before the fixes below): with `runtime-turns` and
  `runtime-data`, 17 of 18 scenarios match the flags-off run, and the Rust engine ran the turns (5 in launch A, 2 in
  B, 1 in C). The `turn` scenario differs: the conversation has 1 user message where the flags-off run has 2. The app
  logs show a failed port call on each item event: `conversation.emitConversation` with a null event type
  (`NOT NULL constraint failed: orchestration_events.event_type`), so these conversation writes did not happen.
- An audit of every port that the turn engine calls (the 138 ports of `whole-turn.json` and `qa-whole-turn.json`
  and 21 more in `turn_lifecycle/`) against the TypeScript parameter types found the values that JSON does not
  carry. The app now rebuilds them before it calls the port (`HostPortServer` option `adapt`, and `#decode`):
  - Null for a left-out argument (the recordings write undefined as null): a default parameter gets undefined
    (`withDefaults`, from `Function.length`). This fixes `conversation.emitConversation` above.
    `conversation.publishConversation` gets no signature for null. `hooks.emitError` gets undefined for a null
    error, agent, context or link (before, the error event had `agentId: null`), and `instructions.finishTurn` gets
    undefined for a null workspace (the TypeScript checks `=== undefined`). The other ports that can get null take
    `| null`, or test the value for truth.
  - Sets: `mailbox.awaitsTeammate`, `mailbox.heldByTask`, `mailbox.hasAgentMessageFromTurnTo` and
    `mailbox.hasAgentReplyOrRequestFromTurnTo` get a `Set` for the engine's array. Before, the port call failed
    (`has` is not a function) when a teammate request matched.
  - Callbacks: `mailbox.answerFailedRequest` gets `taskOpen` and `agentExists` (`hooks.taskOpen`, `store.has`), and
    `providers.completeCodexLogin` gets `decodeAccountLoginCompletedResult`. Before, they got null, and the port
    call failed when it used them.
  - Errors: `{"$error": message}` becomes an `Error`. Before, `hooks.emitError` reported the message
    "[object Object]".
  - Object identity: `hooks.attachAnswerFiles` gets the answer message object of the live snapshot, so the files it
    attaches are in the conversation.
  - Snapshot changes: `mailboxSync.syncDeliveryMessage` and `mailboxSync.syncMailboxMessages` change the live
    snapshot and return nothing. The engine keeps its copy unless the answer is a snapshot, and its next
    `conversation.$putSnapshot` wrote the copy back. So the user message lost its turn and delivery state. The app
    now answers these two ports with the changed snapshot.

### App side (TypeScript)
- `src/main/rust-bridge/runtime.ts`: the parts (`RUNTIME_PARTS`, `uses(part)`), the host-call server, the typed
  `turns`, `boot`, `threads`, `drain` and `data` wrappers, `onTurnsChanged` and `onDrainChanged`.
- `src/backend/agent/rust-host-ports.ts`: `HostPortServer` answers port calls with the dependency objects that the
  TypeScript loop gets.
- `src/backend/agent/rust-turn-route.ts`: `RustTurnRoute` has the `TurnLifecycle` shape. Ownership is per turn.
  Events run in order through one queue. Synchronous reads come from the probe. An `unsupported` event hands the turn
  to the TypeScript loop (`TurnLifecycle.adoptTurn`). If the engine fails, the route uses the TypeScript loop for the
  rest of the session.
- The TypeScript files of this stream have no code comments (the rule in `AGENTS.md`), and `biome check` is clean
  for them. `rust-turn-route.ts` and `rust-host-ports.ts` have file-level exceptions (`lint/plugin`,
  `noUnsafeTypeAssertion`) with the reason: they join the engine's JSON to the app objects. `runtime.ts` checks each
  event: a port call without a scope, name or args gets an error reply, and an unknown turn change is dropped.

## Smoke run of the real app (`scripts/rust-runtime-smoke.ts`)
- Commands (one heavy-lock call each; Node 24 and bun first on `PATH`):
  1. `~/Developer/heavy-lock.sh cargo build -p codebot-core --offline`
  2. `CODEBOT_RUST_CORE_BIN=$HOME/Developer/.cargo-target-obc/debug/codebot-core ~/Developer/heavy-lock.sh bun scripts/rust-runtime-smoke.ts --parts=1,turns,channels`
  3. Optional: `--parts=1,turns,channels,data`, and `--keep` to keep the temporary folder.
- The script starts the Electron dev app on a new temporary profile (`--user-data-dir`, mock keychain), with the
  fake Codex provider (no model tokens), the Rust sidecar and its own build folder. File watchers are off, so edits
  of other workers do not restart the app. The window stays in the background.
- In the window, it saves the setup (fake Codex model). Then it runs two conversations through the app API that the
  composer and the e2e harness use:
  1. As the QA-E2E `agent` and `turn` scenarios: `agent.createAgent` with a first message, then one more message
     (`agent.sendMessage`).
  2. A project with one agent (`projects.create`), then two messages.
- After each message, it waits until the conversation has a completed answer after that message and no active turn.
  Then it checks each conversation: it keeps every user message, each user message has its turn, its delivery is
  completed, and an answer has that turn. Then it waits until the window shows the last answer, and it checks the
  app log: the Rust turn engine started, it ran the turns, the route wrote no warning, and with `data` the runtime
  opened the app database. At the end it stops the app (also on Ctrl+C) and deletes the build folder and, after a
  pass without `--keep`, the profile.
- The UI helpers of `scripts/app-e2e-support.ts` look for a "Project list" that the current window does not have, so
  the script does not use them for these steps. The app removes `Electron/` from its user agent
  (`browser-host.ts`), so the script gives the app's process to the CDP client (`ownerPid`).
- Last result (2026-12-09 18:30, macOS): both runs passed (`--parts=1,turns,channels` and
  `--parts=1,turns,channels,data`), with the earlier flow of one project agent and two messages: 2 turns ran on the
  Rust turn engine, the route wrote no warning, no port call failed, and the data run opened the app database. The
  flow of the e2e scenarios (`agent.createAgent` with a first message) and the checks of the turn and delivery state
  of each user message came after the fixes of the port audit. They did not run yet: free disk space fell below 3 GB,
  so this stream stopped its heavy jobs (see "Last run").

## Tests (how to run)
- Rust, each through the heavy lock:
  - `cargo test -p codebot-runtime --features rpc --offline --lib -- host_ports velm`: the reverse-call units, the
    data units and the Velm units.
  - `--test host_wire`: whole recorded turns through `runtime:turns.*` on the real bridge server, with a fake app.
  - `--test host_wire_drain`: the 45 start-delivery scenarios of `tests/fixtures/start-delivery.json` through
    `runtime:drain.*` (5444 port calls, 8 timer fires, 35 start errors). The app must get the recorded calls in order,
    and the final snapshots must be equal. A second test lets a real 15 s retry timer fire on tokio (it takes 15 s).
  - `--test host_wire_data`: reads from a real database before and after `runtime:data.init`, and with the area off.
  - `--test velm_catalog`: the Velm catalog for each switch position (in child processes), the place and the schemas.
  - `cargo test -p codebot-core --offline --test runtime_data_wire --test velm_tools_wire --test registry`.
- Vitest (Node 24 first on `PATH`): `node_modules/.bin/vitest run src/backend/agent/rust-turn-route.test.ts
  src/backend/agent/rust-host-ports.test.ts src/main/rust-bridge/runtime.test.ts
  src/backend/agent/velm-tool-guard.test.ts src/backend/agent/velm-catalog.test.ts
  src/main/rust-bridge/runtime-catalog-data.test.ts src/main/rust-bridge/qa-runtime-turn-route.test.ts`.
- Lint: `node_modules/.bin/biome check --max-diagnostics=300 <the files above and their sources>`.
- tsc: `node_modules/.bin/tsc --noEmit -p tsconfig.node.json` and `-p tsconfig.rust-bridge.json`.

## Last run (2026-12-09, macOS)
- Rust (18:40, the tree after RT-C2's `thread_lifecycle` split): all pass. `codebot-runtime --features rpc`: lib 94,
  `host_wire` 8, `host_wire_drain` 2, `host_wire_data` 2, `velm_catalog` 1 (1 ignored), `boot_recovery` 1,
  `thread_lifecycle` 1, `drain_scheduler` 1, `turn_lifecycle` 2. `codebot-core`: `registry` 5, `runtime_data_wire` 1,
  `velm_tools_wire` 1. This stream changed no Rust code after this run.
- Vitest (about 18:25): `rust-turn-route`, `rust-host-ports`, `runtime` and `qa-runtime-turn-route`: 78 pass and 1 expected
  failure (QA bug #11, fixed after this run). tsc (`tsconfig.node.json`, `tsconfig.rust-bridge.json`): no errors.
- Biome: no findings in `rust-turn-route.ts`, `rust-host-ports.ts`, their tests and `scripts/rust-runtime-smoke.ts`
  after the last edits.
- Not run after the last edits (the port adapters, the sync-port answers, the null mapping of `hooks.emitError` and
  `instructions.finishTurn`, bug #11, their tests, the new smoke flow): vitest, tsc and the smoke run. Commit
  `c2279208f` (18:55) has these edits. At 18:55 the disk had 2.5 GB free and at 18:58 1.9 GB (the limit is 3 GB), so
  this stream stopped its queued jobs. Run the vitest and tsc commands above, then the two smoke runs, when the disk
  has space again.

## Decision: no part-by-part TypeScript switch for boot, threads and drain
These three engines have endpoints and wire tests, but the app does not call them yet. A switch for one of them alone
is not safe:
- TypeScript callers use the drain scheduler, boot recovery and the thread lifecycle synchronously. Examples:
  `mayDrain`, the drain hook `orphanedDeliveryRecovery` that reads `boot.hasOrphanedOwnChatDelivery`, and the pending
  handoffs that thread start and resume read. An engine request is asynchronous, and the engine calls back into the
  app during the request. A synchronous bridge would deadlock.
- The three share state (`#unreadableHistory`, the pending handoffs, the orphan reads). If only one moves, two copies
  of that state can disagree.
- The safe step is one route for all three, after the TypeScript callers are asynchronous. See "Next".

## Open problems
- **Writes before a give-up:** if the turn loop answers `unsupported` after a port call that writes, the TypeScript
  rerun writes again. RT-C's port has no `Unsupported` branch left, so this is a safety path only.
- **What a hand-over does not carry:** the quiet-end and compaction-deadline timers, the trace, and agent-level
  counters (`sessionFailures`, `lastResults`).
- **Stale synchronous reads:** a probe read can be one engine request behind.
- **Values that JSON does not carry:** the fixes above cover the turn engine. Boot recovery and the drain scheduler
  call `mailbox.answerFailedRequest` with null callbacks too (`boot_recovery.rs`, `drain_scheduler/start.rs`). When
  the app calls those engines (see "Next"), their scopes need the same adapters. The recorders write a left-out
  argument, a function and a set in ways that the engines replay as they are (`plain` in `tools/record-*.ts`).
- **Data part:** only reads move. A database error or an area that is off sends the read back to the app port.

## Next (not done)
1. Boot, threads and drain: make the synchronous TypeScript callers asynchronous. Then add one route for the three
   (a new part, for example `drain`). The app side of the drain scope must then also answer the module-function ports
   of RT-C2 (`workspace.*`, `sessionSettings.sessionSettingsOverrides`, `projectContext.chatRuntimeOverride`,
   `projectProviderUse.block`, `personAccounts.accountBlock`, `crypto.randomUUID`,
   `deliveryContent.deliveryPromptInput`, `userErrors.classifyUserError`, `i18n.*`, `store.sharedRoot`,
   `hooks.redactMcp`, `memory.releaseTurn`, `threads.releaseRuntimeRefresh`), send provider start errors as the JSON
   text above, and run the reply `actions`.
2. Task 1 services: endpoints and host ports for the waits service, the usage gate runner, the compaction runner, the
   memory store and review, mailbox sync, the attention registry (approvals, takeovers, vault) and the queue controls
   (`steer`), and the RT-A2 ports (`TurnContext`, `memoryContext`, `instructionsFileUpdate`, `routineLocalTime`,
   ui-blocks).
3. Tools router: a `runtime:tools.call` that asks `NetRouter` first, then the sync `Router`, then the TypeScript. The
   NetRouter host traits have synchronous methods inside an async router. Give them their own current-thread runtime
   in `spawn_blocking`, and wait for host calls on a std channel (a nested `block_on` panics). Put
   `VelmTools::new(guard)` into the handlers, with a `VelmGuard` over the conversation runtime.

## Requests to other streams
- RT-NET: when `runtime:tools.call` exists, add `VelmTools` to the `NetRouter` handlers (item 3 above).
- RT-NET: two tests in your files fail in the shared tree (2026-12-09 17:33, while you edit them):
  `tools::net::browser::client::tests::member_keys_are_the_first_eight_hex_digits` and
  `tests/browser_tools.rs` `router_scenarios_match_the_typescript` (36 of 164 scenarios: `suggest_marketplace_app`
  answers "the feature is off").
- QA bugs of `qa-runtime.md` that are not in this stream's code: #3, #4 and #9 (time and ISO date parsing, RT-A2 and
  RT-C2), #6 (a request line with a lone surrogate gets no answer with its id: the bridge line reader, p4-core), #7
  (the busy-session wait overflows after 50 refusals: drain scheduler, RT-C2), #8 (`Retry-After` dates: RT-NET).
- QA-E2E: run the flag sets `runtime-turns` and `runtime-data` again after the fixes of the port audit. In run
  `full-3`, their `turn` scenario had 1 user message where the flags-off run has 2.
- Served: the CI test step runs `-p codebot-velm-tools` (`integration-health.md`, VE and CORE2).
- Fixed: the `turn_lifecycle` test target compiles and passes again (`integration-health.md`, 15:38 entry).
