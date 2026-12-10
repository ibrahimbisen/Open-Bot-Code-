# Provider admin (`providerAdmin`, `providerRuntimes`, `customProviders`; `crates/provider-admin`)

Owner: PROV-ADMIN. Electron: `src/main/ipc/provider-admin-handlers.ts`, `provider-handlers.ts` (the
`providerRuntimes` part), `custom-provider-handlers.ts`, and what they compose (`provider-runtime-manager.ts`,
`provider-credential-store.ts`, `custom-provider-store.ts`, `custom-provider-changes.ts`, `local-sign-in-pages.ts`,
`sign-in-relay-client.ts`, `loopback-callback-server.ts`, `model-reasoning-support.ts`).

The three groups have 45 + 6 (+ the event `provider-runtimes:event`) + 4 channels. Every `providerAdmin` channel is
scoped (`{ serverId, payload }`): `local` is this computer, and any other id goes to that server through the shared
`RemoteServers`, on the newest route that the server supports.

## Where the code is

| Part | TypeScript | Rust (`crates/provider-admin/src`) |
| --- | --- | --- |
| Channel handlers, envelope, payload checks, local branches | `ipc/provider-admin-handlers.ts`, `ipc/provider-handlers.ts`, `ipc/custom-provider-handlers.ts`, `ipc/scoped-handler.ts` | `handlers.rs` |
| Remote branches (routes v1 to v8, capabilities, relays) | `ipc/provider-admin-handlers.ts`, `team-protocol/*` | `remote.rs` |
| Answer checks of other servers | `ipc-provider-admin.ts`, `ipc-agent-status.ts`, `ipc-custom-providers.ts`, `ipc-mcp-servers.ts`, `remote-agent-decoding.ts` | `contract.rs` |
| Agent status of another server | `ipc/remote-agent-status.ts` | `remote_status.rs` |
| Sign-in relay and loopback listener | `sign-in-relay-client.ts`, `loopback-callback-server.ts`, `listen-loopback.ts` | `relay.rs` |
| Provider CLI downloads | `provider-runtime-manager.ts` and its helpers | `manager.rs`, `descriptors.rs`, `releases.rs`, `archive.rs`, `verify.rs`, `versions.rs`, `status.rs`, `lock.rs`, `files.rs`, `http.rs`, `hermes.rs` |
| Provider keys | `provider-credential-store.ts` | `credentials.rs` |
| Custom endpoints | `custom-provider-store.ts`, `custom-provider-changes.ts`, `ipc/custom-provider-inputs.ts` | `custom.rs`, `changes.rs` |
| Models that cannot think (Ollama probe) | `model-reasoning-support.ts` | `reasoning.rs` |
| Local sign-in pages | `local-sign-in-pages.ts` | `sign_in.rs` |
| App wiring (blocklist, provider use, hooks, start, stop) | `application-services.ts` | `admin.rs` |
| Group modules | `index.ts` | `crates/core/src/channels/{provider_admin,provider_runtimes,custom_providers}.rs` |

One `ProviderAdmin` per app: `codebot_core::channels::provider_admin::provider_admin(context)` (`context.shared`).
The first call wires it: the stop step (`TEARDOWN_ORDER.providerRuntimes` 50), the provider keys of the host settings
(`host_admin(context).set_secrets`), and, in the app (a core with an app version), the background work of the app
start (update checks, system CLI tracker, reasoning probe and its retries, `provider-runtimes:event`). One
`SignInRelayClient`: `sign_in_relay(context)`.

## Services of other owners

| Need | Trait or hook | Owner |
| --- | --- | --- |
| Code logins, credential changes, custom provider restarts, `update_provider_cli`, `refresh_provider`, `refresh_all_agent_runtimes`, `project_providers_on`, status events | `codebot_app_services::AgentService` | AGENT-PROV, RT-WIRE3 |
| Remote branches | `codebot_app_services::RemoteServers` | SRV1 |
| Opening links | `ShellEffects::open_link` | CORE3 |
| The remote blocklist address | `ShellEffects::update_feed_file_url` | CORE3 |
| pi, opencode and hermes CLI paths | `ProviderAdmin::set_cli_resolver` | AGENT-PROV |
| Own MCP listener, deep link, texts in the app language for the relay pages | `SignInRelayClient::configure` | MCP owner |

Until an owner installs its service, the default answers as an Electron app in which that service has nothing to do
(`error.app.notReady` for the calls that need it).

## Differences from Electron

- The runtime root is `<user data>/provider-runtimes` (`admin::runtime_root`). Electron uses
  `<appData>/CodeBot/provider-runtimes` (or `<--user-data-dir>/provider-runtimes`); the Tauri app chooses its data
  folder first (`CODEBOT_USER_DATA`, or the Electron folder with `CODEBOT_TAURI_MIGRATE=1`).
- The pages of the relay listener are English until the MCP owner gives the app's language (`configure`).
- `provider-runtimes:event` is sent from the start of `ProviderAdmin::start`, before the start-up downloads. In
  Electron the listener comes after them, so the first `downloading` status of Bun is not sent there. The early
  listener is needed in Rust because the channel handlers are there before the start work ends (in Electron they come
  after it).
- No disk restore exists in Rust yet, so the update checks start at once (Electron waits for `diskRestoreEnded`).

## Start of the app (`application-services.ts`)

`ProviderAdmin::start` (from `provider_admin(context)` in a core with an app version) does what Electron does after the
services are made, in the same order:

1. `ensureToolRuntimes()` (the Bun download) when the setup is not complete (`codebot-setup-v2.json`, `readSetupState`)
   or `AgentService::enabled_mcp_servers()` is not empty.
2. `trackSystemCliVersions(service.getStatus())` and the same on each agent `status` event. This includes the Hermes row
   (`hermesInstaller.setProvider`).
3. `on("status", forwardProviderRuntimeStatus)`, `startUpdateChecks()`, `on("ready")` (agent runtimes after Bun), and
   the reasoning probe with its retries.

What the Electron app also does at the start, and which depends on other groups:

- The renderer downloads OpenCode from the setup provider picker. It needs `agent:get-status` and `agent:list-models`.
- The Hermes row of the runtime status needs a Hermes provider in the agent status (`AgentService::get_status`).

Until the agent service is installed in the shell, the e2e scenario `port-provider-admin` differs from Electron in
these two places (QA-E2E run `tauri-port-3`).

## Tests

`cargo test -p codebot-provider-admin --lib`:

- `contract::tests::decoders_answer_as_the_typescript_decoders`: 112 recorded answers of the TypeScript decoders
  (`tests/fixtures/contract-decoders.json`, recorded by `tools/record-contract-decoders.ts`; run it again from the
  repository root with `node node_modules/tsx/dist/cli.mjs crates/provider-admin/tools/record-contract-decoders.ts`).
- `remote::tests`: the newest route that the server supports, refusals before a request, unsafe answers
  (`code/protocol_error`), accounts with failed parts, relay endings and their 2000-unit limit, custom provider bodies.
- `relay::tests`: a pasted address finishes the sign-in on the server, a stopped relay cancels the flow, and the
  listener answers loopback names only (403, 404, 405).
- `manager::tests` (local HTTP server, fake Grok CLI): a download with its progress, verification and install; a resume
  with `Range` and `If-Range`; another digest (`downloadIntegrity`); an HTTP status (`downloadHttp`); a CLI with another
  version (`unexpectedVersion`); a cancel during the download (nothing is left).
- `admin::tests`: the start downloads Bun for a new setup or when an MCP server is on, and downloads nothing for a
  finished setup without MCP servers.
- The earlier tests of each module (credentials, custom endpoints, changes, sign-in pages, reasoning, lock, versions,
  releases, archive, verify, status).

## Handoff (2026-12-10 03:15, work paused)

Done:
- All 45 `providerAdmin`, 6 `providerRuntimes` (+ `provider-runtimes:event`) and 4 `customProviders` channels are in
  their core group modules and answered in Rust (local and remote branches).
- Contract decoders with the TS fixture replay. Relay client and loopback listener. Remote status. Manager download
  tests. Start-up `ensureToolRuntimes`.
- Clippy findings fixed in `custom.rs`, `texts.rs`, `versions.rs` and `contract.rs`. Type aliases added: `manager::DiskBytes`,
  `relay::{Translate, OpenExternal}`.

Confirmed at 03:18: `cargo test -p codebot-provider-admin --lib` passes 55 of 55. `cargo clippy -p codebot-provider-admin -p
codebot-app-services --all-targets -D warnings` is clean. Not yet compiled: the core edit below (`codebot-core` was
blocked by `codebot-connectors`).
- `admin.rs`: `ProviderAdmin::start(setup_completed, forward)` and its 3 new tests in `admin::tests`.
- `crates/core/src/channels/provider_admin.rs`: passes `read_setup_state`.
- `crates/app-services/src/agents.rs`: `AgentService::enabled_mcp_servers` (default: none).

Next steps, in order:
1. `cargo test --offline -p codebot-provider-admin --lib`, then `cargo clippy -p codebot-provider-admin -p
   codebot-app-services -p codebot-core --all-targets -- -D warnings`. Fix what fails.
2. `cargo test --offline -p codebot-core --lib channels::`. At 03:00 it was blocked by `codebot-connectors`, another
   owner's crate (`http_body_util::channel` feature).
3. `bun crates/tauri-shell/tools/ipc-coverage.ts --write` (through heavy-lock), so the rows show TAURI.
4. `e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-provider-admin`. Expected: bun matches; opencode
   and hermes differ until agent status is wired (see "Start of the app"). Then tell QA-E2E (`ae9a2477153a1d298`).
5. tsc, vitest and biome. No TS changes except the recorder `tools/record-contract-decoders.ts` (biome clean).

Open requests:
- CORE3: the `ipc-coverage.ts` GROUPS/WORKERS rows (integration-health, PROV-ADMIN item 6).
- REV-BD or RT-WIRE3: implement `AgentService::enabled_mcp_servers`.
- RT-WIRE3: implement `update_provider_cli`, `refresh_provider`, `refresh_all_agent_runtimes` and `project_providers_on`.
- AGENT-PROV/RT-WIRE3: agent status in the shell, which the hermes row and the renderer's OpenCode download need.
- CORE3: `ShellEffects::update_feed_file_url` in the shell.
- MCP owner: `SignInRelayClient::configure` (own listener, deep link, language).

Staged new files (git add): `crates/provider-admin/tests/fixtures/contract-decoders.json`,
`crates/provider-admin/tools/record-contract-decoders.ts` and this file.
