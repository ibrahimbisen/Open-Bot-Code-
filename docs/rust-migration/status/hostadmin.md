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
| Voice models | `codebot_host_admin::voice::VoiceModels`, `host_admin(context).set_voice` | VOICE |
| Sensitive provider variables | `codebot_host_admin::ports::ProviderSecrets`, `set_secrets` | PROV-ADMIN |
| Browser `closeAll`, `applyAgentTabLimit`; user browsing log `clear` | `ports::BrowserControl`, `ports::UserBrowsing`, `set_browser`, `set_user_browsing` | BROWSER-PORT |
| Automatic turn limit of server mode | `ports::HostMemory`, `set_host_memory` | none in the desktop app (`null`) |
| Machine alert monitor (the checks, and the reset of active alerts after `setAlerts`) | not ported; the store is `stores().machine_alerts` | whoever ports `machine-alerts.ts` |
