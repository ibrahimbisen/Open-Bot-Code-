# RT-WIRE status: the Rust agent runtime wired into the app (RT-WIRE, RT-WIRE2, RT-WIRE3)

The Rust turn engine can own turns in the running app. It is behind `CODEBOT_RUST_RUNTIME`, which takes a comma
list of parts. All parts are off by default. With the flag off, nothing changes: AgentService builds the TypeScript
`TurnLifecycle` exactly as before.

| Part | What it does |
| --- | --- |
| `1` | Plan chains, context budgets and text builders run in Rust (as before). |
| `turns` | The Rust turn engine runs new turns (also turns on `1`). |
| `channels` | With `turns`: channel turns and messaging-lane turns also run on the Rust turn engine. |
| `data` | The engines read the conversation, session and usage tables from the sidecar's own app database. |
| `tools` | The CodeBot tool router in Rust answers the sidebar tools, the data tools and (while `CODEBOT_VELM` is on) the Velm tools. Independent of `turns`. |

Example: `CODEBOT_RUST_RUNTIME=1,turns,channels,data,tools`.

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
  - `runtime:threads.*`: the whole `ThreadLifecycle` of RT-C3 (see "Thread contract" below).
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

### Thread contract (`runtime:threads.*`, RT-C3)
- `runtime:threads.init {config}` sets the lifecycle `Config`. `runtime:threads.<method> {params}` runs
  `ThreadLifecycle::call` for each of the 38 methods of the contract (`rt-c.md`, "The `threads.*` port contract"). The
  reply has the error JSON and its `defect` mark. `runtime:threads.stats` gives the counters.
- Boot recovery, the thread lifecycle and the drain scheduler run under one engine lock (`AgentEngine`), because they
  share state (the pending handoffs, `#unreadableHistory`, the orphan reads).
- `runtime:drain.init {nativePlan?, nativeThreads?}`: with `nativeThreads: true`, the `threads.*` ports of the drain
  scheduler run on that same lifecycle (`port_params`), not on the app. The reply says what is on:
  `{nativePlan, nativeThreads}`.
- TypeScript: `runtime.threads.init(config)`, `runtime.threads.call(method, params)` (the `ThreadMethod` union) and
  `runtime.threads.stats()`. The app does not call them yet (see "Decision" below).
- Wire test: `tests/host_wire_threads.rs`.

### CodeBot tool router in Rust (`runtime:tools.*`, part `tools`, RT-WIRE3)
- `host_ports/tools.rs` (`ToolsEngine`). Endpoints:
  - `runtime:tools.list` → `{tools}`: the tools that Rust answers. The app sends only these to Rust.
  - `runtime:tools.call {id, call, agentId, gate, sidebar, tables}` → `{outcome, answer? | message?, remembered,
    hostCalls}`. `outcome` is `answer`, `notHandled`, `error` or `cancelled`. `remembered` lists the
    `#rememberToolFailure(threadId, tool, answer)` calls, in order; the app runs them before it answers the provider.
  - `runtime:tools.cancel {id}` → a boolean. A cancel that comes before its call is kept (at most 256).
  - `runtime:tools.stats` → `{calls, answered, notHandled, errors, cancelled, portFailures, hostCalls, running}`.
- Order: the network router (`NetRouter`: `VelmTools` with a `VelmGuard` over host ports) first, then the sync
  `Router` (`SidebarTools`, then `DataTools`, the order of the TypeScript chain).
- Threads: each call runs on its own blocking thread; the network router runs there under `Handle::block_on`. A port
  sends its host call as a runtime task and waits on a std channel (a nested `block_on` would panic). Tool calls take
  no engine lock, so they run in parallel with each other and with the engines.
- Ports (scope `tools`): `conversation.agentForThread` (only for a thread other than the call's), `hooks.redactMcp`,
  `hooks.redactMcpForAgent`, `logging.redactText`, `velm.fromRemoteMember`, `velm.visibleToMembers`,
  `velm.externalOrChannel`, `sidebar.getSnapshot`, `sidebar.mutate`, `ids.agents`, `ids.channels`, `tables.list`,
  `tables.query`, `tables.execute`, `tables.remove`. The table ports answer `{ok, value}` or `{ok: false, message}`.
- A port whose trait method cannot report a failure (the router hosts, the Velm guard, the sidebar snapshot, the
  ids) keeps the failure. Then every later port of the call fails at once without a host call (nothing is written
  after it), and the call ends with the error "Error: The app could not answer the tool port X. ...". The Velm guard
  refuses while it has no answer.
- TypeScript:
  - `runtime.ts`: `runtime.tools.list|call|cancel|stats`. A tool call has its own time limit
    (`TOOL_CALL_TIMEOUT_MS`, 300 s), because a data query can take long.
  - `rust-tool-route.ts` (`RustToolRoute`): the `HostPortServer` of scope `tools`, `owns(tool)`, `call(params,
    signal)` (an abort sends `runtime:tools.cancel`). When the sidecar is lost, the route stops; after a restart it
    reads the list again.
  - `codebot-tool-router.ts`: with the part on, a tool that Rust owns goes to the route after the TypeScript gates
    (deferred-tool resolution, advanced features, history tools). `notHandled` (and a closed route) goes on to the
    TypeScript chain. `error` becomes the same JSON-RPC error as an escaping TypeScript failure.
  - `agent-service.ts` gives the router the runtime and closes the route in `dispose`.
- Tests: `host_ports::tools` units (list, answers, remembered failures, escaping errors, unknown sender, sidebar
  order, a lost read stops the write, Velm guard order and fail-closed, early cancel), `tests/host_wire_tools.rs`
  (the real bridge server; parallel calls), `rust-tool-route.test.ts`, `runtime.test.ts`.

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

### Memory notice with the runtime on (e2e `tools`, `memoryNotice`, RT-WIRE3)
- Finding (QA-E2E, runs `full-4` to `full-6`): with any `CODEBOT_RUST_RUNTIME` value (already `1` alone, with the
  turns on TypeScript), a turn that saved a memory got no "Memory: 1 saved, 0 updated, 0 forgotten." notice. The
  memory itself was saved.
- Cause: the `codebot.remember` answer was `saved` (59 characters in `codex.jsonl`) where the flags-off run answers
  `staged` (60), and later calls answered `unchanged` (63). So the memory store did not see the turn as running: it
  applied the change at once and threw away the change list. The tool router asks `turnUnfinished(turnId)`, which is
  `turnStartedAt(turnId) !== null || isCompleting(turnId)`. With part `1`, the context budget is in Rust
  (`rustBudget`), so `turn/started` waits for two sidecar answers (`claimTurn`, `beginTurn`) before it adds the
  running turn. The provider sends the tool call in the same moment, and the app handles each event in its own fiber,
  so the tool call came first. With the TypeScript budget these two calls are synchronous, and the turn is running
  before any other event. With `turns`, the route queue adds the same delay.
- Fix: a turn counts as started from the moment its `turn/started` event arrives.
  - `TurnLifecycle` (`turn-lifecycle.ts`): `#startingTurns` keeps the arrival time while the budget decides. It is
    removed in the synchronous step that adds the running turn, when the budget claims the turn for a compaction, and
    when the budget call fails or is interrupted. `turnStartedAt` reads `#runningTurns` first, then `#startingTurns`. A thread with a requested
    compaction gets no entry (its next turn can be the compaction turn, which does not run as a chat turn).
  - `RustTurnRoute` (`rust-turn-route.ts`): `#starting` does the same for the time in the route queue and in the
    engine request, for turns of a known agent on a thread without a requested compaction. `turnStartedAt` reads the
    engine probe, then the TypeScript loop, then `#starting`.
  - With the TypeScript budget, nothing changes: the entry is added and removed in the same synchronous step.
- Tests: `rust-turn-route.test.ts`, "TurnLifecycle turn start" (3 tests: started while the budget decides, no entry
  with a requested compaction, removed when the budget call fails) and 2 route tests (started from the event, and no
  entry for a requested compaction or a thread of no agent).

### Turn events keep their order while Rust answers (RT-WIRE3, manager request 2026-12-09 22:00)
- Problem: with `CODEBOT_RUST_RUNTIME` on, some calls in the turn handlers wait for the sidecar: the context budget
  (`rustBudget`, part `1`), the plan continuation (`rustPlanContinuation`) and the finish-check prompt
  (`rust.text.finishCheckPrompt`). The TypeScript versions answer at once. The app handles each provider event in its
  own fiber, so while a handler waited for Rust, later events of the same turn ran first. Results: an event before
  the turn was known (the memory notice above), `turn/completed` before `thread/tokenUsage/updated`, a tool request
  before the start, and a turn that ends at once stays as running. A provider that was lost in this time could also
  miss the turn, so the turn stayed as running.
- Fix: one `TurnEventGate` (`src/backend/agent/turn-event-gate.ts`) per agent service.
  - `rustBudget(rust, gate)`, `rustPlanContinuation(rust, limit, gate)` and the finish-check prompt open the gate
    for each sidecar call (`gate.around`). The gate closes in the caller's fiber, when the call ends (also on a
    failure or an interrupt).
  - While a call is open, `TurnLifecycle` holds each provider event that arrives: notifications, streaming deltas and
    provider requests (`afterEarlierEvents`, used by `agent-service.ts` for `client.on("request")`).
  - When the last open call ends, the held events run in arrival order, in a microtask. So they run after the caller
    goes on to its next real wait, and before any new event. This is the order that the TypeScript budget gives.
    An event that runs while a new call is open is held again, in the same order.
  - `interruptTurnsOf` and `settleOrphanedTurn` of `TurnLifecycle` first wait until the held events ran
    (`gate.settled`). So a provider that is lost ends the turns of its held events.
  - `TurnLifecycle.dispose` clears the gate: held events are dropped (as events after a stop), held requests and
    waiters go on, so nothing waits for ever.
  - With the TypeScript budget (flags off), no call opens the gate, so no event is held and each handler runs as
    before. The added steps are one check per event.
- The route (`RustTurnRoute`, part `turns`) has the same order:
  - Notifications and deltas already go through one queue. Each one now also waits for the TypeScript gate before
    the route sends it to Rust or to the TypeScript loop. Provider requests go into the same queue
    (`afterEarlierEvents`), so a tool call runs after the events that came before it.
  - `interruptTurnsOf`: when a notification of that provider is still in the queue, the route queues the interrupt
    after it (the engine part and the TypeScript part), so a start in the queue is ended too.
  - `settleOrphanedTurn`: when a `turn/started` of that turn is still in the queue, the route decides the owner after
    it (before, it chose the TypeScript loop because the turn was not yet known in Rust).
  - The rule for calls from inside an engine request (`servingHostCalls > 0`: queue, do not wait) is the same as
    before.
- Tests (`src/backend/agent/turn-start-order.test.ts`, 11): a real `TurnLifecycle` and a real `ContextCompaction`,
  with a logging fake of each other dependency (as `crates/runtime/tools/record-whole-turn.ts`). The Rust budget is
  `rustBudget` over a fake sidecar that answers each call like `ContextBudgetState`, 15 ms late. The fake Codex sends
  `turn/started`, a message, a delta, a tool request, the message end, a usage update and `turn/completed` in one
  burst, so all events after the start arrive before `claimTurn` has its answer (the test checks this).
  - The final state (running turns, ended, completing, the snapshot, the compaction phase and the used percent), the
    errors and the full log of dependency calls are equal to the run with the TypeScript budget. The tool request sees
    the turn as started and not ended.
  - The same for a second turn in the same burst, and for a provider that is lost while the start waits.
  - Without the gate, the same bursts leave the turn as running (the test checks this, so the race is real).
  - Gate units: no hold while no call is open; order after the caller; a failed call; events held again when a new
    call opens; `settled`; `clear`; the plan port opens the gate.
- Route tests (`rust-turn-route.test.ts`, 5 new): a request in the engine's start runs after the start and sees the
  turn started, and a request after the end sees it ended; no event goes to the engine while the TypeScript loop holds
  events; an interrupt and a settle of a turn whose start is in the queue reach the engine after the start; a settle
  with no start in the queue goes to the TypeScript loop at once.

### Snapshot writes keep the app's own changes (RT-WIRE3)
- The engine works on JSON copies of the live conversation snapshot. While it waits for a port answer, the app can
  change the live object itself: for example `mailboxSync.emitQueue` (a port of the turn start and end) syncs the
  mailbox messages into it, and a user message can arrive. Before, each snapshot that the engine sent
  (`conversation.$putSnapshot` or a snapshot argument) replaced the whole live object, so these changes were lost
  until the next sync, and an emit in between wrote the loss to the database (a removed message is deleted from
  `projection_thread_messages`).
- Now `HostPortServer` keeps, for each conversation (agent and thread), the last snapshot that the engine saw (the
  snapshot answers it got and the copies it sent). A copy from the engine changes only what the engine changed
  against that base (`mergeSnapshot` in `rust-host-ports.ts`): top-level keys, and messages by id and then by key. A
  message that the app added stays after its neighbour; a message that the engine removed goes; when both changed the
  same key, the engine's value wins. Without a base (the first write), the copy replaces the live object, as before.
- A deferred `conversation.emitConversation` (sent after the engine operation ended) emits the live snapshot. Its own
  copy is from the time it was queued, so writing it would undo the engine's later writes and the app's changes. The
  default `detail` (`activeTurnId`, `messageCount`) still comes from the queued copy, as in the TypeScript.
- QA-E2E runs `full-3` and `full-4` had 1 user message in the `turn` scenario of `runtime-turns` and `runtime-data`;
  `full-5` had 2, with the same `codebot-core` binary and nearly the same TypeScript. So the loss depended on timing,
  which fits these lost writes. This stream did not find the exact interleaving.

### Turn end lost, and turns closed as "interrupted", with Rust turns (RT-WIRE3, QA-E2E 22:55 and 23:10)
- Findings (QA-E2E, runs `bisect-1`, `bisect-2`, `probe-threads`):
  1. With Rust turns and `CODEBOT_RUST_DB_THREADS`, the `turn.completed` record of the `tools` turn had no changed
     messages and still had the turn as active. The memory notice was not stored.
  2. With Rust turns, with or without `DB_THREADS`, about 100 ms after the turn end `agent-service.ts`
     `#settleStaleTurn` closed the turn as `interrupted` (a second `turn.completed`).
- Reproduced in run `rtw3-db-1` with temporary log lines (removed). Two causes:
  1. **A chat read during the engine's turn end replaced the live snapshot.** The engine writes the turn end into the
     live snapshot (`activeTurnId: null`, the answer, the notice) with several port calls, and the emit that stores it
     comes at the end of the request (a deferred port). Between these calls the app answers other IPC calls. The e2e
     harness (and the window) reads the chat (`ConversationReader.read`). When the live snapshot has no active turn,
     the read takes the stored chat (`activeTurnId` still the turn) and makes it the new live snapshot
     (`setSnapshot`). The next engine write went into this new object as a three-way merge against the engine's last
     copy. `activeTurnId` was the same (`null`) in the base and in the copy, so the merge kept the stored value (the
     turn). The emit then stored the turn as still active, and the drain saw an active turn that no provider runs.
     The TypeScript loop does not have this problem: its turn handler keeps the snapshot object that it got at the
     start, and the emit of that object stores everything and makes it the cached snapshot again.
  2. **With `DB_THREADS`, the check for changed messages lost new messages.** `ConversationRuntime` finds the changed
     messages of a cached chat by object identity (`changed.has(message)`) after it asks the database about the
     messages that it does not track (new ones, such as the notice). On Rust, `db:threads.writer.changedMessages`
     answers with JSON copies, so no new message matched, and the store got none. After the emit the runtime tracks
     the message, so it was never stored. This also explains the warning "A chat was sent again with no stored
     change" in every run with `DB_THREADS`.
- Fixes:
  1. `HostPortServer` (`rust-host-ports.ts`) keeps, for each engine request (`ctx`), the live snapshot object that it
     gave the request for each conversation (`RequestContext.live`). Snapshot arguments, `conversation.$putSnapshot`,
     `conversation.$currentSnapshot` and the deferred `conversation.emitConversation` of the request use this object,
     also when the app cached another object in the meantime. This is what the TypeScript turn handler does. The next
     request starts with the snapshot that is cached then.
  2. The requests that the engine starts itself (a due timer, a finish-check poll or deadline) had no `ctx`. Now they
     have one (`timer-<n>`, `check-<watch>-<n>`, `crates/runtime/src/host_ports/engines.rs`). The turn lock runs one
     turn request at a time, so with `serialRequests` (only the turn route) a call of an unknown `ctx` opens a context
     that ends at the first call of another request. The tool route has parallel requests and keeps one context per
     call.
  3. `ConversationWriter.changedConversationMessages` (`src/backend/database/conversation-writer.ts`) gives back the
     caller's own message objects on Rust as well (by id), as the TypeScript version does.
- Tests:
  - `rust-turn-route.test.ts`: "stores the engine's turn end when the app reads the chat while the engine ends the
    turn", with a real `CodeBotDatabase`, `ConversationRuntime` and `ConversationReader`: the read replaces the cached
    snapshot during the request (the test checks this), and the stored chat and the live snapshot have no active turn,
    the finished answer and the notice.
  - `rust-host-ports.test.ts` (2): a request keeps its live snapshot when the cache changes, and a new request takes
    the new one; an engine-started request keeps its snapshot until a call of another request, and without
    `serialRequests` each call takes the cached snapshot.
  - `conversation-runtime-threads.test.ts` (2, new): with a stand-in for the Rust database that answers with JSON
    copies, the check gives back the caller's objects, and a turn end with a new message on a cached chat stores it.
  - `db-threads-routing.test.ts` (1, with the real `codebot-main-db` helper): the same identity check on Rust.
  - `tests/host_wire.rs`, `a_finish_check_that_never_answers_ends_at_its_deadline`: each poll and the deadline have
    their own `check-` id.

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
  3. Optional: `--parts=1,turns,channels,data`, and `--keep` to keep the temporary folder. When a step fails, the
     script saves a picture of the window (`window.png` in the temporary folder) and prints its path.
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
- Last result (2026-12-09 23:52, macOS, `codebot-core` built 23:36): both runs pass with the flow of the e2e
  scenarios (`agent.createAgent` with a first message, one more message, then the project chat with two messages):
  `--parts=1,turns,channels` and `--parts=1,turns,channels,data,tools`. Each run: 4 turns ran on the Rust turn
  engine, every user message has its turn and a completed delivery, the window shows the last answer, and the route
  wrote no warning before the quit (the only warnings are "The Rust runtime is gone" at the quit, as in the e2e runs).
  No turn was closed as "interrupted". `--parts=1,turns,channels,data` passes the same way (23:54).
- Fix of the window check (23:40): the window shows the same answer two times in the project chat, and the first
  match of the text in the page was not a visible one. The check now passes when one match is visible. (Runs of
  23:36 and earlier failed at "the answer in the window" while the window showed the answer.)

## Tests (how to run)
- Rust, each through the heavy lock:
  - `cargo test -p codebot-runtime --features rpc --offline --lib -- host_ports velm`: the reverse-call units, the
    data units, the tool router units and the Velm units.
  - `--test host_wire`: whole recorded turns through `runtime:turns.*` on the real bridge server, with a fake app.
  - `--test host_wire_drain`: the 45 start-delivery scenarios of `tests/fixtures/start-delivery.json` through
    `runtime:drain.*` (5444 port calls, 8 timer fires, 35 start errors). The app must get the recorded calls in order,
    and the final snapshots must be equal. A second test lets a real 15 s retry timer fire on tokio (it takes 15 s).
  - `--test host_wire_data`: reads from a real database before and after `runtime:data.init`, and with the area off.
  - `--test host_wire_threads`: the `runtime:threads.*` contract and the drain's `nativeThreads` ports.
  - `--test host_wire_tools`: `runtime:tools.*` on the real bridge server with a fake app (parallel calls, a refusal
    that is remembered, an unknown section, a zod error, a tool that is not Rust's, a cancel, the stats).
  - `--test qa_host_wire`: the QA replays of the reverse calls.
  - `--test velm_catalog`: the Velm catalog for each switch position (in child processes), the place and the schemas.
  - `cargo test -p codebot-core --offline --test runtime_data_wire --test velm_tools_wire --test registry`.
- Vitest (Node 24 first on `PATH`): `node_modules/.bin/vitest run src/backend/agent/rust-turn-route.test.ts
  src/backend/agent/rust-host-ports.test.ts src/backend/agent/rust-tool-route.test.ts src/main/rust-bridge/runtime.test.ts
  src/backend/agent/velm-tool-guard.test.ts src/backend/agent/velm-catalog.test.ts
  src/main/rust-bridge/runtime-catalog-data.test.ts src/main/rust-bridge/qa-runtime-turn-route.test.ts
  src/backend/agent/turn-start-order.test.ts src/backend/agent/context-budget-port.test.ts
  src/backend/agent/plan-continuation-port.test.ts src/backend/agent/conversation-runtime-threads.test.ts
  src/main/rust-bridge/db-threads-routing.test.ts src/backend/codebot-database.test.ts`
  (`db-threads-routing.test.ts` needs the `codebot-main-db` debug binary).
- Clippy: `cargo clippy -p codebot-runtime --all-targets --all-features --offline -- -D warnings`.
- Lint: `node_modules/.bin/biome check --max-diagnostics=300 <the files above and their sources>`.
- tsc: `node_modules/.bin/tsc --noEmit -p tsconfig.node.json` and `-p tsconfig.rust-bridge.json`.

## Last run (2026-12-09, macOS)
- Rust (20:41 to 20:42, through the heavy lock): all pass, no warnings. `codebot-runtime --features rpc`: lib
  `host_ports` 19 (with the 6 tool router units), `host_wire` 8, `host_wire_data` 2, `host_wire_drain` 2,
  `host_wire_threads` 2, `host_wire_tools` 1, `qa_host_wire` 2. `codebot-core`: `registry` 6, `runtime_data_wire` 1.
- Vitest (21:49): `rust-turn-route.test.ts` and `qa-runtime-turn-route.test.ts`, 44 pass (with the 5 new tests of
  the memory notice fix). Biome: no findings in this stream's files; in `turn-lifecycle.ts` only the earlier
  findings of other code (lines 368, 369, 649, 653).
- tsc: the two errors that the manager reported at about 21:30 (`codebot-tool-router.ts` 660, TS2322, and
  `rust-tool-route.ts` 153, TS2366) are fixed (`?? null`, and an `if` chain in place of the `switch`).
- QA-E2E run `full-6` (core 21:16, app 21:23): `turn` and `shutdown` match flags off in `runtime-turns`,
  `runtime-data` and `runtime-tools`. Only `tools` (`memoryNotice`) differed, in every runtime flag set; fixed after
  this run (see "Memory notice with the runtime on").
- RT-WIRE3, 23:34 to 23:55 (fixes of "Turn end lost, and turns closed as "interrupted""):
  - Vitest: the 14 files of "Tests" at 23:34: 239 of 240 tests pass. The failure was the new route test itself (it
    had no thread owner, and it gave the same argument objects to two calls). After its fix,
    `rust-turn-route.test.ts`, `rust-host-ports.test.ts` and `conversation-runtime-threads.test.ts`: 64 pass (23:51).
    After 23:34, RT-WIRE3 changed only that test and the smoke script.
  - Rust (23:35): `host_wire` 8, `host_wire_data` 2, `host_wire_drain` 2, `host_wire_threads` 2, `host_wire_tools` 1,
    `qa_host_wire` 2, lib `host_ports` 19: all pass. Clippy (`--all-targets --all-features -- -D warnings`, 23:54):
    clean.
  - tsc: `tsconfig.node.json` and `tsconfig.rust-bridge.json` clean. Biome: no findings in the changed files.
  - Smoke: see "Smoke run of the real app".
  - e2e run `rtw3-fix-1` (`codebot-core` 23:33, app 23:34; flag sets `off`, `runtime-db-area:threads`,
    `all-but-db`, `runtime-turns`, `runtime-data`, `runtime-db`, `all`): `memoryNotice` set and `turn-ends` clean
    (`liveTurnEndedAsInterrupted: false`) in every flag set; no "A chat was sent again with no stored change"
    warning; no route warning before the quit. Every scenario of the runtime flag sets is as flags off. `acp` fails in
    all flag sets, also flags off (`e2e-kimi listed no models`, harness). `all` has a DIFF in `claude` and
    `providers-restart` only: in this run the flags-off baseline did not keep the two Claude turns in one session
    (run `prov-2`: it did), and `all` did; not this stream.
  - The temporary log lines `RTW3-DIAG` were in the manager's commit of 23:18 (`conversation-runtime.ts`,
    `conversation-reader.ts`, `rust-turn-route.ts`). They are removed in the working tree: the two first files are
    again equal to the version before that commit.

## Decision: no part-by-part TypeScript switch for boot, threads and drain (RT-WIRE3 inventory)
These three engines have endpoints and wire tests (`host_wire_drain`, `host_wire_threads`), but the app does not call
them yet. RT-WIRE3 checked both ways that the brief allows, and did neither in this stream:
- **A synchronous path.** An engine request is asynchronous, and during the request the engine calls back into the
  app (`runtime:host.call`). The app answers these calls on the Electron main thread. A synchronous wait on that
  thread would stop the answers, so the request could never end (a deadlock). A worker thread with `Atomics.wait`
  would need the app's whole dependency table in that worker. So there is no correct synchronous path.
- **Asynchronous callers.** The synchronous TypeScript calls (2026-12-09 20:40, without tests):
  - Drain scheduler: `scheduleDrain` (32 calls in `agent-service.ts`, 7 in `queue-controls.ts`, 1 each in
    `codebot-tool-router.ts`, `agent-removal.ts` and `agent-interrupt-tool.ts`), `scheduleDrains` (5),
    `retrySlotWaiters` (3), `ownChatHold` (3), `taskHold` (2, one in the `AgentTasks` hook `hold`), `modelForTurn`
    (2, and 1 in `queue-controls.ts`), `messagingTurnActive`, `holdsSessionSettings`, `hasStartingDeliveries`,
    `channelTurnLimit`, `channelTurnFull`, `awaitsEndpointReload` and `forgetAgent`. `scheduleDrain(s)` and
    `retrySlotWaiters` give no answer, so they can become messages in order. The others give an answer that the
    caller uses at once (for example a hold in a `sendMessage` or a model in a steer).
  - Thread lifecycle: `mainContextBusy` (4), `endThreadContext` (4), `refreshAllAgentRuntimes` (2), `rotatesSession`,
    `rotateProviderSession`, `releaseIdleSession`, `releaseDeletedSession`, `refreshAgentRuntime`, `readWorkSteps`,
    `saveWorkSteps`, `capturedWorkSteps`, `mainRunsBackgroundWork`, `loadSessionForCompaction`,
    `dropRefusedProviderSession`, `closeRoutineThread` and `dispose` in `agent-service.ts`; `threadParams` in
    `boot-recovery.ts`; `releaseAgentSessions` in `agent-removal.ts`; `get`, `set`, `delete` and `clear` in
    `thread-file-history.ts`; `providerContextBusy` (2) and `runtimeRefreshPending` in `session-settings.ts`.
  - Boot recovery: `hasOrphanedOwnChatDelivery` (2, one in the drain hook `orphanedDeliveryRecovery`),
    `recoverPersistedTurns`, `reconcileUnresolvedDeliveries`, `orphanDeliveriesOfAgent`, `orphanDeliveriesOf`,
    `compactThreadEvents` and `backfillProviderHistory`.
  - The three share state (the pending handoffs, `#unreadableHistory`, the orphan reads), so they must move together
    under the one engine lock that the sidecar already has (`AgentEngine`).
  - Most callers are in `agent-service.ts` and in the files of other streams. Each one that reads an answer must
    become an Effect that waits for the engine, and the code after it must not see a state that changed while it
    waited. That is a change of the agent service's ordering, so it needs its own owner, the QA replays and an e2e
    run. It is not a part of this wiring stream.
- The Task 1 services (the waits service, the usage gate runner, the compaction runner, the memory store and review,
  mailbox sync, the attention registry and the queue controls) have the same problem: the turn loop, the drain
  scheduler and the agent service call them synchronously, and they edit the same live objects (for example mailbox
  sync edits the live conversation snapshot). They can move only after the callers above.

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
- **Held events if the sidecar stops answering:** the gate holds the provider events of all agents while a budget or
  plan call is open. If the sidecar does not answer, they wait until the bridge timeout (30 s) ends the call. Then
  they run in order. With the sidecar lost, the calls end at once.
- **Tool router, small differences from the TypeScript:**
  - For a failure that escapes (`outcome: "error"`), the app reports the error text that Rust gives. For the data
    tools this text has the prefix "Error: " (`ToolError::display_text`), so the `emitError` message has it too. The
    JSON-RPC answer to the provider is the same.
  - The TypeScript writes the warning "An CodeBot tool failed." to the app log for a failed sidebar or data tool. The
    Rust path writes no such log line; the provider still gets the same failure text.
  - The Rust router has only the Velm, sidebar and data tools. The other `codebot` tools stay in the app (request to
    RT-NET below).

## Next (not done)
1. Boot, threads and drain: make the synchronous TypeScript callers asynchronous (the list is in "Decision" above).
   Then add one route for the three (a new part, for example `drain`). The app side of the drain scope must then also answer the module-function ports
   of RT-C2 (`workspace.*`, `sessionSettings.sessionSettingsOverrides`, `projectContext.chatRuntimeOverride`,
   `projectProviderUse.block`, `personAccounts.accountBlock`, `crypto.randomUUID`,
   `deliveryContent.deliveryPromptInput`, `userErrors.classifyUserError`, `i18n.*`, `store.sharedRoot`,
   `hooks.redactMcp`, `memory.releaseTurn`, `threads.releaseRuntimeRefresh`), send provider start errors as the JSON
   text above, and run the reply `actions`.
2. Task 1 services: endpoints and host ports for the waits service, the usage gate runner, the compaction runner, the
   memory store and review, mailbox sync, the attention registry (approvals, takeovers, vault) and the queue controls
   (`steer`), and the RT-A2 ports (`TurnContext`, `memoryContext`, `instructionsFileUpdate`, `routineLocalTime`,
   ui-blocks).
3. More tools in the Rust router: see the request to RT-NET below.

## Requests to other streams
- RT-NET: `runtime:tools.call` exists (`host_ports/tools.rs`), with `VelmTools` in its `NetRouter`. Please add your
  other `NetHandler`s (web, MCP, feedback, messaging, marketplace, browser) to `ToolsEngine::net_handlers`, each with
  its host trait over `CallHost::port` (scope `tools`), and add their ports to `rust-tool-route.ts` (`RustToolPorts`).
  The tests: `host_ports::tools` units and `tests/host_wire_tools.rs`.
- RT-NET: two tests in your files fail in the shared tree (2026-12-09 17:33, while you edit them):
  `tools::net::browser::client::tests::member_keys_are_the_first_eight_hex_digits` and
  `tests/browser_tools.rs` `router_scenarios_match_the_typescript` (36 of 164 scenarios: `suggest_marketplace_app`
  answers "the feature is off").
- QA bugs of `qa-runtime.md` that are not in this stream's code: #3, #4 and #9 (time and ISO date parsing, RT-A2 and
  RT-C2), #6 (a request line with a lone surrogate gets no answer with its id: the bridge line reader, p4-core), #7
  (the busy-session wait overflows after 50 refusals: drain scheduler, RT-C2), #8 (`Retry-After` dates: RT-NET).
- QA-E2E: run `runtime`, `runtime-turns`, `runtime-data` and `runtime-tools` again with an app built after
  2026-12-09 22:30 (the memory notice fix and the event order gate are TypeScript, see `e2e.md`, Requests). The
  `turn` scenario is fixed since `full-5`.
- p4-runtime (for your information, done by this stream on the manager's request): `rustBudget` and
  `rustPlanContinuation` have an optional last argument, a `TurnEventGate`. With it, each sidecar call opens the
  gate (see "Turn events keep their order while Rust answers"). Without it, they work as before, so your tests do
  not change. A new port that waits for the sidecar in a turn handler must use `gate.around` too.
- Served: the CI test step runs `-p codebot-velm-tools` (`integration-health.md`, VE and CORE2).
- Fixed: the `turn_lifecycle` test target compiles and passes again (`integration-health.md`, 15:38 entry).

## Handoff (RT-WIRE3, 2026-12-10, work paused by the manager)
- The full state, the ownership map of AgentService, the next steps and the open requests are in `agent-host.md`,
  section "Handoff (RT-WIRE3 ...)".
- Not yet compiled and behind the off-by-default feature `rt-wire-wip` of `codebot-agent-host`: `client_ports.rs`,
  `deltas.rs`, `images.rs`, `usage_collect.rs`. The default build does not include them.
- Changed on disk since the last good compile: `compaction.rs` (E0716 fix: the capabilities are cloned or read under a
  bound guard), `conversation.rs` (`live_target` is `pub(crate)`), `host.rs` (the `memories` field for REV-BD; the
  gated `deltas` and `images` fields), `lib.rs` (`memories::register_ports`), `Cargo.toml` (`unicode-normalization`,
  `url`, feature `rt-wire-wip`).
- First command of the next session: `~/Developer/heavy-lock.sh cargo clippy -p codebot-agent-host --all-targets
  --offline -- -D warnings`, then the same with `--features rt-wire-wip`.
- New files to `git add` (mine): `crates/agent-host/src/{client_ports,deltas,images,usage_collect,compaction,
  usage_limits,instructions,file_history,service_hooks}.rs`, `crates/agent-host/src/conversation/ports.rs`.
