# AGENT-PROV handoff (2026-12-10)

Owner: AGENT-PROV (the agent-facing provider runtime in `crates/agent-host`). Lead: RT-WIRE3 (`agent-host.md`).

## Done (in `crates/agent-host/src/`)

- `providers/runtime.rs` `ProviderRuntime`: status, models, start, restart and backoff, exits, reloads after credential
  and custom-provider changes, engine clients. New in this session:
  - `ProviderRuntimeOptions.io` and `ProviderRuntimeOptions.development_defaults`;
  - `next_reader_event`, `runtime_client`, `describe_client` (a lock-free registry of client handles);
  - `has_provider_key`, `own_sign_in_uses_key`, `provider_busy`;
  - `set_pool_in_use`, `pool_in_use`, `read_pool_usage` (a no-op);
  - `failover_state`, `set_model_visibility`, `model_visibility`;
  - `account_models(provider, account_id)`.
- `providers/client.rs`:
  - `RuntimeClient` gained the defaulted members `read_history`, `wakes_after_background_work`,
    `wake_after_lost_work` and `session_mcp_server_name`;
  - the Codex `read_history` is implemented, with the `UNREADABLE_HISTORY` prefix for a line that is too long and for a
    missing rollout;
  - request cancellations are ordered (`ReaderEvent`), and `BLOCKED_CALL` is guarded.
- `providers/ports.rs`: the 17 `providers.*` ports, `hooks.signInWait`, `hooks.emitRuntimeSnapshot` and the 5 failover
  hooks.
- `providers/failover.rs`:
  - backups, pools, readiness and the haiku note (`note_haiku_skipped`, `forget_haiku_skipped`);
  - `read_pool_when_stale`, `refresh_pool_in_use` and `has_waiting_work`;
  - `pool_pick` now takes `open_only`.
- `providers/sign_in_waits.rs`.
- `providers/model_choice.rs`:
  - `creation_model`, `starting_choice`, `runnable_starting_choice`, `development_starting_model` and
    `model_unavailable_error`;
  - `new_agent_model_update`: the decision of `#assignNewAgentModel`. The caller writes the update.
- `providers/service.rs` and the forwards in `service.rs`: `list_models`, `get_status`,
  `reload_custom_provider_config`, `change_provider_credential`, `clear_provider_credential`, `refresh_provider`,
  `project_providers_on` and `provider_globally_on`.
- `status.rs`: the channels `agent:get-status`, `agent:get-runtime-snapshot` and `agent:list-models`;
  `emit_runtime_snapshot`.
- Parity: `tools/record-model-choice.ts` produces `tests/fixtures/model-choice.json` (2,685 cases), which
  `tests/model_choice.rs` replays. The fixture is recorded, but the test has not been run yet.

## In progress (compiles: `cargo check -p codebot-agent-host` passed at wrap-up; clippy and tests not run)

- `providers/agent_update.rs` is new and is a full port of `#applyAgentUpdate`. It includes:
  - `settle_stale_task_turns`, `account_pin`, `append_model_switch_marker`, `with_account_model`;
  - `standing_profile_changed`, `idle_refusal` and `validate`.
- Nothing of it is tested yet. If it must be taken out, remove `pub mod agent_update;` from `providers/mod.rs`.

## Next steps, in order

1. Make `cargo check`, `cargo clippy -D warnings` and `cargo test -p codebot-agent-host --test model_choice` pass,
   including the unit tests in `model_choice.rs`, `agent_update.rs` and `failover.rs`.
2. Tell AGENT-STORE the paths: `providers::model_choice::new_agent_model_update`,
   `providers::agent_update::{apply_agent_update, with_account_model}`.
3. Tell AGENT-ENGINES: `failover::agent_models` is pub, along with `read_pool_when_stale`, `refresh_pool_in_use`,
   `note_haiku_skipped`, `forget_haiku_skipped` and `has_waiting_work`. Also `ProviderRuntime::set_pool_in_use` and
   `describe_client`, and that `pool_pick` now has `open_only`.
4. Tell RT-WIRE3 that the 4 `RuntimeClient` members have landed and that `UNREADABLE_HISTORY` and `NO_HISTORY_READER`
   are re-exported from `providers`.
5. `agent:get-usage`, `agent:get-analytics` and `host:get-analytics` (`codebot-db` has no `usage.read`).
6. `update_provider_cli` (TS `#updateProviderCliWhenIdle` / `#updateProviderCli`), the provider accounts and pools,
   and the sign-in flows.
7. A runtime parity recorder (`record-providers.ts`, a fake CLI), and QA-E2E.

## Open requests to other agents (also in `integration-health.md`)

- HOSTADMIN: implement `providers::ModelVisibility` (`picker`, `named`, `hidden_in`, `model_name`).
- CORE3 / RT-WIRE3: call `set_model_visibility` at startup, and set `ProviderRuntimeOptions.development_defaults`.
- AGENT-TASKS: `channels::owns_waiting_work`, `channels::note_model_switch`, `contextThreadsForAgent` and
  `channels.wake`. Each is a no-op seam in `failover.rs` and `agent_update.rs`.
- RT-WIRE3: `readWorkSteps` / `saveWorkSteps` of the thread lifecycle (a seam in `agent_update.rs`), and
  `refreshAllAgentRuntimes` (which belongs to the threads, not to me).
