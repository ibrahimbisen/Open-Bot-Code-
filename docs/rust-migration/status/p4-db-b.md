p4-db-b (worker DB-B): the remaining main-db areas of the plan in `p4-db.md` ("Phase 7 part 2", areas 6 to 11) moved to Rust behind off-by-default switches. Same design as `p4-db.md`: rule "go to Rust only outside TS save steps" (`areaGoesToRust` in `src/backend/database/area-route.ts`), TS fallbacks stay one more release (user policy), `THREADS_AREA_PORTED` and the guard are NOT lifted, no flag is on.

## Done (all switches off by default; each area has Rust tests and a TS routing test)
| Area | Switch | Rust | TS routed | Commits |
| --- | --- | --- | --- | --- |
| Browser profiles + proxy | `CODEBOT_RUST_DB_BROWSER` | `crates/db/src/browser.rs`, `tests/browser_area.rs` (7) | `browser-profile-store.ts`, `browser-proxy-store.ts`, `database/browser-route.ts`, `rust-bridge/db-browser.ts`, `db-browser-routing.test.ts` (3) | 393808354, 3ea327157 |
| Messaging store + history store | `CODEBOT_RUST_DB_MESSAGING` | `messaging.rs`, `tests/messaging_area.rs` (5) | `messaging/messaging-store.ts`, `messaging-history-store.ts`, `database/messaging-route.ts`, `db-messaging.ts`, `db-messaging-routing.test.ts` (3) | 590d22bae, 98600b679 |
| Projects (store + chat queries) | `CODEBOT_RUST_DB_PROJECTS` | `projects.rs`, `tests/projects_area.rs` (4) | `projects/project-store.ts`, `project-chat-queries.ts`, `database/projects-route.ts`, `db-projects.ts`, `db-projects-routing.test.ts` (3) | 07a50e76b, 1d58ec17a |
| Routine extras (routine flows + routine results) | `CODEBOT_RUST_DB_ROUTINEEXTRAS` | `routine_extras.rs`, `tests/routine_extras_area.rs` (4) | `routine-flows/routine-flow-store.ts`, `routine-results/routine-result-store.ts`, `database/routine-extras-route.ts`, `db-routineextras.ts`, `db-routineextras-routing.test.ts` (4) | 52169445f (Rust), d3cdc50c1 (TS) |

- Workflows area (workflow-store, workflow-run-store, workflow-github-store): already DONE before this run (see `p4-db.md` "Workflows area"). Not touched.
- Shared helpers: `crates/db/src/area_sql.rs` (`Mode`, `run_catalogue`, arg helpers, `delete_aggregate_history`, `delete_thread_attachments`) and `src/backend/database/area-statements.ts` (`areaStatements(database, goesToRust, method)` gives `all/get/exec` that call `db:<area>.q {op, args}` on Rust, or run the same SQL on the TS connection; optional 4th argument = the Rust arguments when they differ, used for `json_each` lists).
- Registrations: `crates/db/src/lib.rs`, `endpoints.rs` (METHODS, `Areas` fields, `ALL`, `from_env`, `allows`, `call`), `src/main/rust-bridge/db.ts` (`RustDbArea`, `RUST_DB_AREAS`), `db-startup.ts`. `crates/db/Cargo.toml` got `base64 = "0.22"` (browser passwords travel as base64 because `row_json` returns BLOB as null); `Cargo.lock` is NOT committed (CORE-SHELL owns it).

## Design
- Split: TS validates, decodes, supplies ids and the clock; Rust runs the SQL. Single statements are a named catalogue `db:<area>.q` with `{op, args}` (Mode All, Get, Run). A TS `dispatch` or `withTransaction` that wrote event + projection + receipt is ONE composite Rust endpoint; TS sends `payloadJson` text byte-exact.
- Routine flow links: `createLink` and `deleteLink` read the links in TS, check the graph rules (`routineFlowConnectProblem`, stranded links) in TS, then call `db:routineextras.createLink|deleteLinks` with `expectedLinkIds`. Rust compares them with the stored ids INSIDE its transaction and answers `{conflict: true}` without writing when another writer changed the links; TS reads again (up to 5 tries). Test (d) in `db-routineextras-routing.test.ts` forces that race.
- Result destination clear (`setDestination(routineId, null)`) is one Rust transaction (`clearDestination`: delete destination + fail pending deliveries).
- SQL parity details: JS whole numbers bind as INTEGER; `serde_json` has preserve_order + float_roundtrip; REAL columns (`routine_flow_positions.x/y`) come back as floats (JSON `3.0`), TS decodes them with `Number`.

## Areas that turned out to need no port
- CLIENTS (`acp-client.ts`, `acp-configuration.ts`, `muse-client.ts`, `agent/muse-login.ts`): NOT a database area. Their `.connection` hits are the ACP and Muse JSON-RPC connections (`host.connection.request`, `thread.transport.connection`). None of the four files imports `CodeBotDatabase` or calls `.prepare`. The old plan line ("provider settings tables") was wrong. Nothing to port; remove them from the lift list.
- The messaging leftovers in the plan (`messaging-threads.ts`, `messaging-service.ts`, `messaging-tools.ts`, `whatsapp-connect.ts`, `whatsapp-session.ts`) only call `store.connection(id)` (a messaging connection record) or an event field named `connection`. No SQL, nothing to port. Same for `team-webrtc-host-peer.ts` (an auth `connection` object) and `routine-results/routine-results.ts` and `main/team-api/route-routine-results.ts` (a `connection` dependency).

## Readiness for the SHELL glue and the guard lift (NOT done, by instruction)
Direct DB users left, found with `grep -rlE "\.connection\b" src` (not tests, not `src/backend/database/`):
- `crm/crm-store.ts` (+ `crm-source-store.ts`, `crm-agent-view.ts`): REAL, not ported. 1380 lines, about 60 `.prepare` calls and 3 transactions (`CrmStore.transaction`, `CrmWrite.apply`, source store). Needs a catalogue (`db:crm.q`) plus composite endpoints for `CrmWrite.apply` and the source-store transactions. It was listed under MESSAGING in the plan but is not in the DB-B task list; next worker.
- `main/application-services.ts:2306` `database: () => store.database.connection` hands the raw connection to storage usage (direct storage-usage calls stay TS by decision in `p4-db.md`).
- `codebot-database.ts` (15 uses): the core class; pins and `withTransaction` already go through `threadsGoToRust` (DB-A area). It stays until the lift.
- Still to check by their owners: `mailbox-store.ts` (2), `agent-history-transfer.ts`, `provider-history-import.ts`, `provider-history-persistence.ts`, `claude-session-resume.ts`, `agent-thread-store.ts`, `agent-wait-store.ts`, `agent-memory-store.ts`, `memory-store.ts`, `conversation-runtime.ts` (DB-A: mailbox and agent-state areas).
- Lift list in `p4-db.md` stays the plan: (1) every `.connection` user routed or removed, (2) `THREADS_AREA_PORTED` and per-area flags true, (3) `DatabaseCore` stops opening the file, (4) delete TS fallbacks and guards one release later, (5) `db:*` stays out of the Tauri allow-list. When the CRM store and DB-A's areas are done, DB-B's four areas need nothing more for the lift except deleting `*-route.ts` guards and the TS branches.

## How to test
```
. ~/.cargo/env
~/Developer/heavy-lock.sh cargo test -p codebot-db --offline                         # all Rust tests (my areas: browser_area, messaging_area, projects_area, routine_extras_area)
~/Developer/heavy-lock.sh cargo build -p codebot-db --bin codebot-main-db --offline  # BEFORE vitest: the routing tests use the real helper (stale binary => "Unknown method db:...")
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/db-browser-routing.test.ts src/main/rust-bridge/db-messaging-routing.test.ts src/main/rust-bridge/db-projects-routing.test.ts src/main/rust-bridge/db-routineextras-routing.test.ts
~/Developer/heavy-lock.sh node node_modules/typescript/bin/tsc --noEmit -p tsconfig.rust-bridge.json
```
Each routing test checks (a) switch on outside a transaction: calls reach Rust and results and tables equal a TS-only copy; (b) inside a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) switch off: no Rust call.

## Open problems and notes
- Shared-file commits (`endpoints.rs`, `lib.rs`, `db.ts`, `db-startup.ts`) were made with a pathspec and so also contain other workers' interleaved registration hunks (agentstate, mailbox). A single commit of mine can therefore reference a module (e.g. `mailbox`) whose file is committed by its owner a little later; the tree is consistent once both are in.
- `git commit --no-verify` is denied by the sandbox classifier here; there are no hooks, so plain `git commit` is used.
- The Rust path takes ids up front for writes where TS would take them only for a new row (same note as workflows); stored rows are equal, only the id counter differs (routing tests normalise ids by first appearance).
- `Cargo.lock`: the working tree copy lists `base64 0.22.1` for `codebot-db` after my `base64 = "0.22"` dependency (cargo updated it on build). It is left uncommitted for CORE-SHELL, who owns the lock.

## Verification (13:3x, this Mac, Node 24)
- `cargo test -p codebot-db --offline`: all test binaries pass (browser_area 7, messaging_area 5, projects_area 4, routine_extras_area 4, and the earlier slice, workflow, channel, routine and mcp tests).
- `cargo build -p codebot-db --bin codebot-main-db`: builds.
- vitest, 8 files, 42 tests pass: `db-browser-routing`, `db-messaging-routing`, `db-projects-routing`, `db-routineextras-routing` (4), plus `db-areas-routing`, `db-routines-routing`, `db-workflows-routing`, `db-mcp-routing` to show the shared `area-statements.ts` change broke none of them.
- `tsc --noEmit -p tsconfig.rust-bridge.json`: no error in my files. The only errors left are in another worker's `src/main/team-api/rust-front.ts` (Effect error types, lines 109 to 158).
- biome check on all my TS files: clean.
