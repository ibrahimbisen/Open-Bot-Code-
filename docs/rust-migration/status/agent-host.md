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

## Split (2026-12-10 02:10, manager: AGENT-STORE and AGENT-PROV join)
| Module | Owner | Channels and parts |
| --- | --- | --- |
| `lib.rs`, `host.rs`, `error.rs`, `request.rs`, `texts.rs` | RT-WIRE3 | shared state: data folder, database, event sink, hooks; registration |
| `conversation.rs` | RT-WIRE3 | the live conversation snapshots (`ConversationRuntime`: ensure, persist, emit); `agent:read-conversation` |
| `delivery.rs` | RT-WIRE3 | `agent:send-message`, `agent:list-queue`, `agent:list-active-queues`, `agent:list-waits`, `agent:cancel-wait`, `agent:acknowledge-failed-turn`, `agent:cancel-queued-message`, `agent:steer-queued-message`, `agent:edit-queued-message`, `agent:update-queued-message`, `agent:reorder-queue`, `agent:interrupt` |
| `attention.rs` | RT-WIRE3 (or a fourth agent) | `agent:respond-to-prompt`, `agent:respond-to-approval`, `agent:read-pending-approval`, `agent:list-pending-prompts`, `agent:respond-to-browser-secret`, `agent:respond-to-browser-takeover` |
| `background_processes.rs` | RT-WIRE3 (or a fourth agent) | `background-processes:list`, `background-processes:stop` |
| `ports/` | RT-WIRE3 | the native port host of the engines (turns, drain, boot scopes), the turn engine wiring, `agent:event` |
| `store.rs`, `contracts.rs` | AGENT-STORE | the agent store: stored-agent readers and validators, legacy import, recovery (duplications, profile creations, unclaimed threads), persistence (`replaceAgents` and the roster events), avatars |
| `lifecycle.rs` | AGENT-STORE | `agent:list`, `agent:create`, `agent:duplicate`, `agent:update`, `agent:set-avatar`, `agent:delete`, `agent:list-installed-skills` (`agent:create` with a first message calls `delivery`) |
| `profile.rs` | AGENT-STORE | `agent:generate-profile`, `agent:save-profile`, `agent:ask-side-question`, `agent:save-skill-suggestion` |
| `status.rs`, `providers/` | AGENT-PROV | `agent:get-status`, `agent:list-models`, `agent:get-runtime-snapshot`, `agent:get-usage`, `agent:get-analytics`, `host:get-analytics`; `ProviderRuntime` (status, models, accounts, clients and sessions for the turn engine); the AgentService methods that PROV-ADMIN and CLIENT need |
| `threads.rs`, `ports/threads.rs` | REV-THREADS (AGENT-STORE while REV-THREADS is out) | `agent:tasks:*` (16), `agent:clear-context`, `agent:delete-history`, `agent:compact-context`; the engines' `threads` scope |
| `channels.rs` | REV-THREADS (AGENT-STORE while out) | `agent:channels:*` (10) |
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
  providers, sign-in and credentials, `start_harness_for_moved_agents`). RT-WIRE3: the rest (slash commands, sessions,
  voice, MCP servers, attachments, workspace files, turn steps, memories, tables, routines), in the order that the
  dependents need them.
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
