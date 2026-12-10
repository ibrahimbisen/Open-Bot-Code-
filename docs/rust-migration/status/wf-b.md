# WF-B: `workflows` IPC group (32 channels) and the run engine. Handoff, 2026-12-10

The split with WF-PORT is in integration-health.md, item 5. WF-B owns `workflows`. WF-PORT owns projects,
routineResults and routineFeed.

## Done
- `crates/workflow-app/src/workflows/`: 31 of 32 channels are answered in Rust. New this round: start-run, run-step,
  stop-step, stop-run, retry-step, decide and github-run-last-event. Missing: `workflows:export-file`.
- `engine.rs`: the run engine (port of `src/backend/workflows/workflows.ts`): begin/startRun, runStep, stopStep,
  stopRun, retryStep, decide, githubLastEvent; `advance` through `codebot_workflows::plan::plan`; the step workers
  (trigger, prompt, agent hand-off, condition check, model/media generation, approval, outputs: notify, channel,
  chat note, Discord/Telegram/Slack, GitHub); the coalesced `sweep()`; `start()` (listens to the agent events
  turn-completed, queue-changed, agents-changed); `close()`; `working()`. Semaphores: generation 1, credit media 4,
  subscription media 2. Notices go out on `Workflows::notices()` ("notice"); the run end as
  `agent_events().publish("workflowRun", [end])`.
- Late-bound hooks: `set_messaging(Arc<dyn WorkflowMessaging>)`; `WorkflowGitHub` gained `api`, `app_slug`,
  `attach_files`, `change`, `recent_events` (not-connected defaults).
- `remote.rs`: the other-server branch of all 31 channels (RP-013): capabilities, routes, `error.workflow.serverTooOld`,
  and the decoders of `packages/team-client/src/workflow-decoding.ts`. The core group lists them in `remote`.
- `outputs.rs`, `media.rs` declared; `github_engine.rs` merged into `github.rs`. `extract_json_object` is ported
  locally (no new crate dependency).
- `crates/workflows/src/plan.rs`: `answer_gap_text` and `step_input` are public for the engine.
- Parity: the recorder `src/main/rust-bridge/workflows-parity.test.ts` now has an engine scenario (runs, agent
  hand-offs, sweeps, approvals, stop, retry, solo steps, GitHub refusal). The FOREIGN KEY failure is gone; ids are
  counters on both sides (`createId` in TS, `workflows::set_test_ids(true)` in Rust), so rows of one millisecond keep
  their order. Fixtures rewritten.

- For SRV2: `Workflows::workflow_of(run_id, step_id)` and `Workflows::list_with_graphs()`.
- Results 2026-12-10 06:00: `cargo test -p codebot-workflow-app` all pass (lib 49, replay 1 = 198 recorded steps
  incl. the engine scenario, others 6). Clippy `-D warnings`: clean on `workflows/` (the crate still fails on
  WF-PORT's `projects/service.rs:353,370` and `routine_results/mod.rs:663`). The recorder vitest passes 3 runs in a
  row. `codebot-workflows`: zone/local_time/qa_schedule Casablanca tests fail (tz data, not WF-B code).
- Coverage: the dry run counted 886 TAURI; `--write` stopped on `channels/host_team_routes.rs` (no `GROUP`, SRV2).

## How to run the tests
- TS recorder: `$OBC/tools/heavy.sh node_modules/.bin/vitest run src/main/rust-bridge/workflows-parity.test.ts`
  (rewrite fixtures with `CODEBOT_WRITE_WORKFLOWS_FIXTURES=1`).
- Rust: `$OBC/tools/heavy.sh cargo test -p codebot-workflow-app -p codebot-workflows --offline` (the replay is
  `--test workflows_parity`). Clippy: `cargo clippy -p codebot-workflow-app -p codebot-workflows --all-targets -- -D warnings`.

## Next steps
1. `workflows:export-file`: port `encodeWorkflowFile`/`fillWorkflowFileExport` (`packages/contracts/src/ipc-workflow-file.ts`),
   `workflow-file-export.ts` and the save dialog (needs a shell save-dialog port), plus its remote branch
   (`workflows-portable-v1`, `decodeRemoteWorkflowFileExport`, attachment download).
2. Engine parity beyond the scenario: model/media generation, chat and GitHub outputs, GitHub waiting/chain limits
   (need recorded doubles for generateText, media, post, githubApi).
3. Remote: a replay test with a fake `RemoteServers` (only unit tests of the decoders now).
4. Routine scheduler caller (`workflows:scheduler.*`) and the webhook verify/sign call sites in the host events
   service: not started (they sit in the host/events code, SRV2's area; see p4-workflows.md item 1).

## Open problems
- Not ported: redaction of step errors (TS `redactSecrets`; needs the runtime crate, Cargo.lock is CORE3's).
- `workflows:folder-action` for another server sends the payload as given (TS sends the parsed action).
- `crates/core` changes (`channels/workflows.rs`: 7 channels, `start()`, `remote`) are not compile-checked:
  `codebot-providers` does not build (`acp_subagents.rs:23`, not WF-B).
- The replay compares the notices in their own order: the recorder runs the TS pass (`rustPlanner: null`), the Rust
  engine the planned pass, which sends notices after the plan's writes.

## Open requests (also in integration-health.md, 05:20)
- RT-WIRE3: implement the AgentService workflow methods; the agent host calls `workflows.sweep()` once after start.
- MSG3/CONN: bind `set_messaging` and the extended `WorkflowGitHub`.
- CORE3 (shell): show `notices()` as desktop notifications.
