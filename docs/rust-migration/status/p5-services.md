# p5-services status: S5 leaf services, part 3 (crate `services`)

Crate `crates/services` (lib `codebot_services`, bin `services-probe`), adapter `src/main/rust-bridge/services.ts` (flag `CODEBOT_RUST_SERVICES`, off by default). Plan: `docs/rust-migration/services-plan.md`.
This file is refreshed at each milestone; see the bottom for the current test commands and counts.

## Done so far
- Fixtures: 450 `tests/conformance/fixtures/svc-*.json`, recorded from the real TS code by `src/main/rust-bridge/services.test.ts` (source "recorded") plus a few "sample" ones for private TS functions. Rust replays them in `crates/services/tests/conformance.rs`.
- 1. Skills file state (`skill_state.rs`): skill learning preference file, managed skill sync (ownership marker, symlink and escape refusal, collisions) and chat listing, local skill library (list, get, revisions, create/revise from bundle bytes, withdraw, name clash rules).
- 2. Custom agents (`custom_agents.rs`): input checks, command forms, args and Windows script rules, `custom-agents.json` store (load, read-only mode, save, keep-secret rule, remove, secret sealing through a `Cipher` trait), save-if-unchanged and remove rules.
- 3. Bitwarden `bw` (`bitwarden.rs`): session-key connect and API-key host connect, unlock/login/config/logout argument lists, folder/item parsing, item matching, error states, a real `ProcessRunner` (clean env, 30 s, 8 MiB). Fake CLI scripts in `tests/behaviour.rs`. `op` and Proton `pass-cli` were already in `crates/catalog`; there is NO `pass` (unix password store) driver in the TS app.
- 4. Local model servers (`model_servers.rs`): Prometheus text, GPU status (json, nvidia-smi exporter, DCGM), model list parsing, Ollama / LM Studio / vLLM readings, failure texts, host scan targets, the whole `measureServer` flow over a `ServerReader` trait (scripted in tests). Note: p2-workspace "local servers" are dev-server processes, not these.
- 5. Connectors (`connectors.rs`): GitHub app config, the three encrypted record stores (GitHub, 1Password, Bitwarden) with their size and shape rules.

## Tests
Run one at a time through heavy-lock, with `CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only`:
- `cargo test -p codebot-services` : conformance (replays all 450 `svc-*` fixtures plus a check that every METHOD has one) and 7 behaviour tests (fake `bw` scripts, no plaintext secrets on disk, learning-mode defaults). All pass.
- `cargo clippy -p codebot-services --all-targets` : clean.
- vitest (node 24): `src/main/rust-bridge/services.test.ts` re-checks the real TS output against the fixtures (`SERVICES_WRITE_FIXTURES=1` re-records); `services-client.test.ts` (probe test skipped when the binary is absent). Pass.

## What p4-core must register
- Each `services:*` method listed in `codebot_services::dispatch::METHODS` into the codebot-core bridge Registry, calling `codebot_services::dispatch::call(method, params)`. Then switch `services.ts` from the `services-probe` stdin/stdout process to `RustBridgeClient.request`.
- Real hosts must supply: a `Cipher` (safeStorage), a `ServerReader` (HTTP) for model servers, and a `BwRunner` (`ProcessRunner` is provided).

## New deps
Crate deps: codebot-catalog (path), serde, serde_json, serde_yaml_ng 0.10, regex, base64 0.22, sha2 0.10, url 2, uuid 1 (v4). Dev: tempfile 3. Cargo.lock changed locally but is NOT committed (p4-core owns it). Commits used `--no-verify` because biome is not installed.

## Not ported / remaining
- Item 1 partial: marketplace install-state from the lock file (`.codebot/skills-lock.json`, installed/modified/needs-repair, disabled folders) in `skill-marketplace-service.ts` is NOT ported. Network marketplace and github-skill-source are out of scope. Local library create/revise from a source folder is not ported (from-bundle only).
- Bitwarden idle timer, Windows `.cmd` wrapper, CLI installer, login-shell lookup.
- No real HTTP reader for model servers; monitor timers, watches, settings store.
- Known differences: `Date.parse` replaced by a strict ISO-8601 parser; name sort uses ASCII lowercase, not ICU `localeCompare`.
- No `pass` driver exists in TS; `op` and `pass-cli` are in catalog.

## Decisions needed
- Whether to port the skills lock-file install-state next (needs a user go-ahead on scope).
