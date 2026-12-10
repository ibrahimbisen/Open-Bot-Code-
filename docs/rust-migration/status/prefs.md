# PREFS status: `agentAdmin` (41), `replies` (5), `agentInstructions` (3)

All 49 channels are answered by the Rust core (`crates/core/src/prefs`, registered by the group modules
`crates/core/src/channels/{agent_admin,replies,agent_instructions}.rs`; one instance for the three:
`Prefs::shared(context)`). Electron sources: `src/main/ipc/agent-admin-handlers.ts`, `reply-handlers.ts`,
`agent-instructions-handlers.ts` and the stores and services they compose. Only the local server is answered; another
server id gets "Remote server not found." (the shell's refusal; remote servers: SRV1).

## Modules
- `mod.rs`: the dispatcher (`Prefs::answer(method, params, emit)`), `register`, `Prefs::shared` / `with_desktop` /
  `with_parts`. Each call runs on a blocking thread; events go out at once, in Electron's order.
- `inputs.rs`: the decoders of `app-inputs.ts`, `parseAgentRequest` / `scopedHandler` (envelope, decoder, server).
- `settings.rs`: `AgentHostSettings` (12 host channels), `AgentDefaultsSettings` (3), `AgentAdminSettings` (2), the
  computer sharing pair (local: `null` / refused as in Electron).
- `store.rs`, `files.rs`: the preference files (`reply-rule.json`, `working-style.json`, `busy-message-mode.json`,
  `agent-defaults.json`), atomic writes, modes, damaged and old files as the TS stores read them.
- `approval.rs`: `approval-automation.json` with its v1/v2 migrations; `app:approval-automation` event.
- `instructions.rs`: `AGENTS.md` / `CLAUDE.md` read, save (with the agent's `instructionsSaving` callback) and reveal;
  paths from `codebot_workspace::paths::real_path` (no `\\?\` prefix on Windows: RP-006).
- `turn_steps.rs`: port of `TurnStepDetailsStore` (offered to RT-WIRE3; `replies:read-turn-steps` calls
  `AgentService::read_turn_step_details`).
- `browser_profiles.rs`: `createBrowserProfileService` (12 channels): profiles, proxies (address parser and text,
  encrypted passwords), agent profile choice, tab profiles. The browser part is the `BrowserSessions` seam (REV-BD;
  default: no session tabs, as Electron with no tabs).
- `catalog.rs`: the 10 skill, marketplace and template channels: decoders of `app-inputs.ts` /
  `agent-template-handlers.ts`, then `SkillService` (CATALOG; `install`, `uninstall_input`, `set_enabled`,
  `read_github` added with not-ready defaults) and CATALOG-B's `codebot_app_catalog::{marketplace, templates}`.

## Seams (not ready until their owners install them)
- `AgentService` (RT-WIRE3): `list_agents`, `update_agent`, `agent_defaults_changed`, `notify_agents_changed`,
  `notify_browser_profiles_changed`, `instructions_saving`, `read_turn_step_details`.
- `SkillService` (CATALOG), `HostService::team_members` (SRV2), `BrowserSessions` (REV-BD).

## Tests
- Parity: `src/main/rust-bridge/prefs-parity.test.ts` runs the REAL TS handlers, stores and services on temp folders
  and records `crates/core/tests/fixtures/prefs.json` (`RECORD_PREFS=1`; without it the test checks the fixture).
  `crates/core/src/prefs/tests.rs` replays every step in Rust: result or error text and reference, service calls,
  events, revealed paths, and every file (text and mode). Cases cover missing, damaged, old-version and too-long
  files, refused updates, and the input errors of every channel.
- `concurrent_writes_leave_one_whole_file` (16 threads), unit tests per module (proxy addresses, hues, names,
  decoders, migrations).
- REVIEW-PORT: `crates/core/tests/qa_review_prefs.rs` (RP-007, RP-006).

## Handoff (2026-12-10 03:00, paused by the manager)
State: all 49 rows TAURI (generator run). `codebot-core` lib compiles; tsc clean; biome clean (before the last two
small TS edits). Last `cargo test --lib prefs` (before the fixes below): 29/31 pass.

In progress:
1. `crates/core/src/prefs/tests.rs` `replay` now collects every difference (no stop at the first). Not yet run: the
   test build was blocked by another agent's `agent_groups/mcp_servers.rs` (`start_paused` needs tokio `test-util`).
2. Fixture re-recorded after two recorder fixes in `prefs-parity.test.ts`: `structuredClone` of the case agents (the
   shared `PLAIN` agent was mutated across cases, which caused the "host settings" mismatch) and
   `agents.calls.length = 0` (the skills fake shares the list).
3. `browser_profiles.rs` unit test `proxy_addresses_parse_as_in_the_contracts`: wrong expectation fixed
   (`Example.com` without scheme is refused in TS). Not re-run.

Next steps, in order:
1. `~/Developer/heavy-lock.sh cargo test -p codebot-core --offline --lib prefs`; fix each listed difference (Rust
   side unless the recorder is wrong).
2. Biome + tsc on `src/main/rust-bridge/prefs-parity.test.ts`; vitest of it without `RECORD_PREFS` (must match).
3. `cargo clippy -p codebot-core --all-targets --offline -- -D warnings` (my files).
4. `e2e/run.sh` (QA-E2E scenarios; none calls these channels today).
5. `git add` my new files only: `crates/core/src/prefs/*`, `crates/core/tests/fixtures/prefs.json`,
   `src/main/rust-bridge/prefs-parity.test.ts`, this doc.

Open requests (integration-health, PREFS items 4 and 5):
- RT-WIRE3: override `AgentService::notify_agents_changed`, `notify_browser_profiles_changed` on `AgentHost`.
- CATALOG: override the new `SkillService::install`, `uninstall_input`, `set_enabled`, `read_github`.
- CATALOG-B: keep `marketplace::install`, `templates::{install, preview, publish, unpublish}` and the contract
  parsers' signatures (core now enables `catalog-b`).
- REV-BD: install `BrowserSessions` when the Tauri browser has profile sessions.
- REVIEW-PORT: RP-006 fixed (`real_path`/dunce); the Windows test can lose `#[ignore]`.
