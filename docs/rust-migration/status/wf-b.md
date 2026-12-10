# WF-B: `workflows` IPC group (32 channels). Handoff, 2026-12-10

The split with WF-PORT is in integration-health.md, item 5. WF-B owns `workflows`. WF-PORT owns projects, routineResults and routineFeed.

## Done (compiles)
- `crates/workflow-app/src/workflows/`: 24 channels are answered in Rust. They are list, get, create, rename, setPaused, delete, save-graph, versions, version-graph, restore-version, runs, run, step-settings, rotate-webhook-secret, github-catalog/options/history, keep-picture, media-providers/credits/catalog/price, folders and folder-action.
- Fixes from the parity replay:
  - `store_error(code, msg)` now gives the TS reference `code/missing` or `code/refused`. The helpers are `missing_error` and `refused_error`.
  - `save_graph` sends `baseRevision` as an integer.
- Parity:
  - The TS recorder is `src/main/rust-bridge/workflows-parity.test.ts`. It still has a debug `throw` after the creates: remove it, then run tsc and biome.
  - The fixtures are in `crates/workflow-app/tests/workflows/fixtures.json`.
  - The replay is `crates/workflow-app/tests/workflows_parity.rs`. The last run passed step 41 and failed at step 42 (save-graph) on the `baseRevision` bug. That bug is now fixed but not re-run.
- `crates/app-services/src/agents.rs` (RT-WIRE3 file) has new AgentService methods with not-ready defaults: enqueue_routine_handoff, workflow_attachment_path, choose_workflow_model, generate_workflow_text, generate_workflow_media, size_workflow_picture and post_workflow_channel_note. These are not compile-checked yet.
- `service.rs`: the Workflows fields and helpers are now `pub(super)`, ready for engine.rs.

## In progress (NOT declared in mod.rs, so not compiled)
- `workflows/outputs.rs`: the chat and GitHub output plans. It needs `codebot-runtime = { path = "../runtime" }` in workflow-app's Cargo.toml for `extract_json_object`.
- `workflows/media.rs`: the media model and specs.
- `workflows/github_engine.rs`: the GitHub store functions the engine needs: runItem, runOpen, botRunsSince, runWrite, action, start/finish/dropAction, waiting, waitingWorkflows and endWaiting(Write). Move them into github.rs.

## Next steps, in order
1. Declare outputs, media and github_engine (merge it into github.rs). Add the codebot-runtime dependency, then run `cargo check -p codebot-workflow-app` and `-p codebot-app-services`.
2. Re-run `cargo test -p codebot-workflow-app --test workflows_parity` and fix the remaining differences. Then run clippy with `-D warnings`.
3. Write `engine.rs`, porting workflows.ts lines 455-1600 and 1689-2400.
   - Channel entry points: begin, startRun, runStep, stopStep, stopRun, retryStep, decide, githubLastEvent.
   - Run passes: advance through `codebot_workflows::plan::plan` (applyPlanOp, then the dispatches, then finishPlannedPass), execute and the step workers.
   - Background work: the coalesced sweep and its notice subscription (`agent_events` "event": turn-completed, queue-changed, agents-changed), startWaiting/beginGitHub, `working()` and `close()`.
   - Add an `Engine` field on Workflows: the working JoinHandles and the semaphores (1, credit 4, subscription 2).
   - Add a late-bound `WorkflowMessaging` hook (connectionOn, post, discord/telegram/slackSend) and extend `WorkflowGitHub` (app slug, api options, attachFiles, change, recentEvents).
   - Publish notices on a Workflows `Events` hub. Publish runEnded as `agent_events().publish("workflowRun", [end])`.
   - Note: TS githubLastEvent leaves out the gh run write on the Rust-DB path. Port the intended write.
4. export-file: workflow-file-export.ts with the save dialog.
5. Add the 8 channels to METHODS and to the core `GROUP.requests`. Run `bun crates/tauri-shell/tools/ipc-coverage.ts --write`.

## Open requests
- RT-WIRE3: implement the new AgentService workflow methods. The agent host must call `sweep()` after it starts.
- MSG3/CONN: bind `set_github` and the coming WorkflowMessaging hook.
- HOSTADMIN: set_timezone is done. It is not verified until core compiles.
