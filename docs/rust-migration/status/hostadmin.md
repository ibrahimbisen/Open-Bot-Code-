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
| Hidden models and model names | `model-visibility.ts` (not the picker), `model-names.ts`, `ipc-model-visibility.ts` | `models.rs` |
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
| Machine alert monitor (the checks, and the reset of active alerts after `setAlerts`) | not ported; the store is `stores().machine_alerts` | whoever ports `machine-alerts.ts` |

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

## Handoff (2026-12-10 03:10, work paused)

Done:
- All 56 `host-admin:*` rows are TAURI. `crates/core/src/channels/host_admin.rs` registers them, with all 56 in `requests` and `remote`, and the event `app:agent-memory-limit`.
- The stores, the access and audit stores, the provider settings, models, signal home, voice and identity are in `crates/host-admin`. clippy `-D warnings` (with tests) is clean. The unit tests and `qa_review_host_admin.rs` pass.
- REVIEW-PORT RP-010, RP-011 and RP-012 are fixed: the tests are un-ignored and pass, and the rows in `review-port.md` say "Fixed".
- The workflow timezone is bound (WF-B ask 4).
- PROV-ADMIN installs `ProviderSecrets` (with `installed()` true). The `voice` group installs `VoiceModels` (2 lines in `channels/voice.rs`, agreed with VOICE).
- The fixtures are recorded: `tests/fixtures/host-admin-cases.json` (23 cases) and `member-audit-cases.json`.

In progress:
- `tests/parity.rs` (`the_recorded_electron_cases`, `the_recorded_member_audit_changes`) has never run to the end. The run was stopped at the pause.

Next steps, in order:
1. `~/Developer/heavy-lock.sh cargo test -p codebot-host-admin --offline --test parity`. Fix each difference in the Rust code, not in the fixtures, unless the fake differs from `tools/record-host-admin.ts`.
2. `git add crates/host-admin/tests/fixtures/*.json`.
3. Run clippy `-D warnings` on `codebot-core` when `codebot-connectors` compiles again (CONN's crate was red at 03:05). Then run `cargo test -p codebot-core -- channels`.
4. Run biome on `crates/host-admin/tools/` (clean at 03:05). Run tsc on the tools with the scratch config: `tsconfig.node.json` plus `include crates/host-admin/tools/*.ts` and `types ["node","bun"]`.
5. QA-E2E check.

Open requests to other agents:
- SRV2: use `host_admin(context).access()`, `.audit()` and the stores in the Team API, and implement `MemberStores`.
- SRV1: override `request_decoded`, `refresh_identity` and `apply_appearance`.
- RT-WIRE3: implement the new `AgentService` methods.
- AUTH: implement `list_remote_signal_homes`.
- BROWSER-PORT: install `BrowserControl`. When `UserBrowsingLog` is ported, install it with `set_user_browsing`.
- Not ported by anyone yet: the MachineAlertMonitor checks.
