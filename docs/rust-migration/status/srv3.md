# SRV3: Team API route groups of the Rust host (helping SRV2)

Owner: SRV3 (2026-12-10). Split agreed with SRV2 in `integration-health.md`: SRV3 ports vault, providers, admin
(`route-host-admin.ts`), MCP, browser and files; SRV2 keeps agents, channels, workflows and the socket.

## The seam (one for every group, SRV2 reuses it)

- `crates/host/src/api_routes/mod.rs`: `RouteServices` (the `TeamApiOptions` the Rust host serves, one `set_<group>`
  per port), `RouteRequest` (method, path, query, member, protocol, the peer's capabilities, `body()` = `readJson`),
  `RouteAnswer`, `ServiceFailure` (`Input` = `parse(...)` refusal, 400; `Failed` = service error: 400 when it is a
  fixed source text, else 500 `error.team.requestFailed`). `RouteServices::route` runs the groups in `#handle` order.
- `api_server.rs`: `LoopbackTeamApi::install_routes(|routes| ...)` installs ports and re-advertises;
  `served_capabilities(&self)` = chat + installed groups; one dispatch line in `host_routes` after `direct_routes`,
  before the final 404. `HostApp::team_api()` gives the server to the core.
- Core: `crates/core/src/channels/team_api_routes.rs` (adapters from the Rust services to the ports, `install`), called
  from `channels/host.rs` `app_host`. Needs `pub mod team_api_routes;` in `channels/mod.rs` (CORE3-INT).
- Texts: `error.vault.` was added to `crates/host/tools/gen-source-texts.ts` `PREFIXES` (so `is_fixed_source_text`
  knows vault refusals); add the prefix of each new group's service texts the same way.

## Groups

| Group | TS | Rust | Capabilities | Replay |
|---|---|---|---|---|
| vault | `route-vault.ts`, `route-vault-import.ts` | `api_routes/vault.rs` over connectors `VaultService` | `vault-v1..v4`, `vault-import-v1` | `tools/record-team-api-vault.ts` -> `tests/fixtures/team-api-vault.json`, core `tests/team_api_vault.rs` |
| providers | `route-provider*.ts` | not yet | | |
| admin | `route-host-admin.ts` | not yet | | |
| MCP | `route-mcp*.ts` | not yet | | |
| browser | `route-browser*.ts` | not yet | | |
| files | `route-files.ts` | not yet | | |

Not advertised with the vault: `browser-secret-vault-v1` and `vault-member-save-v1` (TS gates them on
`options.vault`, but their routes are in `route-agents.ts`: SRV2's agents group).

## Recording

`. $OBC/tools/env.sh; export OBC; $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api-<group>.ts`
(data under `$OBC/data/srv3/`, removed at the end; test cipher, no key store, no network).

## Handoff

(see the end of this file, updated at each step)

- 2026-12-10: W-6 b done (b5f7e869f: `take_sign_in_page_file`); the `main.rs` line is asked of CORE3-INT.
- Vault: host seam and routes written; recording done (40 requests); core adapter and replay test written, waiting for
  the `channels/mod.rs` line.
