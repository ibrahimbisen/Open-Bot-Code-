# CONN status: vault, password managers, 1Password, Bitwarden, GitHub connectors

Owner: CONN. Crate: `crates/connectors`. Core group modules: `crates/core/src/channels/{vault,password_managers,one_password_connector,bitwarden_connector,github_connector}.rs`.

## Done

- Vault (local channels), the CSV import, Bitwarden and Proton Pass (`password-managers`) are ported. `tests/vault_parity.rs`, `tests/ipc_vault_bitwarden.rs` and `tests/proton_parity.rs` pass.
- 1Password: `src/onepassword/{mod,client,ipc}.rs` (the `op` CLI in place of the SDK). The core group is wired, with teardown order 106. `tests/ipc_onepassword.rs` was written; its last run result was not checked.
- GitHub: `src/github/{http,flow,bot_tokens,tools,proxy,mod,ipc}.rs` hold the device flow, refresh, bot tokens, tool files, the MCP proxy and the 14 channels, including their remote branches. All of this compiles (`cargo check -p codebot-connectors --tests` was clean).
  - `lib.rs` wires `github` with `Arc<EffectSlot>`, `github_parts`, `stop_github()` and `github()`.
- Remote plumbing: `Effects::remote_supports` and `Effects::remote_post` (`src/effects.rs`, with `ShellAdapter` going to `services.servers()`), `src/remote.rs::post` and `ipc.rs::{scoped_target, on_routed}`.

## In progress

- `tests/ipc_github.rs`:
  - `github_without_an_app_is_unavailable` passes.
  - `github_channels_answer_like_electron` panicked because its test reqwest client had no rustls provider. I added `rustls::crypto::ring::default_provider().install_default()` to the test. It has not been rerun.
- `crates/core/src/channels/github_connector.rs`: GROUP with 14 requests, 7 remote, the event, and teardown 107.
- `vault.rs` `connectors()` now sets `config.github_parts = GitHubParts::system(account_service_url(context))`. **Not compile-checked yet.** Run `cargo check -p codebot-core --tests` first.

## Next steps, in order

1. Run `cargo check -p codebot-core --tests`, then `cargo test -p codebot-connectors --test ipc_github --test ipc_onepassword`, and fix any failures.
2. Add remote branches with `on_routed` + `crate::remote::post`, and list the host-* channels in each core `GROUP.remote`:
   - **1Password:** `onepassword-connector-v1`, routes `/v1/admin/connectors/onepassword/{status,connect,disconnect}`, decoder `decodeHostOnePasswordConnectorStatus`. connect-with-token posts `{token: token.trim()}`.
   - **Bitwarden:** `bitwarden-connector-v1`, decoder `decodeHostBitwardenConnectorStatus`. host-connect posts the decoded input.
   - **Password managers:** `password-managers-v1`, `decodeHostPasswordManagerList` / `Status`. host-open-sign-in uses the remote list's `signInUrl` with the Proton hosts.
   - **Vault:** v4 > v3 > v2 > v1 routes, else `error.team.vaultUnsupported`. `decodeHostVaultState` (agentScope when v4), and host-codes only with v3 (else `{codes:[]}`). Import uses `vault-import-v1` (CSV limit 256 KiB, the file limit ×4), then list. Reveal registers the secrets. Copy writes the clipboard. The decoders are in `packages/contracts/src/ipc-vault.ts` (lines 420-540).
   - Use `error.team.connectorsUnsupported` everywhere else.
3. Run `bun crates/tauri-shell/tools/ipc-coverage.ts --write`.
4. Run clippy `-D warnings` (connectors and core), biome on `tests/ts/*.ts`, tsc, vitest and `e2e/run.sh`.

## Documented differences

- 1Password uses the `op` CLI, not the SDK.
- The MCP proxy has no upstream GET SSE stream and no output-schema check.
- An upstream stream that ends with no answer fails at once, not after 5 minutes.

## Open requests

- None. Shared edits: `crates/core/Cargo.toml` (one dependency line), and the core channel modules listed above (CONN-owned).
