# p2-catalog status: S5b leaf services, part 2 (crate `catalog`)

Crate `crates/catalog` (lib `codebot_catalog`, bin `catalog-probe`) and adapter `src/main/rust-bridge/catalog.ts` (flag `CODEBOT_RUST_CATALOG`, off). Compiles, clippy clean, 15 Rust tests and 4 vitest tests pass. 121 conformance fixtures replay the same way in TS and Rust.

## Done
- `skills.rs`: SKILL.md frontmatter (`readSkillFrontmatter`), skill package zip inspection with limits and unsafe-path rules, slugify, home skill ids, home and workspace skill folder scans (`listHomeSkills`, `listFolderSkills`, `userSkillFolderNames`).
- `plugins.rs`: `loadCatalogPluginServers`, `catalogPluginSlug`, `createPluginAppConfig`, plus `validate_catalog` (slug and version rules, detail file present, `detailSha256`).
- `agents.rs`: `agentTemplateSnapshotProblem` (without routine schedule validation) and `imageMimeType`.
- `memory.rs`: `normalizeMemorySite`, `memorySitesForHost`, `memoryPromptLine`, memory text validation; read side of `AgentMemoryStore` over a rusqlite connection (list, get, count, selections, for-host, FTS5 `search` with the CJK fallback, `list_page`); `plan_save` (dedupe, limit, rising `updatedAt`).
- `password.rs`: vault website rules (`websiteMatchesOrigin` with the public suffix list, `allowedSignInPage`), 1Password `op` runner (clean env without the three identity variables, 2 min limit, 4 MB buffer, app-unreachable retry 3x from 250 ms, 403 detection), `op` account/vault JSON parsing, version check, PATH search; Proton Pass `pass-cli` runner (env whitelist, 8 MB cap), failure classification, access key parsing, argument builders.
- `dispatch.rs`: 22 `catalog:*` methods. `catalog-probe` serves them as lines over stdin/stdout. Adapter `RustCatalogClient` + `catalogApi` talk to it.
- Fixtures `tests/conformance/fixtures/catalog-*.json` (102 "recorded" from the real TS code, 19 "sample" for private TS functions). `src/main/rust-bridge/catalog.test.ts` re-runs the TS code against the recorded ones. Rust side: `crates/catalog/tests/conformance.rs`. Small plugin catalog for fixtures: `tests/conformance/catalog-data/plugin-catalog`.

## Not ported, on purpose or by finding
- Bitwarden (`bw`) and `pass`: the TS code has NO drivers for them (Bitwarden is only a brand name in `PASSWORD_MANAGER_BRANDS`). Only `op` and Proton `pass-cli` exist, and both are ported.
- Password manager state machines (connect flow, login index cache, extra-password pipe, encrypted record store, `op` SDK client for service-account reads, `op` CLI installer): not ported. The `op` item reads use the `@1password/sdk` (JS only), so a Rust port needs the 1Password REST/SDK decision first.
- Memory writes (`save`, `delete`, `clear`, `duplicate`) go through `CodeBotDatabase.dispatch` (event log + projection). The db crate is a line-protocol SQL host with no memory API, so only the read side and `plan_save` are ported. Writes wait for the event-log port.
- Skill marketplace/network services (`skill-marketplace-service`, `agent-marketplace-service`, `github-skill-source`), `managed-skill-service` sync (file writes into workspaces), `local-skill-library`, `agent-template-service` (publish/install, `assertNoSecrets` needs the secret detector of `@codebot/logging`), `custom-acp-agents-client.ts` (856-line ACP client; belongs with the providers crate).
- `listFolderSkills` sorts with a case-insensitive compare, TS uses ICU `localeCompare`; order can differ for non-ASCII names.
- Routine schedule validation in `snapshot_problem`.

## Findings
- Six files in `resources/plugin-catalog` (honcho, hindsight, mem0, paper, apple-apps, trypost) no longer hash to their `detailSha256` in `catalog.json`. Run `bun run marketplace:build:plugins -- --check` to see; likely edited after generation.
- `node_modules/.bin` is missing in this worktree: run vitest as `node node_modules/vitest/vitest.mjs run ...`.

## Next (ordered)
1. Register the `catalog:*` methods in `codebot-core` (call `codebot_catalog::dispatch::call` from a Registry handler) and switch `catalog.ts` from `catalog-probe` to `RustBridgeClient.request`.
2. Port memory writes once the event log is ported (S1 follow-up); then `AgentMemoryStore` selections, budget and `duplicate`.
3. Port the skill library file services (`managed-skill-service`, `local-skill-library`, `skill-package` zip writing) and `agent-template-service` checks.
4. Port the password manager drivers' state (needs encrypted record store and the 1Password SDK decision).
5. Wire `listFolderSkills` provider descriptors from the contracts crate once it has `AGENT_PROVIDER_DESCRIPTORS`.

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p2-catalog
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-catalog
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts src/main/rust-bridge/catalog-client.test.ts
# regenerate recorded fixtures from the TS code:
CATALOG_WRITE_FIXTURES=1 /Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts
```

## Coordination note from p4-db (memory area)
- `AgentMemoryReader::search` / `list_page` (and `list`, `get`, `count`, `list_for_sites`) in `crates/catalog/src/memory.rs` now have a tested twin in `crates/db/src/memory.rs` (`AgentMemoryStore`, served as `db:memory.*`; parity fixtures in `crates/db/tests/slices/fixtures.json`). With `CODEBOT_RUST_DB_MEMORY` on, the app already uses the db version (no caller uses the catalog copy; only `crates/catalog/tests/behavior.rs` does).
- Planned: delete the reader (keep `plan_save`/text helpers only if still used) and point `behavior.rs` at `codebot_db::memory::AgentMemoryStore`. BLOCKED on p4-core: it needs `codebot-db = { path = "../db" }` in `crates/catalog/Cargo.toml`, which changes `Cargo.lock` (the `codebot-catalog` entry gains `codebot-db`). p4-db may not edit the lock. Until p4-core adds the dependency and commits the lock, the catalog copy stays. After that, p2-catalog (or p4-db with the lock change in hand) removes it.
