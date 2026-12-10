# REDACT: secrets on every log, export and send path (W-16, RP-017)

Owner: REDACT (2026-12-10). Product rule: "redact secrets on every log, export and send path". TS has one registry
(`packages/logging`: `registerSecretValue(s)`, `redactText`, `redactSecrets`, `redactPostText`, `containsSecret`,
`toSecretSafeValue`); every logger line goes through `formatLine` -> `redactText`. Rust: the process registry
`codebot_runtime::redaction` (`register_secret_value`, `redact_text`, `process_redactor`, ...); the redaction rules
themselves are replayed from TS (`crates/runtime/tests/redaction.rs`, 1.4k recorded cases).

Legend: OK = goes through the process registry; FIXED = fixed by REDACT (commit in the handoff); GAP = open, owner
asked; NP = the Rust path is not ported yet (check when it lands).

## 1. Log sinks

| Path | TS | Rust | State |
| --- | --- | --- | --- |
| main.log | `createCodeBotLogger` -> `formatLine` -> `redactText` | `tauri-shell/src/features/logs.rs` `append` -> `redact_line` (process `redact_text` + `token=` rule) | OK |
| stderr of the app | same logger (`process.stderr.write(formatLine(..))`) | `tauri-shell/src/main.rs:377` `fmt::layer().with_writer(std::io::stderr)`: raw event text | GAP: CORE3-INT (request in integration-health.md) |
| sidecar stderr (`codebot-core` under Electron) | `rust-bridge/client.ts:269` -> TS logger (redacted) | `bridge/src/sidecar.rs` writes raw; TS redacts what it reads | OK (Electron only) |
| remote diagnostics lines | `remote-diagnostics.ts:41` | `features/logs.rs:85` | OK (W-16) |
| crash note / run marker | Electron writes no secret text | `features/crash_note.rs`, `run_marker.rs`: fixed texts | OK (code read) |
| Hermes installer output | `hermes-installer.ts:237` | `provider-admin/src/hermes.rs:332` | OK (W-16) |

## 2. Private redactors (must also hold the process registry)

TS has no private registries. These Rust redactors were fed only by `runtime:redaction.register*` (TS sidecar mode) or
by their own crate, so in Tauri they missed what the app registers (vault, connectors, provider keys, ...).

| Redactor | Used for | State |
| --- | --- | --- |
| `RuntimeService.state.redactor` (`runtime/src/service.rs`) | `stepDetails`, `threadItems`, `stepLabels`, `displayReferences` | FIXED: `absorb_process_registry` before those groups |
| engine redactors (`runtime/src/host_ports/engines.rs` `apply_redaction`: threads, turn lifecycle) | instruction texts, handoffs, traces | FIXED: `apply_redaction` absorbs the process registry |
| ACP facade (`providers/src/acp_facade.rs`, `TurnContext`) | instruction block of ACP prompts | GAP: CLIENT (proposal in integration-health.md: copy + `absorb_process_registry` per prompt) |
| Claude client (`claude/src/agent/mod.rs`, `ClaudeHost::redactor` default `Redactor::new()`) | Claude turn context | GAP: CLIENT (proposal: default `process_redactor()`, absorb before `turn_context.take`) |
| messaging app (`messaging-app/src/app.rs`, `ports.rs`) | bot tokens; `redactText`/`redactPostText` before posting to Slack/Discord/Telegram | FIXED: sink also registers process-wide (RP-017 MSG3 test un-ignored); ports redact with own + process values |
| agent host `redact_mcp` (`agent-host/src/host.rs:297` `set_mcp_redactor`) | MCP secrets in agent texts | GAP: nobody calls `set_mcp_redactor` (AGENT-ATTN / CORE3-INT). The MCP values are also registered process-wide (`mcp/src/redaction.rs:64`), so `redact_text` already hides them |
| `ProviderContext::redact_mcp` default identity (`agent-host/src/providers/mod.rs:147`) | provider texts | GAP: shell `ProviderContext` (CORE3-INT, same item as `agent_environment`) |

## 3. Where secrets are registered (`registerSecretValue` in TS -> Rust)

| TS | Rust | State |
| --- | --- | --- |
| vault (`vault-service.ts:58`, `ipc/vault-handlers.ts`) | `connectors/src/vault/service.rs`, `vault/remote.rs` | OK (CONN `f6221600c`) |
| Bitwarden (`bitwarden-connector-service.ts:319`, `:343`, `:377`, `:498`, `:518`, `:599`; handlers `:43`) | `services/src/bw_host.rs` (load, connect, API-key connect, unlock, `secret_for`) via `set_secret_sink`; `connectors/src/bitwarden.rs` | FIXED |
| 1Password, Proton Pass, password managers, GitHub (+ bot tokens, proxy secret) | `connectors/src/*` | OK |
| custom agents env, CRM key | `app-catalog` | OK |
| event webhook secrets | `host/src/events/service.rs`, `core/src/channels/events.rs` | OK |
| routine feed token | `workflow-app/src/routine_feed/server.rs`, `core/src/channels/routine_feed.rs` | OK (WF-PORT) |
| voice API key, voice server key | `voice/src/prefs.rs`, `voice/src/server.rs` | OK |
| cloud sync app password (`cloud-sync-service.ts:59`) | `core/src/channels/cloud_sync.rs:50` | OK |
| cloud sync login poll token, app password (`cloud-sync-login.ts:107`, `:136`) | `cloud-sync/src/service.rs`: no call | GAP: AUTH-B |
| provider keys, sign-in codes (`provider-credential-store.ts`, `provider-handlers.ts:207`, `sign-in-relay-host.ts`) | `provider-admin/src/credentials.rs`, `sign_in.rs`, `handlers.rs:447` | OK |
| pasted code of a CLI code login (`cli-code-login.ts:101`) | `provider-admin/src/handlers.rs` (`submit-code-login`, local) | FIXED (the agent side is `not_ready`) |
| ACP sign-in page and link, attempt id (`acp-sign-in.ts:135`, `:224`) | `providers/src/acp_sign_in.rs` | FIXED (test: `tests/acp_sign_in.rs`) |
| messaging tokens, ingress queue key (`messaging-credential-store.ts:25`, `ingress-queue-key.ts:27`) | `messaging-app` sink | FIXED |
| local server secret, machine token (`local-servers.ts:644`, `:587`) | `workspace-app/src/local_servers/service.rs` `LogPort::register_secret` | FIXED in the crate; GAP: the core `Log` impl (`core/src/channels/local_servers.rs:226`) must forward it (WS, request filed) |
| MCP env/header secrets (`mcp-redaction.ts:43`, `mcp-tools.ts:528`) | `mcp/src/redaction.rs`, `runtime/src/tools/net/mcp.rs` | OK |
| vault values in attention answers (`attention-registry.ts:1462`) | `runtime/src/attention_approvals/vault.rs`, `agent-host/src/attention/ports.rs` | OK |
| agent API keys (`agent-api-keys.ts:70`, `:171`), `save_api_key` tool (`codebot-tool-router.ts:1298`) | store not ported (`host_env.rs:100` forwards when it is) | NP: AGENT-TOOLS |
| MCP OAuth store/proxy (`mcp-oauth-store.ts:189`, `mcp-oauth-proxy*.ts`) | not ported | NP: AGENT-ATTN |
| automation server token (`automation-server.ts:151`) | not ported | NP |
| `application-services.ts:4186` machine token, team API routes (`route-provider-accounts.ts:199`, `route-providers.ts:407`, `route-password-managers.ts:46`) | host routes not ported (`crates/host/src/api_routes` has 5) | NP: SRV2 / PROV-ADMIN |
| browser capture URL (`browser-capture.ts:41`) | not found | NP: BROWSER-PORT |

## 4. Export and send paths

| Path | TS | Rust | State |
| --- | --- | --- | --- |
| feedback / bug report (`feedback.ts`, tool `send_feedback`) | `redactText` + `maskIdentifiers` | `runtime/src/tools/net/feedback.rs` via `FeedbackHost::redact_text` -> agent host `parts().redact_text` (process) | OK |
| workflow file export (`workflow-file-export.ts:32`) | `redactSecrets` | `core/src/channels/workflows.rs` | OK (W-16 b, code read) |
| workflow notices (`renderer-forwarders.ts:500`) | `redactText` when previews on | `tauri-shell/src/features/workflow_notices.rs` | OK (code read) |
| channel / agent reply notifications (`renderer-forwarders.ts:253`, `:435`) | `redactText` | producers not ported | NP: SHELL-FEAT (W-16 a) |
| phone pushes, live activity (`push-notifications.ts:268`, `live-activity-push.ts:316`) | `redactText` | not ported | NP (W-16 c) |
| instance transfer export (`instance-transfer-*.ts`) | key names only, MCP/provider URLs redacted | `crates/instance-transfer` being made | NP: AUTH-B (W-16 d) |
| messaging posts (Slack/Discord/Telegram) | `redactPostText` | `messaging/src/service/engine/outbound.rs` -> `messaging-app` ports | FIXED (process values now included) |
| agent error events (`#emitError`) | `this.#mcp.redact(message)` (`agent-service.ts:7941`); the log line through the logger | `agent-host/src/host.rs:361` `redact_mcp`; the log line through main.log | same shape; GAP while `set_mcp_redactor` is not called (section 2) |
| background process commands | `background-processes.ts:204` | `agent-host/src/background_processes.rs` | OK (W-16) |
| browser page text | `browser-view-gateway.ts` | `tauri-shell/src/browser.rs` | OK |
| template / agent publish secret check (`containsSecret`) | `route-agent-publish.ts` | `catalog/src/agents.rs:222`, `app-catalog/src/templates/contract.rs:260` | OK |

## Tests

- `cargo test -p codebot-runtime --test redaction_process` (absorb; the service redacts a step label with a value
  only the process registry has).
- `cargo test -p codebot-services --lib bw_host` (the sink gets record, key and secrets at the TS points).
- `cargo test -p codebot-messaging-app --test qa_review_secrets` (RP-017 MSG3, no longer ignored).
- `cargo test -p codebot-providers --test acp_sign_in` (recorded dialogues; links are redacted after).
- `cargo test -p codebot-workspace-app --test local_servers` (recorded replay; every sent password and machine
  token was registered first).
