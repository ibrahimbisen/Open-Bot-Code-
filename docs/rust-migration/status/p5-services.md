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
