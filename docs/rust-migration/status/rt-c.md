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
- Thread start and resume parameters: done in wave 3 (see below).
- Host-timed pieces: the 30 s deadline of the finish check and every `timers.set` delay are run by the host's clock (`fire_timer`, `poll_finish_check`).

## Wave 3 (RT-C3): thread start and resume
### Done in wave 3
- **All of the TS `ThreadLifecycle` is ported** (`src/backend/agent/thread-lifecycle.ts` with `codex-archive-retries.ts`, `readCodexMcpConfig`, `codexPromptSettings` and the MCP shape helpers that it uses). Ported: `ensureThread`, `startProviderThread` (`#startParams`, `#startProviderThread` and its cleanup), `threadParams`, `resumeThread`, `requestWithArchivedThreadRecovery`, `loadSessionForCompaction`, `startRoutineThread`, `closeRoutineThread`, `addRoutineDigest`, the developer instructions input (`#instructions`), the instruction file, the home and workspace skills, the Codex configuration (`codexConfigEffect`, `codexOwnServersEffect`, the placeholder registration in the user layer), the Codex MCP server keys and entries, the tool manifests (`toolFingerprint`, `#mcpSetFingerprint`, `hasCurrentTools` with approvals and legacy sections), the archive retries, the runtime refresh (`refreshAgentRuntime`, `refreshAllAgentRuntimes`, `applyPendingRuntimeRefresh`, the holds), idle release, the busy checks, session release, the session files (`deleteProviderSessionFiles`, `reconcileProviderSessionFiles`), the work-step files, rotation and the history handoff.
- Files: `src/thread_lifecycle.rs` and `src/thread_lifecycle/{ctx,provider,mcp,params,decode,archive,start,sessions,ports}.rs`. They have no `Unsupported` branch (`tests/no_unsupported.rs` scans them).
- New recorder `tools/record-thread-start.ts`. It runs the REAL class with logging fakes. Fixture `tests/fixtures/thread-start.json`: **112 scenarios, 284 operations, 8169 calls, 42 errors (6 defects)**. Providers: Codex, Claude, Grok, OpenCode, Antigravity, ACP, Pi, Hermes. MCP sets: none, stdio, HTTP, own Codex servers, name conflicts, dropped servers, Computer Use. Instruction files: AGENTS.md, CLAUDE.md, files hidden from the CLI. Resume: same and other client, archived Codex session, missing session, changed turn context, changed rules, changed tools. Also config read and write errors, CLI time-outs, bad responses, failed preparation and cleanup, defects of the synchronous dependencies.
- Replay `tests/thread_start.rs`. It sends each operation through the port contract (`ThreadLifecycle::call`) and compares every dependency call (name, arguments, order), the result and the error (failure or defect).
- The rotation and handoff scenarios of the old `tools/record-thread-lifecycle.ts` are in the new recorder now. The old recorder, `tests/fixtures/thread-lifecycle.json` and its replay function are removed. `tests/thread_lifecycle.rs` keeps the handoff-history replay.
- Test runs (2026-12-09): `cargo test -p codebot-runtime --offline` at 18:40: all 71 test targets pass (the doc-tests stopped on a `Cargo.toml` edit of RT-NET2 during the run). `--features rpc` at 20:25: all targets and the doc-tests pass, except `tests/date_parse.rs` (QA-RT date bugs, not this stream). The replay passed on its first run; there are no compiler warnings in these files.

### The `threads.*` port contract (for RT-WIRE2)
With this contract, the host does not need the TS `ThreadLifecycle` for the `threads.*` ports.
1. **Entry point.** `ThreadLifecycle::call(&mut ports, &redactor, method, &params) -> Res<Value>`. `params` is an object with the TS parameter names. There are 38 methods: `port_methods()` lists them and `thread_lifecycle/ports.rs` gives their parameters. The answer is the JSON of the TS result (`undefined` is `null`). An unknown method or a parameter of the wrong type fails before the first port call.
2. **Positional calls.** The drain scheduler calls `threads.<method>` with positional arguments. `port_params(method, args)` gives the named parameters. Example: `threads.ensureThread [agent, clientId, executionThreadId]` becomes `{agent, client, executionThreadId}`. In the sidecar, the drain engine sends each such call to `lifecycle.call(ports, redactor, method, &params)`, with `params` from `port_params(method, args)` (item 12).
3. **Construction values.** Use `ThreadLifecycle::with_config(Config::from_json(&value))` or `configure`, before the first call. Keys: `userDataPath`, `sharedRoot`, `platform` (`"win32"` gives Windows paths), `codexDirectOnlyNamespaces` (the namespaces of `visibleDynamicTools("codex")` when the module loads, then `image_gen`), `serverHost`, `agentCursorDrawn`, `computerUseOnWayland`, `computerUseForegroundInput`. A missing key keeps the default.
4. **Clients.** A client parameter is the client JSON `{"$client": id, provider, turnContext, methods}` (`methods` lists the optional members: `releaseThread`, `nameThread`, `holdsBackgroundWork`, `mcpToolsFixedAtStart`, `archiveThread`, `newestTurnId`, `catalogAsMcpTools`, `sessionMcpServerName`, `readHistory`). It can also be the id only (a string or `{"$client": id}`). For an id, Rust calls the synchronous port `clients.describe [id]`; the host must answer the client JSON. This port is not a TS call. In port arguments, a client is `{"$client": id}`. Port answers that hold a client (`conversation.openClientFor`, `loadedClientFor`, `openAgentThreads`) can give the client JSON or the id.
5. **Client ports.** `client.request [c, method, params]` answers the raw response; Rust decodes `thread/start`, `thread/resume`, `thread/unarchive`, `config/read`, `config/batchWrite` and `turn/start` like the TS decoders. Also `client.releaseThread [c, ext]` or `[c, ext, resumes]`, `client.nameThread [c, ext, name]`, `client.holdsBackgroundWork [c, ext]`, `client.archiveThread [c, ext]`, `client.newestTurnId [c, ext]`, and the synchronous `client.mcpToolsFixedAtStart [c, ext]`, `client.catalogAsMcpTools [c, model]`, `client.sessionMcpServerName [c, config, workspacePath]`, `client.running [c]`.
6. **File ports** (the `node:fs/promises` arguments): `fs.readFile [path, "utf8"]`, `fs.writeFile [path, text, {mode}]`, `fs.mkdir [path, {recursive, mode}]`, `fs.rm [path, {force}]`, `fs.readdir [path, {withFileTypes: true}]` (answer `[{name, isFile}]`), `fs.rename [from, to]`. A failure is the error JSON with `code` (`ENOENT`, `EACCES`). Rust reads `ENOENT` as a missing file. The sidecar can answer these ports itself. The files are in `userDataPath`: `provider-handoffs/`, `provider-toolsets/`, `provider-work-steps/`, `provider-work-steps/v2/` and `provider-archive-retries.json`.
7. **Errors.** A failed port call is a `PortError` with the error JSON text `{kind, message, providerName?, method?, code?, data?}` (plain text is an `Error`). A synchronous dependency (for example most `store.*`, `conversation.*`, `options.*`, `workspace.*` and `hooks.*` methods) throws in TS: Rust adds `"defect": true` to its error. The host sends the same error text for both kinds; Rust knows which calls are synchronous. An error of `call` keeps this mark. Give a defect to the TS caller as a thrown error (an Effect defect). Give a failure as `ThreadOperationFailed` with the error as its `cause`.
8. **Holds.** `holdRuntimeRefresh {agentId, sideThread, handle?}` keeps the hold under the `handle` of the caller and answers `null`. Without a handle, it answers a new handle `{"$hold": n}`. `releaseRuntimeRefresh {handle}` runs the release function of that hold one time. The drain scheduler calls `threads.holdRuntimeRefresh [agentId, side]`, keeps the answer and sends it to `threads.releaseRuntimeRefresh [hold]`.
9. **Callbacks.** The `held` callback of `releaseIdleSession` is the port `caller.held [agentId]` (a boolean). The decoder of `requestWithArchivedThreadRecovery` follows from the method (`turn/start`: the turn decoder; other methods: the record decoder).
10. **Module-function ports** (they need the app or the machine): `workspace.checkAgentFolders|agentWorkingDirectory|workspaceWritableRoots|workspaceExcludedFolders|existingAgentFolders|codexApprovalPolicy|codexSandboxMode|codexSandboxConfig`, `lockLevel.lockEnforced|agentLockLevel`, `folderLock.agentFolderLock|folderLockParam`, `toolCatalog.visibleDynamicTools|toolCatalogNames`, `toolRuntimes.catalogCommand [config]` (only when `options.mcpToolRuntimes` answers `catalogCommand: true`), `homeSkills.listHomeSkills|skillFolderNames|userSkillFolderNames`, `workspaceInstructions.promptInstructionsFile|missingInstructionFileNames`, `mcpShapes.usableMcpServers [configs, toolRuntimes, withEndpoint, agentId]` (each resolved stdio server also has `environment` = `mcpLaunchEnvironment(server)`), `handoffToolSteps.readCapturedSteps [client, threadId, null, 10000]` (the host applies the 10 s limit and fails with `TimeoutError` "The session to replace could not be read in time."), `developer.context [agent]` (the app-state inputs of `developerInstructions`: `platform`, `browserAllowed`, `project`, `folders`, `excluded`, `lockLines`, `automationCommand`, `workspaceSkillPath`; Rust builds the text), `options.<name>` (the option callbacks; answer the TS default when there is no callback), `memories.essentialFor|limit|listFor`, `compaction.mayDrain|heldThreads|forgetThread`, `mailbox.startingDeliveriesForAgent`, `conversation.activeSnapshots []` (`[[agentId, snapshot]]`) and the `store.*`, `store.database.*`, `conversation.*` and `hooks.*` methods of the class dependencies. The full list with arguments is in the fixture (the `k` and `a` of each call).
11. **One call at a time.** The TS semaphores and the wait for an idle release in progress have no Rust counterpart: the engine lock keeps the calls in sequence. `releaseAgentSessions` releases the sessions one after the other (TS: at the same time).
12. **`host_ports/engines.rs` (RT-WIRE2, done at 19:36).** `runtime:threads.init` sets the `Config`. `runtime:threads.<method>` runs `ThreadLifecycle::call`; the reply has the error JSON and its `defect` mark. With `drain.init {nativeThreads: true}`, the `threads.*` ports of the drain scheduler run on the same lifecycle (`port_params`). The old direct Rust method `rotate_provider_session(agentId, clientProvider, externalThreadId)` stays only for old callers: it fails (a defect) before the first port call, because a rotation starts a new session and needs the client. Use `threads.rotateProviderSession {agentId, client, externalThreadId}`.

## Polish (REV-RT): QA-RT bugs #3, #4, #6, #7, #9, #10
- **Busy-session wait (#7).** `drain_scheduler/start.rs` `busy_retry_delay_ms(refusals)`: `min(15000 * 2^(n-1), 120000)`
  with checked maths, so an overflow is the 120 s cap (TS float maths) and never a panic, a negative wait or a tight
  loop; `SessionRetry.refusals` saturates at `u32::MAX`. `channel_turn_limit` uses `saturating_sub`.
- **Timestamps (#9).** `turn_lifecycle::util::{parse_iso, parse_any_iso}` are `util::date_parse` =
  `codebot_workflows::jsdate::parse_local` (the V8 `Date.parse` port): fractions truncate to ms (`.123456Z` is 123 ms),
  `23:59:60`, month 13, `24:00:00.001` and `+24:00` are NaN (`None`), and a date-time without a zone is local time in
  the system zone, as in the main process (this needs the host's `TZ` to be the app's zone). `util::iso` writes
  expanded years (`+010000`, `-000001`) like `toISOString`.
- **Local-time line (#3, #4, #10).** `delivery/local_time.rs` re-exports `codebot_workflows::local_time` (V8 date
  reading, ICU zone list, era years, the full `Date` range). The runtime depends on `codebot-workflows`.
- **Host wire (#6).** See `qa-runtime.md`: the bridge and every other JS-peer line reader use `codebot-line-json`.
- Review of the rest of `drain_scheduler` and `turn_lifecycle::util` (overflow, time, Unicode): the other counters and
  waits are bounded, `number()` writes NaN, Infinity and -0 as `JSON.stringify` does, and `expectInput` lengths are
  UTF-16. No other difference found.
- Tests: `tests/date_parse.rs` with recorder `tools/record-date-parse.mjs` (Node 24) and `tests/fixtures/date-parse.json`
  (397 `Date.parse` texts in 3 zones, 17 `toISOString`, 2202 `routineLocalTime`); the QA bug tests in
  `qa_drain_scheduler.rs`, `qa_host_wire.rs` and `qa_local_time.rs` are plain tests. Re-record:
  `PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH node crates/runtime/tools/record-date-parse.mjs`
  (Node 24, not bun).
- Test run 2026-12-09 20:45: `cargo test --features codebot-runtime/rpc` of runtime, bridge, line-json, workflows,
  team, claude, providers, workspace, os and remote: all pass, `tests/date_parse.rs` included (at 20:25 it found a NUL
  and a SystemV difference in `codebot-workflows`, both fixed, see `qa-runtime.md`). Clippy: no warning in the REV-RT
  code (the `drain_scheduler` warnings are older lines).

## Review (REV-THREADS): thread lifecycle against the TS, 2026-12-09
I read `thread-lifecycle.ts` (and `codex-archive-retries.ts`, `codex-mcp-config.ts`, `codex-prompt-settings.ts`,
`mcp-provider-shapes.ts`) line by line against `thread_lifecycle*.rs`. Branches, error paths, archive retries (load,
save, settle, rename), rotation and handoff, MCP merge, Codex config, the instruction file limit (128 000 bytes, cut by
the host) and the tag escape all match. Gaps found and fixed:
1. **Windows paths.** `ctx.rs` `join`, `dirname` and `basename` for `platform == "win32"` were approximations (UNC
   roots, `..` above a drive or share, `C:` without a slash, `\\?\` roots, the basename of a drive root). Now they are
   ports of Node 24 `path.win32` (`normalizeString`, UNC and device roots, the `.\` prefix of CVE-2024-36139); POSIX
   uses the same `normalizeString`. Not ported: Node's reserved device names (`CON:` and similar), which no CodeBot
   path uses. Test `ctx::tests::node_path_flavours` (values from Node 24). A one-time 4000-case random comparison
   with Node 24 (join, dirname and basename, both flavours) found no difference.
2. **JS number text in stored and hashed JSON.** `serde_json` writes `1e21`, `1e-6` and `1e20` where
   `JSON.stringify` writes `1e+21`, `0.000001` and `100000000000000000000`. Tool fingerprints, the tool manifest
   (`provider-toolsets/<sha>`), the approval comparison, the archive-retries file and `${value}` texts now use
   `ctx::js_json` and `json_number_text`. Without this fix, a manifest that the TS app wrote with such a number in a
   Codex tool setting would not match after the switch, and the session would restart. Scenarios
   `codex-numeric-tool-settings-kept` and `-new`.
3. **Missing session as another `Error` subclass.** `provider_errors.rs` `is_error` named only six kinds, so
   `MissingAcpSessionError` ("ACP session not found: ...") and `ProviderStoppedError` were not `instanceof Error`. The
   resume then failed where TS starts a new session. Now every kind counts except thrown non-errors (`string`,
   `null`, `String`, `Object`, ...). This also affects the drain scheduler; the provider-errors replay still passes
   (see integration-health). Scenarios `acp-resume-missing-session`, `opencode-resume-stopped-session-text` and
   `acp-resume-string-failure`.
4. **A panic left the agent held.** `start_provider_thread` and `load_session_for_compaction` now release their
   refresh hold even when the call panics (`with_runtime_refresh_hold`: `acquireUseRelease`, uninterruptible in TS).
   Before, the engine lock outlived the panic and the agent stayed "held" until a restart: no idle release, and
   refreshes waited forever.
- **More scenarios** (TS behaviour, they passed without changes): `archive-retries-write-fails`,
  `archive-retries-read-denied`, `codex-unarchive-fails`, `codex-resume-after-unarchive-fails`,
  `claude-unicode-names` and `codex-unicode-names` (UTF-16 sort of server and env names, astral characters, `ſ` in
  the instruction tags). The fixture now has 123 scenarios, 303 operations and 9495 calls. The 112 old scenarios
  re-record byte for byte the same. With the old code, scenarios 2 and 3 fail; I checked this.
- **Rust unit tests** for what the recorder cannot reach: `sessions::tests::refresh_holds_count_like_ts` (nested,
  side-thread, double release, key removal), `refresh_holds_by_handle` (handle reuse, unknown handle), and
  `a_failed_or_panicking_start_releases_its_hold`.
- **`rotate_provider_session(clientProvider)` refusal (task 3):** no caller is affected. The TS app calls its own
  `ThreadLifecycle.rotateProviderSession(agentId, client, threadId)` (agent-service.ts:1272). `rust-bridge/runtime.ts`
  only names `"rotateProviderSession"` in the `ThreadMethod` type, and no production code calls `threads.call` yet.
  In Rust only `ports.rs` (`threads.rotateProviderSession {agentId, client, externalThreadId}` ->
  `rotate_provider_session_with`) calls it. Nothing user-visible changes.
- **Clippy:** `cargo clippy -p codebot-runtime --all-targets --all-features -- -D warnings` (toolchain 1.97.1) passes
  for the whole crate, and so does the default-feature build (follow-up 2). 161 lints in 24 files: suggestions marked
  machine-applicable (slice `from_ref`, collapsed `if`s as let chains, `rfind`, `?`) and a few rewrites by hand.
  `#[allow]` with a reason where a rewrite would change behaviour: `manual_clamp` and `neg_cmp_op_on_partial_ord` in
  `usage_limit_gate.rs`, where NaN handling differs. Also `too_many_arguments`, `type_complexity` and one
  `needless_range_loop`.
- **Agent-engine lock (follow-up 1, `host_ports/engines.rs`):** the thread lifecycle now has its own lock
  (`ThreadsEngine`: lifecycle, redactor, stats), separate from the boot/drain lock. A `threads.*` request no longer
  holds the drain scheduler during its host round trips, and a drain request takes the thread lock only for each
  native `threads.*` call. So the app can call `runtime:drain.*` while it answers a port of a `threads.*` request,
  and `runtime:threads.*` while it answers a port of a drain request, in both `nativeThreads` modes, as the TS objects
  allow. Before, either case waited out `LOCK_WAIT` (180 s). Lock order: agent, then threads.
  - Test `tests/host_wire_reentry.rs`, 3 tests over the real wire. All three hung (15 s deadline) on the old engine.
  - Still serialized (not fixable while the ported code holds `&mut` state across a port call): a callback that
    re-enters the SAME object while it waits for the app (`threads` -> app -> `runtime:threads.*`, or `drain` -> app
    -> `runtime:drain.*`). The TS code has no such path today; the wiring must keep it that way.
- **Open:** (a) a `threads.*` call still serializes all other `threads.*` calls during its host round trips (an
  agent's slow `thread/start` delays another agent's start; TS runs them side by side). (b) In-memory state (pending handoffs, MCP refresh marks, given
  rules and turn context) is lost when the sidecar restarts, as it is when TS restarts. (c) If TS and Rust ever run
  the lifecycle side by side, both write `provider-archive-retries.json`.
- Runs after the follow-ups (2026-12-09): `cargo test -p codebot-runtime --offline` 282 passed, 0 failed, 1 ignored
  (78 binaries); with `--features rpc` 302 passed, 0 failed, 1 ignored. Clippy clean, both feature sets.
- Earlier runs (2026-12-09, shared tree): `cargo test -p codebot-runtime --offline`: 280 passed, 0 failed, 1 ignored (76
  test binaries). With `--features rpc`: 298 passed, 1 ignored, 1 failed. The failure is
  `tests/browser_card_fill.rs`, another worker's new test whose fixture is not in the tree yet. `thread_start`,
  `provider_errors`, `drain_scheduler` and `thread_lifecycle::*` all pass.

## Done

Every item has a recorder that runs the REAL TS class with logging fakes for all its dependencies. The Rust code must make the same calls (name, arguments, order) from the recorded answers. The replay tests compare every call, the final conversation snapshots and the probes.

| Area | Rust | Recorder | Fixture | Replay test |
|---|---|---|---|---|
| Turn loop (whole-turn recorder, 8 scenarios, 804 calls) | `src/turn_lifecycle.rs` + `src/turn_lifecycle/{notify,complete,causes,answer_files,file_history,util}.rs` | `tools/record-whole-turn.ts` | `tests/fixtures/whole-turn.json` | `tests/turn_lifecycle.rs` |
| Boot recovery (12 scenarios, 342 calls) | `src/boot_recovery.rs` | `tools/record-boot-recovery.ts` | `tests/fixtures/boot-recovery.json` | `tests/boot_recovery.rs` |
| Handoff history (8 histories, 144 renders, 22 digests, 110 unsent checks) | `src/thread_lifecycle/handoff_history.rs` | `tools/record-handoff-history.ts` | `tests/fixtures/handoff-history.json` | `tests/thread_lifecycle.rs` |
| Thread lifecycle: start, resume, MCP, instructions, refresh, release, rotation, handoff (123 scenarios, 9495 calls; REV-THREADS added 11) | `src/thread_lifecycle.rs` + `src/thread_lifecycle/*.rs` | `tools/record-thread-start.ts` | `tests/fixtures/thread-start.json` | `tests/thread_start.rs` |
| Drain scheduler holds and scheduling (41 scenarios, 1990 calls) | `src/drain_scheduler.rs` | `tools/record-drain-scheduler.ts` | `tests/fixtures/drain-scheduler.json` | `tests/drain_scheduler.rs` |

### Turn loop (`turn_lifecycle.rs`)
`TurnLifecycle` is the state of one agent turn. Entry points: start a turn (delivery start), `handle_notification` (every provider event: usage, turn started, item events, token usage, compaction, steers, background work, rate limits, thread archived), `complete`, `error_event`, `lose_background_work`. Probes: `turn_started_at`, `has_ended`, `is_completing`, `failed_turns`, `last_event_at`, `take_turn_timing`.
Rust helpers reused from other modules: plan continuation, finish check, turn traces, thread items, step details, quiet runs, provider errors, redaction.

### Boot recovery (`boot_recovery.rs`)
`BootRecovery`: `recover_persisted_turns`, `orphan_deliveries_of`, `orphan_deliveries_of_agent`, `has_orphaned_own_chat_delivery`, `reconcile_unresolved_deliveries` (history read, completed or failed or interrupted, requeue after restart, cut answer, cut answer that continues after a provider exit, provider stopped before it answered, unreadable history). Host inputs: `set_provider_name(provider, display name)` (for the "stopped before it answered" text) and `set_project_workspace(agent, workspace)`.
A failed history read whose provider error is "unreadable" (`LineTooLongError`, missing Codex rollout, missing Pi session) must come back as a `PortError` whose text starts with `unreadable-history:`. The recorder logs a failing port call with an `e` field.

### Thread lifecycle (`thread_lifecycle.rs`)
`ThreadLifecycle` is the whole TS class (see Wave 3). Use `call` (the `threads.*` contract) for all methods. The Rust methods are public too: `ensure_thread`, `start_provider_thread`, `thread_params`, `resume_thread`, `request_with_archived_thread_recovery`, `load_session_for_compaction`, `start_routine_thread`, `close_routine_thread`, `add_routine_digest`, `approval_policy`, the refresh and release methods, `build_provider_handoff`, `rotates_session`, `rotate_provider_session_with`, `retire_provider_session`, `drop_refused_provider_session` and the pending-handoff table (`consume_pending_handoff`, `set_pending_handoff`, `delete_pending_handoff`).
`handoff_history.rs` is the whole `handoff-history.ts`: `read_handoff_history`, `has_earlier_chat`, `render_provider_handoff`, `render_routine_handoff`, `append_routine_digest`, `unsent_handoff`, `handoff_has_history`, `render_handoff_message`. UTF-16 lengths and the no-split-of-surrogate-pairs rule are kept.

### Drain scheduler (`drain_scheduler.rs`)
`DrainScheduler`: `may_drain`, `own_chat_hold`, `task_hold`, `channel_turn_limit`, `channel_turn_full`, `messaging_turn_active`, `awaits_endpoint_reload`, `schedule_drain`, `schedule_drains`, `retry_slot_waiters`, `hold_session_settings` and its release, `forget_agent`, `drain_agent`, `run_scheduled`. All hold reasons of `#heldBy` and the provider holds, the machine slots (`turn_slots.rs`) and the idle part of `drainLane`.
The TS microtask queue is a FIFO in Rust: a lane that passed its holds goes to the queue and `run_scheduled` runs it. The TS forks (`staleTurnSettlement`, `orphanedDeliveryRecovery`) become `Action`s for the host (`take_actions`, then `finish_settling_turn` / `finish_recovery`).

## Not done (stays in TS or needs a host)
Turn loop: nothing (no `Unsupported` branch is left; see Wave 2).
`backfillProviderHistory` and the six-hourly event compaction run in the host, not in `BootRecovery`: `codebot-agent-host` `engine_routes/backfill.rs` (AGENT-ENGINES, 2026-12-10), so a history read does not hold the agent engine. It reads `BootRecovery::history_unreadable(key)`.
Thread lifecycle: nothing. Its log lines (`logger.info`, `logger.warn`) are not ported; the `hooks.*` ports are.

## Needs from other owners (not done here)
- RT-A: add `pub mod boot_recovery; pub mod drain_scheduler; pub mod thread_lifecycle; pub mod turn_lifecycle;` to `crates/runtime/src/lib.rs` (already present in the working tree, but lib.rs also holds other workers' uncommitted lines, so RT-C did not commit it). `thread_lifecycle` needs `display_references` and `redaction` to be committed too.
- Host (core or shell): a production `TurnPorts` implementation. Notes: `conversation.ensureSnapshot` gets the external or the public thread id and must map external to public; `mailboxSync.syncDeliveryMessage` and `syncMailboxMessages` answer the edited snapshot (or null); `usage.collect` is a port (the TS code calls `collectProviderUsage`); `hooks.redactMcp` is NOT a port (Rust redacts with `Redactor`; the MCP token registration stays in the host).
- A TS bridge in `src/main/rust-bridge` (not RT-C's file) once the host exists; flag name suggestion `CODEBOT_RUST_TURNS`, off by default.

## How to test
```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test turn_lifecycle --test boot_recovery --test thread_lifecycle --test thread_start --test drain_scheduler --test start_delivery --test no_unsupported
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
```
Regenerate a fixture (needs bun at `~/.bun/bin/bun`, run from the repo root, each through the lock):
```
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-whole-turn.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-boot-recovery.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-handoff-history.ts'
~/Developer/heavy-lock.sh bash -c 'PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH ~/.bun/bin/bun crates/runtime/tools/record-thread-start.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-drain-scheduler.ts'
~/Developer/heavy-lock.sh bash -c '~/.bun/bin/bun crates/runtime/tools/record-start-delivery.ts'
```
No real model calls anywhere: the recorders use fakes only.

## Next steps
1. Record more whole-turn scenarios (agent-sender relay, quiet routine, task thread, channel, plan updates, finish-check poll, usage limit) and replace the `Unsupported` gates one by one.
2. Port `startDelivery` of the drain scheduler (largest remaining piece, about 600 lines of TS) and `settleUnstarted`.
3. The app side: send the `threads.*` calls to `runtime:threads.*` behind the flag, after the TS callers are asynchronous (see the decision in `rt-wire.md`). Then the host path does not build the TS `ThreadLifecycle`.
4. Write the production `TurnPorts` in the host and the TS bridge behind a flag.
