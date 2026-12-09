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

### App side (TypeScript)
- `src/main/rust-bridge/runtime.ts`: the parts (`RUNTIME_PARTS`, `uses(part)`), the host-call server, the typed
  `turns`, `boot`, `threads`, `drain` and `data` wrappers, `onTurnsChanged` and `onDrainChanged`.
- `src/backend/agent/rust-host-ports.ts`: `HostPortServer` answers port calls with the dependency objects that the
  TypeScript loop gets.
- `src/backend/agent/rust-turn-route.ts`: `RustTurnRoute` has the `TurnLifecycle` shape. Ownership is per turn.
  Events run in order through one queue. Synchronous reads come from the probe. An `unsupported` event hands the turn
  to the TypeScript loop (`TurnLifecycle.adoptTurn`). If the engine fails, the route uses the TypeScript loop for the
  rest of the session.

## Smoke run of the real app (`scripts/rust-runtime-smoke.ts`)
- Commands (one heavy-lock call each; Node 24 and bun first on `PATH`):
  1. `~/Developer/heavy-lock.sh cargo build -p codebot-core --offline`
  2. `CODEBOT_RUST_CORE_BIN=$HOME/Developer/.cargo-target-obc/debug/codebot-core ~/Developer/heavy-lock.sh bun scripts/rust-runtime-smoke.ts --parts=1,turns,channels`
  3. Optional: `--parts=1,turns,channels,data`, and `--keep` to keep the temporary folder.
- The script starts the Electron dev app on a new temporary profile (`--user-data-dir`, mock keychain), with the
  fake Codex provider (no model tokens), the Rust sidecar and its own build folder. File watchers are off, so edits
  of other workers do not restart the app. It sends one chat message through the UI and waits for the answer. Then it
  checks the app log: the Rust turn engine started, it ran the turn, and the route wrote no warning. At the end it
  stops the app and deletes the profile.
- Last result: SMOKE_RESULT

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
  src/main/rust-bridge/runtime-catalog-data.test.ts`.
- tsc: `node_modules/.bin/tsc --noEmit -p tsconfig.node.json` and `-p tsconfig.rust-bridge.json`.

## Last run (2026-12-09, macOS)
LAST_RUN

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
- CORE2: add `-p codebot-velm-tools` to the CI test step (`.github/workflows/rust.yml`), as VE asked.
- RT-NET: when `runtime:tools.call` exists, add `VelmTools` to the `NetRouter` handlers (item 3 above).
