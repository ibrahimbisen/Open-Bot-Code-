# PI-CLIENT: the Pi client family in Rust

Owner: PI-CLIENT. Crate: `codebot-providers`, modules `crates/providers/src/pi/`. Flag: `CODEBOT_RUST_PI=1`
(`codebot_providers::pi::enabled()`), off by default. The Electron code is the spec.

## Scope

TS files: `src/backend/pi-client.ts`, `pi-rpc.ts`, `pi-messages.ts`, `pi-mcp.ts`, `pi-mcp-names.ts`,
`pi-key-providers.ts`, `pi-custom-endpoints.ts`, `pi-windows-shell.ts`, and the Pi parts of `provider-drivers.ts`
(`piClient`, `piProfileClient`, `piCacheEnvironment`). Agents: `pi`, `inception`, `deepseek`, `openrouter` (all run
the Pi CLI). `cline-free-models.ts` is not used by Pi. Not mine: Pi sign-in texts, `isPiWarningDiagnostic` and the
CLI lookup (already in agent-host).

## Modules

| Module | TS | State |
| --- | --- | --- |
| `pi/texts.rs` | i18n English texts used by the client | written |
| `pi/diagnostics.rs` | `createDiagnosticStream` (stderr-diagnostics.ts) | written, unit tests |
| `pi/rpc.rs` | `PiRpc` (spawn, JSON lines, answers, stop, exit texts) | written |
| `pi/messages.rs` | `pi-messages.ts` | written, unit tests |
| `pi/failure.rs` | `#failureText`, `piRefusalReason`, `piFailureCause`, context-too-small | written, unit tests |
| `pi/client.rs` | `PiAgentClient` | in progress |
| `pi/mcp.rs`, `pi/keys.rs`, `pi/endpoints.rs` | extensions (`.mjs` from TS, generated) | next |
| `pi/windows_shell.rs` | `pi-windows-shell.ts` | step 5 |

## Interface (agreed shape, see integration-health "PI-CLIENT" 06:15)

Plain values, no agent-host dependency: `PiClient::new(PiOptions) -> (PiClient, receiver of PiEvent)`;
`request(method, params, timeout) -> Result<Value, PiFailure>`; `PiEvent::{Notification, Request, Diagnostic,
Exit}`; `PiFailure::{Timeout, TurnActive, MissingSession, Closed, Other}`. AGENT-PROV adds the `DriverFactory` arm
(`pi | inception | deepseek | openrouter`) and a thin adapter to `RuntimeClient`.

## Progress

- Step 1 (plan + interface): done. Note in integration-health (committed by another stream in 610e4cad6).
  Baseline `cargo check -p codebot-providers --all-targets` green before my edits.
- Step 2 (core turn path with replay): in progress.

## Open requests

- AGENT-PROV: `RuntimeClient` members `deferred_mcp_tools`, `prompt_cache_ttl_ms`, `release_idle_threads`; the
  ProviderContext values Pi needs (custom endpoints, MCP servers, state dir, cache TTL, history, confinement); the
  `MissingPiSessionError` mapping.
- CLIENT: stdio relay port. AGENT-PROV: the LocalMcpBridge session port.
