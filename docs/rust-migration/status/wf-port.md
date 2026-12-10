# WF-PORT status (projects, routineResults, routineFeed)

Handoff written 2026-12-10 03:10, when the manager paused the work. Nothing is committed.

## Done

- **projects** (24 channels: 23 scoped and `projects:choose-folder`) are answered in Tauri:
  - Code: `crates/workflow-app/src/projects/*` and `crates/workflow-app/src/lib.rs`.
  - Core wiring: `crates/core/src/channels/projects.rs`. It forwards remote `projectEvent`.
  - Parity: `src/main/rust-bridge/projects-parity.test.ts` writes `crates/workflow-app/tests/projects/fixtures.json`, and `tests/projects_parity.rs` replays it. Both PASS.
  - Recorder fixes made this session:
    - The agent double fails like `AgentLifecycleFailed`.
    - The account ids are valid.
    - The provider-use file is loaded on start, as the app does.
- **routineResults** (5 channels):
  - Code: `crates/workflow-app/src/routine_results/{mod,store,links}.rs`.
  - Core wiring: `crates/core/src/channels/routine_results.rs`.
  - Added `RoutineResults::settled()` (doc-hidden, for tests).
- **routineFeed** (3 channels):
  - Code: `crates/workflow-app/src/routine_feed/{mod,ics,calendar,server}.rs`.
  - Core wiring: `crates/core/src/channels/routine_feed.rs`.

## In progress (not yet verified)

1. **Remote branches** (`routeToServer`), new this session:
   - `crates/workflow-app/src/projects/remote.rs` (new): `route`, `body` and `call`, plus the `ipc-projects.ts` guards. It has unit tests.
   - `projects::route` replaces the remote refusal. `projects::check` is now local-only.
   - `lib.rs` `project_call` sends non-local calls to `projects::remote::call`.
   - `routine_results::route` and `routine_results::remote`, with the decoders. `register` routes non-local calls.
   - `text.rs` has 2 new texts.
   - Not yet done: add the scoped channels to `GROUP.remote` in `crates/core/src/channels/projects.rs` (23) and `routine_results.rs` (`options`, `destination`, `set-destination`). Without this, the shell still refuses them first.
2. **routineResults parity**:
   - `src/main/rust-bridge/routine-results-parity.test.ts` (recorder; it covers the remote cases too) and `crates/workflow-app/tests/routine_results_parity.rs` (replay).
   - The fixtures are recorded. The replay has not yet been run against the latest fixtures.
3. **routineFeed parity**:
   - `src/main/rust-bridge/routine-feed-parity.test.ts` and `tests/routine_feed_parity.rs`.
   - Fixed: the recorder now uses `translateFor("en")`, and raw file text is port-labelled on both sides.
   - Next: rerecord, then replay. Job br4mfsdw6 was running this when the work paused.

Note: routineFeed replay: ics and documents PASS; the server test failed at `Replay::file` (unreadable file must give `{ text }`); fixed after the run, not rerun. Crate compiled at 03:10.

## Next steps, in order

1. Run `cargo test -p codebot-workflow-app --offline` (it includes the 3 parity tests). Fix any mismatches.
2. Make the `GROUP.remote` edits listed above, then run `cargo test -p codebot-core --offline -- channels`.
3. Run `bun crates/tauri-shell/tools/ipc-coverage.ts --write`.
4. Run clippy `-D warnings` on workflow-app and core. Then tsc, biome and vitest on the 3 recorder files.
5. Run `e2e/run.sh`.

## Open requests

- QA-E2E: `projects:create` answers "OpenBot Code is not ready." This comes from the not-ready `AgentService::create_project_agent` default. It waits for RT-WIRE3, who must install the agent service.
- RT-WIRE3 must also:
  - override `routine_run_turns` and `turn_answer`;
  - publish `"event"` on `agent_events`.
- MSG3: call `channels::routine_results::results(ctx).links.set_outbound(...)`.
