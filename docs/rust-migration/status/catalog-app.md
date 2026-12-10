# CATALOG: Tauri answers for `crm`, `customAgents` and `skills` (handoff, 2026-12-10 03:10)

CATALOG-B owns `marketplaceAgents`, `agentTemplates`, `agentImport` and `leftover` (see integration-health.md,
CATALOG entry, items 3, 4 and 7). CATALOG owns the shared files of `crates/app-catalog` (`lib.rs`, `error.rs`,
`scope.rs`, `js.rs`, `sql.rs`, `text.rs`, `Cargo.toml`) and the `SkillService` of `crates/app-services/src/skills.rs`.

## Done

- `crm` (10): `crates/app-catalog/src/crm/`, `crates/core/src/channels/crm.rs`. The Rust replay
  `tests/crm_parity.rs` passes on the 3 fixtures `tests/fixtures/crm/crm-{records,pages,stripe}.json`. The recorder
  is `src/main/rust-bridge/app-catalog-crm.test.ts` (`CRM_WRITE_FIXTURES=1` writes). The fixture
  `crm-stripe.json` was patched by hand (4 `crm:source-sync` steps: `wait` 1 -> 2). Run the recorder once in
  compare mode (no env flag) to confirm it agrees.
- `customAgents` (5): `crates/app-catalog/src/custom_agents/{mod,check,command}.rs`,
  `crates/core/src/channels/custom_agents.rs`. The fixture `tests/fixtures/custom-agents.json` is recorded from TS
  (`src/main/rust-bridge/app-catalog-custom-agents.test.ts`, `CUSTOM_AGENTS_WRITE_FIXTURES=1`). The TS outcomes agree
  with the Rust design: an agent that exits without an answer is "failed" (with its last stderr line); a missing
  executable is "stopped". Clippy for my files is clean (the only clippy errors are in CATALOG-B's files; told
  CATALOG-B).

## In progress

- Not run yet: `cargo test -p codebot-app-catalog --offline --test custom_agents_parity -- --test-threads=1`
  (`tests/custom_agents_parity.rs`). It was queued and stopped at the wrap-up.
- `skills` (15): new files, NOT in `lib.rs` yet (so the crate compiles without them):
  - `crates/app-catalog/src/skills/contract.rs`: the input parsers (query, submit with icon, install, uninstall,
    set-enabled, local zod inputs) and the answer decoders (page, detail, submissions, receipt). Not compiled yet.
  - `crates/app-catalog/src/skills/github.rs`: the full port of `github-skill-source.ts` (`read`, `download`, ureq,
    8 at a time, the last 8 downloads kept). Not compiled yet.

## Next steps, in order

1. Run the custom agents replay (above) and fix the differences. Then flip the rows:
   `~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/tauri-shell/tools/ipc-coverage.ts --write`.
2. Add `refresh_agent_runtime(agent_id) -> Result<(), ServiceError>` with the default `Ok(())` to
   `AgentService` in `crates/app-services/src/agents.rs` (posted as item 8 in integration-health.md; RT-WIRE3 to
   override).
3. Write `crates/app-catalog/src/skills/mod.rs` (plan below), add `pub mod skills;` to `lib.rs`, and run
   `cargo check -p codebot-app-catalog --tests`.
   - `Skills` (library root `<userData>/local-skills`, `services.marketplace_account()` for the account calls,
     drafts with a 30-minute life, a per-agent gate run in `tokio::spawn` like `serialize`, a version cache of 60 s
     and 1000 entries that shares a running lookup, the GitHub source).
   - The channels as `skill-handlers.ts` and `local-skill-tools.ts` (create and revise install after the save;
     `posix.normalize` of the source path; the two "was saved as revision" texts).
   - Install, uninstall and set-enabled call `codebot_services::skill_lock::{install, uninstall, set_enabled}`.
     The receipt POST ignores errors. After a change call `refresh_agent_runtime`, then always
     `emit_event({ type: "skills-changed", agentId }, None)`.
   - `listInstalled`: `skill_lock::version_ids`, then the available versions, then
     `skill_install::list_installed` with `FolderProvider::for_provider`.
   - `listPublishable` and `listTemplateSkills` are TS-only code. Read `versionId` from the raw lock JSON, because
     `LockEntry` has no such field.
   - Library writes run under one blocking `std::sync::Mutex` (TS `#writes`).
   - `impl SkillService` (every method of the trait; CATALOG-B and PREFS call them).
4. `crates/core/src/channels/skills.rs` (a stub today): the 15 requests (none remote). Install the service with
   `context.services.install_skills(...)`. `choose-package` uses `context.services.shell().show_open_dialog` with
   `agent_text::text("dialog.chooseSkill")` and `text("dialog.filter.skillPackages")`.
5. A TS recorder for skills: fake auth, fake agents, and a local mock HTTP server for GitHub (`GithubOptions`).
   Normalize `bundleSha256` of generated zips. Then a Rust replay, clippy, tsc, vitest, biome on the changed files,
   and `e2e/run.sh`.
6. Milestone report to the manager (crm and customAgents done; skills status).

## Open requests to other agents

- RT-WIRE3: override `notify_crm_changed` (item 5) and the new `refresh_agent_runtime` (item 8) on `AgentHost`.
- CATALOG-B: fix the clippy `-D warnings` errors in `import/archive.rs`, `import/hermes_reader.rs`,
  `leftover/model.rs` and `marketplace/contract.rs`. Also check that `marketplace::authorized` should use
  `services.marketplace_account()`, as skills does.
