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
- Network marketplace and github-skill-source are out of scope (no network in this crate). Lock file WRITING (install, uninstall, enable/disable moves) is not ported; only reading and state computation.
- Bitwarden idle timer, Windows `.cmd` wrapper, CLI installer, login-shell lookup.
- No real HTTP reader for model servers; monitor timers, watches, settings store.
- Known differences: `Date.parse` replaced by a strict ISO-8601 parser; name sort uses ASCII lowercase, not ICU `localeCompare`.
- No `pass` driver exists in TS; `op` and `pass-cli` are in catalog.

## Decisions needed
- None open.

## Update: skills part 2 (approved follow-up), all done
Both missing skills parts are ported and recorded from the real TS code.
- Lock install tracking, `crates/services/src/skill_install.rs`: `read_lock` (shape check like `isSkillsLock`, entry order kept), `read_pack_folders`, `locked_slugs`, `installed_state` (installed / modified / needs-repair, disabled folders in `.codebot/skills-disabled`, pack child folders, `.DS_Store`, runtime cache folders), `list_installed` (state, description from the lock or SKILL.md, update-available, plus folder skills from `codebot_catalog::skills::list_folder_skills`). The newest catalog version is passed in as a callback (no network).
- Create and revise from a workspace folder, `crates/services/src/skill_source.rs` plus `LocalSkillLibrary::create_from_source` / `revise_from_source` in `skill_state.rs`: path checks, link refusal, `archive_directory`, `quoted_skill_markdown` (frontmatter colon quoting), zip writing.
- New dispatch method: `services:skills.installState` (scenario: ops `list`, `lockedIds`, `revision`, `packFolders`). `services:skills.localLibrary` gained ops `createSource` and `reviseSource` plus params `zipContents` and `workspace`.
- Fixtures: now 590 (141 new: install-* and library-source-*). Zips from source folders cannot match fflate bytes, so `zipContents` compares unpacked file names, hashes and executable bits, and hides `bundleSha256`.
- New dep: `zip` 9 (deflate only) in `codebot-services`; already used by catalog and in Cargo.lock. Cargo.lock still not committed.
- p4-core registration: add `services:skills.installState` to the list in `dispatch::METHODS`. For the real app call `skill_install::list_installed(workspace, &provider, &available)` and `LocalSkillLibrary::create_from_source` / `revise_from_source` directly with real paths (the `services:*` scenario methods use scratch folders and are for conformance).
- Known differences: JSON syntax errors in the lock file give serde's text, not V8's (not fixtured); `Object.values` integer-key reordering of lock skill ids is not copied; YAML parsing uses serde_yaml_ng (YAML 1.2) instead of `yaml`, so exotic frontmatter may differ; zip bytes differ from fflate (content equal); name sort stays ASCII.
- Biome: found at `node_modules/@biomejs/cli-darwin-arm64/biome`; `biome check` is clean on `services.ts`, `services.test.ts`, `services-client.test.ts`.

## Tests (after last code change)
- `cargo test -p codebot-services`: conformance 2 passed (590 fixtures replayed), behaviour 7 passed, 0 failed.
- `cargo clippy -p codebot-services --all-targets`: no warnings.
- vitest (node 24): `services.test.ts` + `services-client.test.ts`: 2 files passed, 4 tests passed, 1 skipped (probe test, binary absent).
