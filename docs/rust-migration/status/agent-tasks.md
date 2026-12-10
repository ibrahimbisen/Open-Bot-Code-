# AGENT-TASKS status (handoff)

Owner: AGENT-TASKS (under RT-WIRE3, crate `crates/agent-host`). Scope: tasks and task threads, channels and
messaging lanes, waits, message pins, their renderer channels and engine host ports.

## Done (compiles; last `cargo check -p codebot-agent-host --tests` clean before the pause)

- `src/threads.rs` + `src/threads/{store,tasks,service,inputs,renderer,ports,deps}.rs`: AgentTasks, AgentThreadStore,
  the task methods of AgentService, the 16 `agent:tasks:*` channels, the `tasks.event` stage of `#emit`, the engine
  ports (`threads::register_ports(host, "turns"|"drain"|"boot"|"threads")`), the AgentService trait forwards in
  `src/service.rs` (section "tasks (AGENT-TASKS)").
- `threads::Clock`: manual mode for tests (`use_manual`, `set_now`, `fire_next`, `sleep`, `timeout`); the progress
  timer (150 ms) and the close-task wait (15 s) use it.
- `threads::fork(host, |host| async {..})`: `Effect.forkIn(..., { startImmediately: true })`.
- `src/waits.rs` (`agent:list-waits`, `agent:cancel-wait`, wait tools, `has_open_wait`), `src/pins.rs`
  (`agent:list-pinned-messages`, `agent:set-message-pinned`, `set_by_agent`, `find_by_quote`).
- `deps.rs`: `schedule_drain` -> `host.schedule_drain`; `end_plan_continuation`, `task_hold` ->
  `engine_routes::drain::*` (AGENT-ENGINES).
- Recorder `tools/record-agent-tasks.ts` -> `tests/fixtures/agent-tasks.json` (8 scenarios: lifecycle, events, pages
  and branches, tools, waits, pins + restart, pin limit, races). Run: `~/Developer/heavy-lock.sh ~/.bun/bin/bun
  crates/agent-host/tools/record-agent-tasks.ts`.

## In progress

- Replay test `tests/pending/agent_tasks.rs`: written, NOT yet compiled or run. It is parked under `tests/pending/`
  (cargo does not build it). Next: move it to `tests/agent_tasks.rs`, `cargo test -p codebot-agent-host --test
  agent_tasks`, fix compile errors, then fix each step mismatch in the Rust code (not in the fixture).
  Possible gaps: `end_plan_continuation` through the drain queue may fail with notReady in a test host (the recorder
  has no drain); events that Rust emits and TS does not (for example `conversation`).

## Next steps, in order

1. Green the replay test (above); then `cargo clippy -p codebot-agent-host --all-targets -- -D warnings`.
2. Channels: `ChannelService` (channel-service.ts 4117 lines) + channel-store/history/management (~3600 lines),
   the 10 `agent:channels:*` channels, the `channels.*` ports, `hooks.executionThreads`, `options.channelThread`,
   `hooks.requeueChannelDelivery`, `keepChannelDelivery`; install the `channels` stage before `tasks` in `#emit`.
   SQL exists in `codebot_db::{channels, channel_writes, channel_memory}`. Too big for one agent pass: split the
   dispatch engine (wake/prepare/accepted/event/tool/steer) from the renderer channels.
3. Lanes: `MessagingThreads` (src/backend/messaging/messaging-threads.ts, 1077 lines), the `messaging.*` ports,
   `hooks.deliverySettled`; a `lanes` field in host.rs; install order channels, lanes, threads.
4. Switch `threads/deps.rs` stubs when the parts land: mailbox (AGENT-MAILBOX, gate `mailbox-wip`; API list in its
   message: `host.mailbox().with(|m| ..)`, set `set_task_open`, `sync_state().set_thread_requests_changed`,
   `queue_state().set_channel_assignment`), reader and conversationSender (AGENT-STORE), routines
   `owns_routine`/`has_routine` (REV-BD).
5. `deps::forget_execution_thread` does only the conversation forget; TS `#forgetExecutionThread` also releases
   provider sessions, deletes session files, unbinds/unloads threads, ends compaction, forgets fileHistory and
   stepDetails (ask RT-WIRE3 for the owners).

## Open requests to other agents

- AGENT-MAILBOX: tell AGENT-TASKS when the `mailbox-wip` gate is gone.
- RT-WIRE3: owners for the parts of `#forgetExecutionThread` (step 5).
