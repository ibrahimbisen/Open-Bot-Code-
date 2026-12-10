# Host settings (`hostAdmin` IPC group, `crates/host-admin`)

Owner: HOSTADMIN. Electron: `src/main/ipc/host-admin-handlers.ts` and the stores that `application-services.ts` gives
it. The group has 56 requests. All are scoped to a server (`{ serverId, payload }`): `local` is this computer, and
any other id goes to that server through the shared `RemoteServers`.

## Where the code is

| Part | TypeScript | Rust |
| --- | --- | --- |
| Handlers, local and remote branches | `ipc/host-admin-handlers.ts`, `ipc/scoped-handler.ts` | `handlers.rs`, `remote.rs`, `decoders.rs` |
| The host preference stores (timezone, turn limits, personality, agent memory limit, memory review, skill learning, browsing memory, machine alerts, prompt cache, Claude user setup, Claude Chrome, cache expiry compaction, Claude compact window, advanced features, browser switch, browser tab limit) | `*-preference-store.ts`, `machine-alerts.ts` (the store), `preference-file.ts` | `settings.rs`, `store.rs`, `files.rs` |
| Signal home | `host-signal-home.ts` | `signal_home.rs` |
| Voice model of the host | `host-voice-model.ts` | `voice.rs` (port `VoiceModels`) |
| Provider variables and provider instances | `provider-environment-store.ts`, `provider-instance-store.ts` | `providers.rs` (port `ProviderSecrets`) |
| Hidden models and model names | `model-visibility.ts`, `model-names.ts`, `ipc-model-visibility.ts` | `models.rs` |
| Model picker (`ModelReleaseCatalog`, `picker`, `listings`, `kept`) | `model-visibility.ts` | `picker.rs` (`HostAdmin::model_picker`, `model_listings`, `kept_models`) |
| Machine alert monitor (checks, alerts, `setAlerts` reset, `pending`) | `machine-alerts.ts` (`MachineAlertMonitor`) | `machine_alerts.rs` (`HostAdmin::machine_alerts()`) |
| Agent access and the server audit log | `agent-access-store.ts`, `server-audit-store.ts`, `ipc-agent-access.ts`, `ipc-server-audit.ts` | `access.rs` |
| Host identity input | `ipc/server-inputs.ts`, `withLocalHostSummary` | `identity.rs` |
| `errorReference`, `sourceText` | `packages/user-errors`, `packages/i18n` | `reference.rs`, `texts.rs`, `fail.rs` |
| Group module | `index.ts` (the wiring) | `crates/core/src/channels/host_admin.rs` |

One `HostAdmin` per app: `codebot_core::channels::host_admin::host_admin(context)` (`context.shared`). The Team API
of the host must use its objects (`stores()`, `models()`, `access()`, `audit()`, `provider_environment()`,
`provider_instances()`, `set_agent_memory_limit`, `set_agent_access`): one writer per file, as in Electron. The agent
memory limit is the store of `AppPreferences` (`app:get-agent-memory-limit` reads the same value).

## Services of other owners

Each is a trait with the answer of an Electron app in which that service has nothing to do, until the owner installs
the real one.

| Need | Trait and install | Owner |
| --- | --- | --- |
| Host identity, key rotation, team server id, members, API online, signal home | `codebot_app_services::HostService` | SRV2 |
| Remote branches (`request_decoded`, `supports_capability`, `list`, `refresh_identity`, `apply_appearance`) | `codebot_app_services::RemoteServers` | SRV1 |
| Agents, models, provider status, change notices, `add_provider_instance` | `codebot_app_services::AgentService` | RT-WIRE3 |
| Signal homes of the account | `CentralAuth::list_remote_signal_homes` | AUTH |
| Voice models | `codebot_host_admin::voice::VoiceModels`: installed by the `voice` group (`install_voice`, adapter `HostVoice` over `voice.dictation` in `channels/host_admin.rs`; the download race listens to `voice:model-status` through `voice_model_statuses`) | VOICE, HOSTADMIN |
| Sensitive provider variables | `codebot_host_admin::ports::ProviderSecrets` (`installed()` is `true` in the real store), installed by `provider_admin(context)` with `set_secrets`. Without a store, a change that would delete a stored value is refused before the file is written (RP-010) | PROV-ADMIN |
| Browser `closeAll`, `applyAgentTabLimit` | `ports::BrowserControl`, `set_browser` | BROWSER-PORT |
| User browsing log `clear` | `ports::UserBrowsing`; default `browsing::BrowsingStepsFile` (the load rules of `readVersionedJsonFile`, then the file and its write path are removed; RP-011). The owner of a Rust `UserBrowsingLog` replaces it with `set_user_browsing` | BROWSER-PORT |
| Automatic turn limit of server mode | `ports::HostMemory`, `set_host_memory` | none in the desktop app (`null`) |
| Machine readings of the alert monitor (`MachineMetricsSampler.read()`) | `machine_alerts::MachineMetrics`; the app calls `host_admin(context).machine_alerts().start(metrics)` | whoever ports `machine-metrics.ts` (CORE3 or SRV2) |
| Saved custom providers of the picker (`customProviders.list()`) | `ports::CustomEndpoints`, `set_custom_endpoints` | PROV-ADMIN |
| Per member stores of the host (`HostPorts.members`) | `channels/host_admin.rs` `member_stores(context)` implements `codebot_host::ports::MemberStores` | SRV2 passes it to `HostApp` |

## Other services that read the host settings

- Workflow schedules: `channels/host_admin.rs` binds `workflows::shared(context).set_timezone` to
  `HostAdmin::timezone()` (`serverTimezone.effective()`).
- Routines, the agent host and the other users of `serverTimezone.effective()` in application-services.ts: use
  `host_admin(context).timezone()`.

## Tests

- `tests/parity.rs`: the Electron handlers, recorded by `tools/record-host-admin.ts` (cases in
  `tools/host-admin-cases.ts`) into `tests/fixtures/host-admin-cases.json` and `member-audit-cases.json`, replayed
  against `HostAdmin` with the same fakes: answers, errors with references, calls to the other services in order,
  events, and the files at the end. Record again (repository root):
  `~/Developer/heavy-lock.sh ~/.bun/bin/bun --preload ./crates/host-admin/tools/electron-stub.ts crates/host-admin/tools/record-host-admin.ts`.
- `tests/qa_review_host_admin.rs` (REVIEW-PORT RP-010, RP-011) and `crates/core/tests/qa_review_host_admin_wiring.rs`
  (RP-012).
- Unit tests in each module (stores, decoders, references, access and audit, browsing steps file).

## Handoff (2026-12-10, new session)

Done:
- All 56 `host-admin:*` rows are TAURI (core `channels/host_admin.rs`, all in `requests` and `remote`).
- Parity: `tests/parity.rs` runs to the end and passes (23 recorded Electron cases cover all 56 channels, local and
  remote; plus the member audit cases). The 2 differences found (no `errorReference` from the message: `errno/EACCES`,
  `http/503`) are fixed in `HostAdmin::call` (the `withReference` rule of trusted-ipc.ts).
- New: `picker.rs` (the `ModelVisibility` picker with `ModelReleaseCatalog`, `listings`, `kept`; AGENT-PROV ask), with
  `tests/picker_parity.rs` over `fixtures/model-picker-cases.json` (5 cases recorded from TS by
  `tools/record-model-picker.ts`).
- New: `machine_alerts.rs` (`MachineAlertMonitor`: checks, repeat, clear margin, CPU readings, recipient, `pending`,
  and the reset of active alerts in `setAlerts`, which `set-machine-alerts` now uses).
- New: `member_stores(context)` in `channels/host_admin.rs` (SRV2's `MemberStores` over the access and audit stores).
- All host preference stores of the group are Rust; no TS store of this group is left.

Not committed: the pre-commit hook fails on another stream's file (`BrowserLiveView.tsx`, see integration-health) and
`--no-verify` was refused here. Commit with
`git commit -m "rust: hostadmin: ..." -- crates/host-admin crates/core/src/channels/host_admin.rs docs/rust-migration/status/hostadmin.md`
once the hook passes.

Next steps, in order:
1. Commit (above).
2. When SRV2 takes `member_stores`, PROV-ADMIN installs `CustomEndpoints`, and the agent host is wired in the core,
   check the adapter of `codebot_agent_host::providers::ModelVisibility` (integration-health, HOSTADMIN section).
3. Start `machine_alerts().start(metrics)` when someone ports `MachineMetricsSampler`.

Tests (repository root, `. $OBC/tools/env.sh` first):
- `$OBC/tools/heavy.sh cargo test -p codebot-host-admin --offline --no-fail-fast` (39 unit, parity 2, picker parity 1,
  qa_review 2).
- `$OBC/tools/heavy.sh cargo clippy -p codebot-host-admin --all-targets --offline -- -D warnings`.
- `$OBC/tools/heavy.sh cargo test -p codebot-core --offline --test qa_review_host_admin_wiring`.
- Record again: `$OBC/tools/heavy.sh bun --preload ./crates/host-admin/tools/electron-stub.ts
  crates/host-admin/tools/record-host-admin.ts` (and `record-model-picker.ts`).

Open requests to other agents (integration-health.md, "HOSTADMIN (new session)"):
- SRV2: pass `member_stores(context)` as `HostPorts.members`.
- AGENT-PROV / RT-WIRE3 / CORE3: the `ModelVisibility` adapter and `set_model_visibility`.
- PROV-ADMIN: `set_custom_endpoints`.
- CORE3: the `hostAdmin` note of `ipc-coverage.ts`.
- From before: SRV1 (`request_decoded`, `refresh_identity`, `apply_appearance`), RT-WIRE3 (`AgentService` methods),
  AUTH (`list_remote_signal_homes`), BROWSER-PORT (`BrowserControl`, `UserBrowsingLog`).
