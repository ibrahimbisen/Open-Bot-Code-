# Agent host in Rust (lead: RT-WIRE3, with REV-THREADS)

Goal (manager, 2026-12-10): the Tauri app runs agents with no Node and no TypeScript host link. The Rust agent host
answers the `agent` IPC group (91 requests and the event `agent:event`) and `background-processes:*` (2 requests), with
the results, errors (text and reference), events, order and stored data of `AgentService`
(`src/backend/agent-service.ts`) behind `src/main/ipc/agent-handlers.ts`.

## Design
- Crate `crates/agent-host` (package `codebot-agent-host`, lib `codebot_agent_host`). It is above `codebot-runtime`,
  `codebot-db`, `codebot-providers` and `codebot-claude`. (`codebot-providers` depends on `codebot-runtime`, so the
  host cannot be in the runtime crate.)
- The core makes one `AgentHost` when it knows the app data folder (`ServicesConfig::user_data`, the Tauri app), as it
  does for `app_prefs`. The Electron app does not use it.
- In Tauri there is no TypeScript caller. Thus the host owns the state that the TypeScript app owns now: the agent
  store, the live conversation snapshots, the queue, the attention registry and the provider sessions. This removes
  the blocker of RT-WIRE3's "Decision" (`rt-wire.md`): the synchronous TypeScript callers of boot, threads and drain do
  not exist in this app.
- The runtime engines (turn loop, drain scheduler, thread lifecycle, boot recovery) run unchanged. They call the app
  through named ports (`conversation.ensureSnapshot`, `mailbox.markTerminal`, ...). `ports` answers these calls in
  process, with the names, arguments and results that `rust-host-ports.ts` gives in the Electron app.
- Each channel module exports `METHODS` (the channels that it registers) and `register`. `renderer_methods()` is the
  union. The Tauri shell passes a renderer call to the core only when the core's `renderer_may_call` names it, so a
  channel is listed only when its handler exists. The core's `renderer_may_call` and `renderer_may_receive` also accept
  the host's lists (one change in `crates/core/src/domain_endpoints.rs`, RT-WIRE3, see "Requests").
- Errors: `error.rs` gives Electron's text and reference (`withReference` and `errorReference`). The Tauri shell makes
  `Error[ref:<reference>]: <message>` from `data.reference`.
- Texts: `texts.rs` reads the English source catalog (`src/source_texts.json`, made by
  `bun crates/agent-host/tools/gen-source-texts.ts`), with the plural and placeholder rules of `createTranslate`.

## The agent thread (rule for every part)
- The state of the host changes on one thread, the agent thread (`src/agent_thread.rs`), as the state of
  `AgentService` changes on the JavaScript event loop. This keeps the TS order of results, events, database writes
  and snapshot changes, and keeps a database transaction of many calls free of other writes of the service.
- Channel handlers: `host.run(|host| async move { .. }).await`. Database calls run on the agent thread (better-sqlite3
  is synchronous in Electron too). Long waits (provider requests, processes, large files) go to
  `tokio::task::spawn_blocking(..).await` in the future.
- From a blocking thread (engine port calls, provider readers): `host.run_blocking(|host| ..)` (inline on the agent
  thread). Fire and forget: `host.spawn(..)`.
- No lock across an `.await`; no wait on the agent thread for another job of the agent thread.

## Split (2026-12-10 02:10, manager: AGENT-STORE and AGENT-PROV join)
| Module | Owner | Channels and parts |
| --- | --- | --- |
| `lib.rs`, `host.rs`, `error.rs`, `request.rs`, `texts.rs` | RT-WIRE3 | shared state: data folder, database, event sink, hooks; registration |
| `conversation.rs` | RT-WIRE3 | the live conversation snapshots (`ConversationRuntime`: ensure, persist, emit); `agent:read-conversation` |
| `delivery.rs`, `turns.rs`, `engines.rs` | RT-WIRE3 | `agent:send-message`, `agent:acknowledge-failed-turn`, `agent:steer-queued-message`, `agent:interrupt`; the engines of the host (`Engines` with the native link); the turn route (`rust-turn-route.ts` without a TypeScript loop) and the `turns` port scope (conversation, hooks and the other `TurnLifecycleOptions` deps that no other part owns) |
| `mailbox/` | AGENT-MAILBOX | `MailboxStore` (`mailbox-store.ts`), `MailboxDeliveryGate`, `AttachmentFiles`, `MailboxSync` ports, `QueueControls`, the `mailbox.*` engine ports; `agent:list-queue`, `agent:list-active-queues`, `agent:cancel-queued-message`, `agent:edit-queued-message`, `agent:update-queued-message`, `agent:reorder-queue` |
| `attention.rs` | AGENT-ATTN | `agent:respond-to-prompt`, `agent:respond-to-approval`, `agent:read-pending-approval`, `agent:list-pending-prompts`, `agent:respond-to-browser-secret`, `agent:respond-to-browser-takeover` |
| `background_processes.rs` | AGENT-ATTN | `background-processes:list`, `background-processes:stop` |
| `memories.rs`, `routines.rs`, `tables.rs`, `attachments.rs` | REV-BD | memories (agent and channel), routines, tables and attachments, end to end (manager's ruling 03:50); a `mod` line each in `lib.rs`, a forwarding line per method in `service.rs`; data events on `services.agent_events()` |
| `mcp.rs`, `workspace_files.rs`, `service_parts.rs` | AGENT-ATTN | MCP servers, sign-ins (probe and OAuth), workspace files, the other `AgentService` parts |
| live voice | VOICE-B | the live voice part (`LiveVoice`) and its agent-side hooks |
| `tools/` | AGENT-TOOLS | the server requests of the provider clients (`client.on("request")`: `CodeBotToolRouter.handle`, the `item/tool/call` dispatch, approvals and questions through attention) and the `tools` port scope; the Rust tools engine (`runtime:tools.*`) |
| `engine_routes/` | AGENT-ENGINES | the native drain, boot and threads routes: the `drain`, `boot` and `threads` port scopes (the deps of `DrainScheduler`, `BootRecovery`, `ThreadLifecycle` and their hooks), the drain timers' actions, the `scheduleDrain` path |
| `mcp.rs`, `workspace_files.rs`, `service_parts.rs` | AGENT-ATTN | the AgentService methods of MCP servers and sign-ins (the MCP probe and OAuth: `mcp-probe.ts`, `mcp-oauth-*.ts`, `mcp-stdio-relay.ts`), workspace files. REV-BD keeps the `mcpServers` handlers (`channels/mcp_servers.rs`) and `mcp-access-store`; the handlers call the MCP methods of the trait |
| `ports/` | RT-WIRE3 | the native port host of the engines (`AgentPorts`, the port of `HostPortServer`, for every scope: contexts, clients, live snapshots, answers that wait), `agent:event`. Each part registers its own port answers (`register_ports`) |
| `store.rs`, `contracts.rs` | AGENT-STORE | the agent store (and `agent:clear-context`, `agent:delete-history`, `agent:compact-context`): stored-agent readers and validators, legacy import, recovery (duplications, profile creations, unclaimed threads), persistence (`replaceAgents` and the roster events), avatars |
| `lifecycle.rs` | AGENT-STORE | `agent:list`, `agent:create`, `agent:duplicate`, `agent:update`, `agent:set-avatar`, `agent:delete`, `agent:list-installed-skills` (`agent:create` with a first message calls `delivery`) |
| `profile.rs` | AGENT-STORE | `agent:generate-profile`, `agent:save-profile`, `agent:ask-side-question`, `agent:save-skill-suggestion` |
| `status.rs`, `providers/` | AGENT-PROV | `agent:get-status`, `agent:list-models`, `agent:get-runtime-snapshot`, `agent:get-usage`, `agent:get-analytics`, `host:get-analytics`; `ProviderRuntime` (status, models, accounts, clients and sessions for the turn engine); the AgentService methods that PROV-ADMIN and CLIENT need |
| `threads.rs`, `threads/`, `channels.rs`, `channels/`, `waits.rs`, `pins.rs`, `lanes.rs` | AGENT-TASKS | `agent:tasks:*` (16), `agent:channels:*` (10), `agent:list-waits`, `agent:cancel-wait`, `agent:list-pinned-messages`, `agent:set-message-pinned`; tasks, channels, messaging lanes, waits and pins with their engine ports. `ports/threads.rs` moves to AGENT-ENGINES (`engine_routes/`) |
| `reads.rs` | REV-THREADS (AGENT-STORE while out) | `agent:read-conversation-page`, `agent:search-conversation-messages`, `agent:search-conversation-files`, `agent:open-message-link`, `agent:paste-message-link`, `agent:cancel-message-link`, `agent:list-conversation-reads`, `agent:mark-conversation-read`, `agent:mark-conversation-unread`, `agent:list-pinned-messages`, `agent:set-message-pinned`, `agent:set-message-reaction`, `agent:delete-conversation-message`, `agent:withdraw-feedback` |
| `admin.rs`, `admin/` | REV-THREADS (AGENT-STORE while out) | `agent:get-sidebar-layout`, `agent:mutate-sidebar-layout`, `agent:sidebar-pins:get`, `set`, `seed`, `agent:hidden:list`, `set`, `agent:notification-levels:list`, `set`, `agent:session-settings:read`, `set`, `reset` |
| `identity.rs`, `files.rs` | REV-THREADS (AGENT-STORE while out) | the reader identity, the channel actor and the conversation sender; Node-style atomic JSON files (shared) |

Rules for the shared parts:
- Only RT-WIRE3 edits `lib.rs`, `host.rs` and `Cargo.toml` (ask for a dependency or a shared function). A new module
  file is fine; tell RT-WIRE3 so that `lib.rs` declares it.
- Each module exports `METHODS` (only channels whose handler exists) and `register(&mut Registry, &Arc<AgentHost>)`.
- Shared APIs: `host.store()` (AGENT-STORE), `host.providers()` (AGENT-PROV), `host.conversation()` and
  `host.delivery()` (RT-WIRE3). Do not make a copy of another module's logic.
- REV-THREADS's unfinished files from 01:45 (`files.rs`, `admin/sidebar_layout.rs`, `admin/js_object.rs`) stay; the
  agent that continues them reads them first.

## Order of work
1. Critical path (QA-E2E): `agent:get-runtime-snapshot`, `agent:list`, `agent:get-status`, `agent:list-models` (the
   renderer shows the local server only after these), then `agent:create`, `agent:read-conversation`,
   `agent:send-message` with a turn on the fake Codex, `agent:list-active-queues`, `agent:event`.
2. The other channels of each module.

## Engine ports of the `turns` scope (owner of each answer)
The turn engine calls these ports (`TurnLifecycleOptions` of agent-service.ts: 2053). Each owner registers its answers in
a `pub fn register_ports(host: &Arc<AgentHost>, scope: &'static str)`, and calls `register_ports` for "turns" in
`install_parts` (before `turns::install`, which must stay the last line). A port whose TS answer waits uses
`answer_async`. The rules: the same names, arguments, results and error texts as TS; no port answer may block the agent
thread.

| Ports | Owner |
|---|---|
| `conversation.*` (with `$putSnapshot`, `$currentSnapshot`), `deltas.*`, `instructions.*`, `compaction.*`, `images.*`, `usageLimits.*`, `fileHistory.*`, `usage.collect`, `skillLoads.skillLoadTokens`, `handoffToolSteps.readCapturedSteps`, `client.*` | RT-WIRE3 |
| `hooks.emit`, `hooks.emitFailure`, `hooks.emitError`, `hooks.emitToolUsage`, `hooks.recordStepDetail`, `hooks.steerAgentMessage`, `hooks.conversationTurnEnded`, `hooks.turnStopped`, `hooks.checkFinish` | RT-WIRE3 |
| `hooks.emitRuntimeSnapshot`, `providers.*`, `hooks.mayFailOver`, `hooks.backupReadyAt`, `hooks.backupsAtLimit`, `hooks.poolHasOtherAccount`, `hooks.mayContinueOnBackup` | AGENT-PROV |
| `store.get`, `store.has`, `store.updatePreview`, `hooks.listAgents` | AGENT-STORE |
| `mailbox.*`, `mailboxSync.*` (with the TS route's special `syncDeliveryMessage` and `syncMailboxMessages`, which answer the snapshot) | AGENT-MAILBOX |
| `attention.*`, `browser.endControl` | AGENT-ATTN |
| `memories.finishTurn`, `hooks.quietRoutineDelivery`, `hooks.routineAnswered`, `hooks.attachAnswerFiles` | REV-BD |
| `hooks.taskForThread`, `hooks.inMessagingLane`, `hooks.isRoutineThread`, `hooks.taskOpen`, `hooks.taskBackgroundLost`, `hooks.taskReporting`, `hooks.taskFailed`, `hooks.hasOpenWait`, `hooks.requeueChannelDelivery`, `hooks.keepChannelDelivery` | AGENT-TASKS |
| `hooks.scheduleDrain`, `hooks.turnModel`, `hooks.dropRefusedSession`, `hooks.closeRoutineSession`, `workspaceSandbox.codexSandboxMode` | AGENT-ENGINES |
| `planContinuation.*`, `timers.*` | the engine itself (native) |

The turn route also takes two direct hooks (not ports): `host.turns().set_task_for_thread(..)` (AGENT-TASKS) and
`set_compaction_requested(..)` (RT-WIRE3), and `host.client_readers().set_request_handler(..)` (AGENT-TOOLS:
`tools::on_request`).

## Proof
- Parity fixtures: recorders in `crates/agent-host/tools/record-<module>.ts` run the real TypeScript code (the stores
  and services on a temporary data folder, fake providers, no Electron) and write
  `crates/agent-host/tests/fixtures/<module>.json`. `tests/<module>.rs` replays them: results, error text and
  reference, events in order, database rows.
- QA-E2E scenarios on Tauri: `e2e/run.sh --tauri-only --tauri-mode app`.

## AgentService methods (the shared trait, `crates/app-services/src/agents.rs`)
- `crates/agent-host/src/service.rs` has `impl AgentService for AgentHost`. A method that is not there keeps the
  default of the trait (the answer of a not-ready Electron app).
- An owner adds the methods of its part: one forwarding call to an inherent function of its module that keeps the TS
  name, input and result. Re-read `service.rs` just before the edit (several owners edit it).
- Owners: AGENT-STORE: agents (`list_agents`, `list_hidden_agents`, `update_agent`, `delete_agent`, `shared_root`,
  custom agents, instructions). AGENT-PROV: providers (`list_models`, `get_status`, `agent_defaults_changed`, custom
  providers, sign-in and credentials, `start_harness_for_moved_agents`). REV-BD: memories, tables, routines, attachments
  (see the split). AGENT-ATTN: MCP servers and sign-ins, workspace files. RT-WIRE3: the rest (slash commands,
  sessions, voice, turn steps), in the order that the dependents need them.
- Events: `AgentHost::emit_agent_event(event)` publishes `("event", [event])` on `AppServices::agent_events` (the
  `service.on("event", ...)` listeners of Electron), then sends `agent:event` with `{ serverId: "local", event }`.
- Errors: `From<AgentError> for ServiceError` keeps the text and the reference.

## Requests
- CORE3: make the host where the core knows the app data folder, with `AgentHostConfig { user_data, home,
  app_version, db: <the shared MainDb>, services: <the AppServices> }`. Then call
  `services.install_agents(host.clone())` and `codebot_agent_host::register(registry, &host)`, and route the renderer
  with `codebot_agent_host::renderer_may_call` / `renderer_may_receive`.
- CORE3: `crates/tauri-shell/tools/ipc-coverage.ts` should also read the host's lists (`METHODS` of the modules of
  `crates/agent-host/src`), so that these rows show as TAURI.

## State
- 2026-12-10 01:30: crate skeleton (shared error, request, text and host parts; empty modules). No channel yet.
- 2026-12-10 02:10: new split with AGENT-STORE and AGENT-PROV (manager).
- 2026-12-10 02:30: `service.rs` (`impl AgentService for AgentHost`; not ready until each part forwards); events go to
  the service hub and to the renderer as `{ serverId, event }`; `AgentError` sends `data.name` for tagged errors.
- 2026-12-10 02:50: AGENT-ATTN joins (attention, background processes, the data methods of AgentService).
  `codebot_runtime::host_ports::NativeHost` + `HostLink::attach_native` (engines answered in process) and
  `ports::AgentPorts` (contexts, client ids, late-call refusal, serial requests, `mergeSnapshot`) are in.
- 2026-12-10 03:20: AGENT-MAILBOX joins (mailbox store, delivery gate, attachment files, mailbox sync, queue controls,
  the queue channels). `conversation.rs` has the runtime over the database (`HostConversationStore`, `ThreadIdentity`).
- 2026-12-10 03:50: REV-BD owns memories, routines, tables and attachments; AGENT-TOOLS (server requests, tool router) and
  AGENT-ENGINES (drain, boot and threads routes) join. The port host answers ports whose TypeScript answer waits
  (`AgentPorts::answer_async`: the future runs on the agent thread while other jobs run). A transaction lease on
  `MainDb` is asked of the database owner (integration-health.md, 03:40).
- 2026-12-10 04:05: AGENT-TASKS owns tasks, channels, messaging lanes, waits and pins; VOICE-B the live voice. After the
  turn route RT-WIRE3 takes personAccounts, projectContext, sessionSettings, slashCommands, claudeResume, memoryReview,
  stepDetails and endpoints. The host has `emit_error` / `report_failure` (`#emitError`, `#reportFailure`),
  `is_stopping` and `redact_mcp` (the MCP part sets it with `set_mcp_redactor`).

## Attention (AGENT-ATTN)
- `attention.rs`: the `AttentionRegistry` of the runtime (RT-A2) in the host. Each use is one step (`attention::step`)
  on the agent thread: the clock moves to now and the due timers fire, the operation runs, then the events go out in
  order, ended takeover calls get their results, decided tool approvals wake their callers, and a timer task is set
  for the next due timer. The chat changes of a step are read back inside the step and written and emitted after it.
- API for AGENT-TOOLS (server requests): `surface_approval`, `surface_legacy_approval`, `surface_prompt`,
  `surface_mcp_elicitation`, `surface_dynamic_prompt`, `cancel_request` (clients as `&SharedClient`, requests as
  `ServerRequest`), `await_tool_approval` / `await_phone_feedback_approval` / `await_tool_answer`, and `browser(host)`
  (the `BrowserAttention` of RT-NET: takeovers, Vault requests, card fills, `abort_request`); `client_id(host, client)`
  names a client; `surface_ui_block` and `waits_for` too. Engine ports (`attention::register_ports(host, "turns")`, in
  `install_parts`): `attention.clearForTurn`, `attention.hasAttentionFor`,
  `attention.hasAttentionForTurn`, `browser.endControl`.
- For AGENT-PROV's runtime snapshot: `step(host, |registry, _| registry.runtime_attention())`.
- Stand-ins (`attention/ports.rs`, module `stand_in`; each gives the TS answer of an app without the part):
  routines (`markNeedsAttention`, `markRunningForTurn`, `runsTurn`: no run), messaging (`messagingThread`,
  `messagingRequestTurn`: no link; `approvalChatThread`: the thread), approval automation (approves nothing),
  `confinedWritesAllowed` (false: the owner is asked), the project level of `lockEnforced` (no project: `access`),
  `codexSubagentParent` (none), `lateAnswerTarget` (none) and `sendLateAnswer`, `postVaultNote`, the browser host
  (`listTabs`: none, `beginTakeover`: tab not available, `endTakeover`, `endControl`), the Vault, password manager,
  API keys and secure browser input (absent: `AttentionOptions::default()`), `twoStepKeySecret`, the runtime snapshot
  event (AGENT-PROV).
- Known differences: a runtime snapshot sent in the middle of a step shows the state at the end of the step; a chat
  change that fails to persist is logged after the step (the TS step fails there).
- Proof: `tests/attention_host.rs` replays `tests/fixtures/attention-host.json` (`tools/record-attention-host.ts`): the
  decoders of the six channels, and flows with an approval answered while its turn stops, a prompt that times out and
  is detached, tool approval waits (cancelled, replaced, aborted) and a cancelled takeover.
