# p2-catalog status: catalog (crate `catalog`, stream CAT)

Crate `crates/catalog` (lib `codebot_catalog`, bin `catalog-probe`) and adapter `src/main/rust-bridge/catalog.ts`
(flag `CODEBOT_RUST_CATALOG`, off by default). When the flag is off, only the TypeScript code runs. When it is on, the
switched TypeScript callers ask Rust first and use their own code when Rust cannot answer.

Update 2026-12-10 (CATALOG, new Mac): the Tauri `skills` group (15) now uses this crate's skill code from
`crates/app-catalog/src/skills/` (`inspect_archive`, `FolderProvider`, `locale_compare`); nothing in `crates/catalog`
changed. The three TS pieces that are not switched need no Rust port (checked 2026-12-10):
- `createPluginAppConfig` (`marketplace-plugin-catalog.ts`) is renderer code: it runs in the web view, which stays
  TypeScript in the Tauri app. No Node.
- `validate_catalog` is used only by the build script `scripts/build-plugin-catalog.ts`
  (`marketplace:build:plugins`): dev/build time, not in the app.
- The contract validator `isReleasedRoutineSchedule` runs at runtime, but only in TS code that other streams port:
  the team-api routes (`route-agent-routines.ts`, `route-routine-run-place.ts`, `route-routine-flows.ts`; SRV2/SRV3)
  and `src/backend/channel-management.ts`. The Rust check exists: `codebot_catalog::agents::is_released_routine_schedule`
  (also `codebot_team::conversation::released_schedule`); the Rust ports of those routes call it.
Details, tests and next steps: `catalog-app.md`.

State (2026-12-09 21:00): the crate compiles and clippy is clean for it (`--all-targets`). `cargo test -p
codebot-catalog`: behavior 17, conformance 2 (256 fixtures), ports 11, sidecar_signals 2 (added by the bridge stream).
Checked at 18:55 (no TS change since): Vitest: `catalog.test.ts` 3, `catalog-client.test.ts` 22; of the 6 other bridge test files that
load the switched modules, 5 pass and 1 is skipped; `tsc -p tsconfig.rust-bridge.json`: no error in the catalog files
or the switched callers. Every switched caller returns the recorded TypeScript results through Rust with
zero fallbacks (the flag-on replay in `catalog.test.ts`).

## Methods
- Sync (40, `codebot_catalog::dispatch::METHODS`, served on a blocking thread):
  - `catalog:skills.*`: `frontmatter`, `inspectMarkdown`, `inspectArchive`, `slugify`, `unsafePath`, `homeTagSlug`,
    `listHome`, `folderNames`, `userFolderNames`, `listFolder` (param `locale`), `listHomeFolder`, `readArchive`,
    `providers`.
  - `catalog:plugins.*`: `appConfig`, `slugFor`, `servers`, `validate`.
  - `catalog:agents.*`: `snapshotProblem`, `imageMime`, `isSnapshot`, `secretFields`, `validTimezone`,
    `releasedSchedule`.
  - `catalog:memory.*`: `normalizeSite`, `sitesForHost`, `promptLine`.
  - `catalog:password.*`: `websiteMatches`, `signInPage`, `opVersionSupported`, `opAccountLabel`, `protonFailure`,
    `protonAccessKey`, `protonEnv`, `opFind` (params `pathEnv`, `extraDirs?`, `managed?`), `protonVaultNames`,
    `protonShareIds`, `protonCreatedKey`, `protonItemActive`, `protonLoginDetails`, `protonLoginPassword`.
- Async (2, `codebot_catalog::endpoints::ASYNC_METHODS`):
  - `catalog:password.opRun` `{executable, args, env?, timeoutMs?}` gives `{stdout}` or
    `{failure: {kind: "appUnreachable", stderr} | {kind: "cli", detail, forbidden}}`. Cancel stops the process.
  - `catalog:password.protonRun` `{executable, args, env, parentEnv?, timeoutMs, stream?}` gives
    `{code, stdout, stderr}`. With `stream`, it sends `catalog:password.output` events `{stream, kind, text}` before
    the reply.
- `codebot_catalog::endpoints::register(&mut Registry)` registers all 42 methods (`endpoints::methods()`). The core
  sidecar uses it, and `catalog-probe` runs `sidecar::run` with `Registry::with_builtin()` and the same methods, so
  both speak the normal bridge protocol. `catalog:` is a main-process-only prefix in core.

## Done
- Skills: SKILL.md frontmatter, package inspection with limits and unsafe paths, slugify, home skill ids, home and
  workspace folder scans, archive reading. The unzip port follows fflate: Latin-1 names without the UTF-8 flag,
  executable bits from Unix and macOS entries, the `__proto__` entry that a plain object drops, duplicate names, and the
  JS object key order (array-index keys first). `listFolder` sorts with ICU collation in the locale of the caller
  (`icu_collator`; the TS caller sends `new Intl.Collator().resolvedOptions().locale`). `listHome` builds its paths
  with the Node `path.join` rules.
- Plugins: catalog servers, plugin slug, MCP app config, catalog validation.
- Agent templates: snapshot problems including released routine schedules (`codebot-workflows`; interval anchors use
  its port of V8 `Date.parse`), `isSnapshot`, the secret field list, image types, and the time zones that
  `Intl.DateTimeFormat` accepts (IANA names in any letter case through `chrono-tz`, the ICU-only ids, and offsets such
  as `+05:30`, `-0800`, `+05`, `−01:00`).
- Memory text: site rules, prompt line (JS white space, closing tag in any ASCII letter case). Memory reads use the db
  crate (see the p4-db note below).
- Password helpers: website rules with the public suffix list, sign-in page check, 1Password `op` runner (Node
  `execFile` behavior: identity variables removed, max buffer per stream, the "Command failed" text, code `null` for a
  killed process, the Node spawn error texts), the app-unreachable retry, `op` search in PATH with the Node
  `path.join` rules (POSIX and win32, also the Node 24 reserved-name and drive rules) and `access(X_OK)`, version check
  with JS `Number()`, account label with the `??` rules, Proton `pass-cli` runner (clean environment, 8 MB total cap,
  output continues after the time limit, streamed output), failure classes, access key, vault names, share ids, created
  key, item state, login details and password. Bitwarden `bw` is in `crates/services/src/bitwarden.rs` (services
  stream); it uses `codebot_catalog::password::website_matches_origin`.
- JS helpers in `lib.rs` and `nodepath.rs`: the JS white space set and `trim`, `Number()` (exact rounding of hex, octal
  and binary), object key order, Node 24 `path.posix` and `path.win32` `join` and `normalize`.
- TypeScript adapter `catalog.ts` and `catalog-sync.ts`: flag, shared connection (`useRustCatalog`), own
  `catalog-probe` connection, sync helper for sync callers (worker and `Atomics.wait`), fallback rules, fallback report
  (`onCatalogFallback`, and a `rust-catalog` warning once for each method and reason, without parameters), `rustOpRun`
  (AbortError like Node), `rustProtonRun` (only the events of its own stream).
- Switched callers (flag-guarded, the TS code stays): `src/backend/skill-frontmatter.ts`, `src/backend/home-skills.ts`,
  `src/main/skill-folder-discovery.ts`, `src/main/skill-package.ts`, `src/main/analytics-plugin-catalog.ts`,
  `src/backend/memory-store.ts`, `src/backend/password-vault.ts`,
  `src/main/password-managers/password-managers-service.ts`, `src/main/agent-marketplace-service.ts` (time zone,
  image type, `releasedRoutineSchedule`), `src/main/agent-template-service.ts` (snapshot checks,
  `agentTemplateSecretFields`, routine list), `src/main/password-managers/proton-pass-driver.ts` (runner and all
  parsers), `src/main/onepassword-connector-service.ts` (runner, version, account label, PATH search). The routing is
  inside the TS functions, so every other caller of them (for example `instance-transfer-service.ts`,
  `bitwarden-connector-service.ts`, `channel-history.ts`) also goes through Rust when the flag is on.

## Flag routing
- `CODEBOT_RUST_CATALOG=1|true|on`. Off: no helper starts, and no call goes to Rust.
- Async calls try the shared connection first (`useRustCatalog(readyRustBridge)` in `application-services.ts`: the
  core sidecar while it is ready), then an own `catalog-probe` process (`CODEBOT_CATALOG_PROBE_BIN`,
  `<resources>/bin`, `$CARGO_TARGET_DIR/{release,debug}`, `./target/{release,debug}`). Sync calls use the sync
  helper, which runs its own `catalog-probe`.
- A call goes on to the next connection, and after the last one to the TS code, when the helper is missing, stopped
  or busy, or when the reply is -32601 or -32602. For reads this also occurs after a crash, a time-out or -32603. A
  -32000 error becomes `new Error(message)` with the same English source text as the TS code. `opRun` and `protonRun`
  go on only when nothing ran. An aborted call gives an AbortError (op) or the fixed Proton failure text (Proton),
  like the TS runners.
- The sync helper starts at the first sync call and never blocks while it starts: the TS code answers (Busy) until
  the helper has sent `$/ready`. `rustCatalogReady(timeoutMs)` waits for that (tests use it). Its worker gets
  `execArgv: []`, so a main process under `--inspect-brk` (the e2e harness) does not pause it. A call waits at most
  60 s; after a time-out the sync helper is not used again in this process, and after 3 lost helpers neither. A
  missing binary is checked again after 30 s.
- `stopRustCatalog()` runs in the app teardown (order `rustCatalog`, after every service that can call it).

## Tests and fixtures
- `tests/conformance/fixtures/catalog-*.json`: 001-121 (earlier) and 201-335 (this round), 235 recorded from the TS
  code and 21 "sample" fixtures for private TS functions. Data trees: `tests/conformance/catalog-data/`
  (`plugin-catalog`, `home`, `workspace`; `home` and `workspace` are byte-exact, see `.gitattributes` there).
- `src/main/rust-bridge/catalog.test.ts` replays the recorded fixtures through the TS code. It replays them again with
  the flag on, through the switched callers and the real probe, and expects zero fallbacks.
  `crates/catalog/tests/conformance.rs` compares results, error codes and error texts (not the JSON engine texts of
  the Proton parsers).
- `crates/catalog/tests/ports.rs` with `tests/data/node-recorded.json` (recorded by `tests/data/record-node.mjs` with
  Node 24.24.0, ICU 78.3, tzdata 2026e): 73 `Number()` cases, 618 `path.join` and 27 `path.normalize` cases for
  POSIX and win32, collation of 79 words in 18 locales, 675 time zone names (every `Intl.supportedValuesOf` name,
  every `chrono-tz` name, the ICU-only ids, offsets and bad texts; the test also fails when a `chrono-tz` name is not
  recorded), 37 interval anchors (`Date.parse`), Proton parsers.
- `src/main/rust-bridge/catalog-client.test.ts`: flag, routing, fallback, aborts, Proton streaming, the real probe
  through `RustBridgeClient` and through the sync helper, the sync helper start (no wait while it starts, a helper
  that never gets ready, one that stops, one that does not answer), real `op` and `pass-cli` scripts (not on
  Windows).

## Known differences
- The JSON parse error texts of the Proton parsers differ (serde and V8). Every TS caller replaces them with fixed
  texts.
- `op` time limit: Rust stops the process with SIGKILL. Node `execFile` sends SIGTERM and waits for the exit.
- Windows: Rust removes the `op` identity variables in any letter case (TS compares exact names).
- Time zone data: `chrono-tz` 0.10.4 has tzdata 2025b, Node 24.24.0 has 2026e. All 597 `chrono-tz` names are valid
  in Node, and all 418 `Intl.supportedValuesOf("timeZone")` names are valid in Rust. A name that only a newer tzdata
  adds is refused by Rust until `chrono-tz` has it (then record again: the test asks for it).
- Collation: `icu_collator` 2.4 compiled data and ICU 78.3. The 18 recorded locales give the same order.
- Strings with lone surrogates fail serde decoding (-32602), so the TS code answers those calls.
- Not switched: `createPluginAppConfig` (renderer), `validate_catalog` (build script), and the contract validator
  `isReleasedRoutineSchedule` where team-api routes and `channel-management.ts` filter routine lists (team and channel
  domain code; the Rust team and workflows crates check schedules themselves, and a sync call for each routine gives
  no gain).

## Findings
- Plugin hashes (fixed 2026-12-09 19:00): six detail files in `resources/plugin-catalog` (honcho, hindsight, mem0,
  paper, apple-apps, trypost) did not hash to their `detailSha256`. Cause: old hashes. It was not a TS and Rust hash
  difference and not damaged data. Two commits of this fork changed `marketplace/plugin-catalog/plugins/*/plugin.json`
  and the generated detail files but did not run the generator again: `f19bc8aaa` (OpenBot to CodeBot: honcho,
  hindsight, mem0, paper, apple-apps) and `3ceae66c7` (TryPost icon URL removed). The old hashes are the hashes of
  the files before these commits. At `f19bc8aaa^` (upstream data) all 256 hashes agree. TS gave the same result:
  `bun scripts/build-plugin-catalog.ts --check` stopped with "Generated plugin catalog is stale:
  apps/auth-api/src/lib/plugin-catalog.generated.ts, resources/plugin-catalog/catalog.json". Fix: the TS generator
  output for the current source (made in a scratch folder, then copied): only the six `detailSha256` values change,
  in `resources/plugin-catalog/catalog.json` and `apps/auth-api/src/lib/plugin-catalog.generated.ts`. Now `--check`
  passes, and `behavior.rs` `plugin_catalog_validates_and_loads` expects zero problems, so a hand edit without the
  generator fails `cargo test -p codebot-catalog`. CI does not run `--check` (`plans/015`).
- Bridge signal bug (reported 17:50 in `integration-health.md`): `sidecar::run` ignored SIGTERM and Ctrl+C. Fixed by
  the bridge stream (`crates/bridge/src/sidecar.rs`: a stop signal cancels the root token; an 8 s watchdog exits with
  code 70). `crates/catalog/tests/sidecar_signals.rs` (SIGTERM and SIGINT stop `catalog-probe` with exit code 0)
  passes. `catalog-sync.ts` still closes the stdin of its helper before it kills it.
- e2e run `full-3` (QA-E2E harness, code before the fix above): in profile `catalog` the sync helper worker did not
  start (it inherited `--inspect-brk`), so three sync calls waited 60 s each and the `skills` scenario took 180 s.
  Reproduced and fixed (see "Flag routing"); checked with Electron 45.3 under `--inspect-brk` with an attached
  session and Playwright over CDP. The DB stream fixed the same problem in `db-sync.ts`. Runs `full-4` and `full-5`
  (QA-E2E, `integration-health.md` 20:55): `catalog` and `catalog-inspect` (the worker keeps `--inspect-brk`, to test
  this fix) are `safe`, and the `skills` scenario takes 35 to 190 ms. The 9.6 s quit after the crash in `full-3` was
  not checked again by CAT.

## Not ported (other owners or open decisions)
- Password manager state (connect flows, login index cache, extra-password pipe, encrypted record store), `op` JSON
  (zod) parsing and the `@1password/sdk` item reads: these need the 1Password SDK decision and the safe storage port.
- Memory writes (event log in the db crate), marketplace network services and skill library writers (services crate).

## Requests
- Served by CORE2/CORE3 (`integration-health.md`, "Served"): core registers `codebot_catalog::endpoints::register`,
  `catalog-probe` is staged (`RUST_SIDECARS`), `useRustCatalog(readyRustBridge)` and `stopRustCatalog()` are wired in
  `application-services.ts`, and the lock keeps the `codebot-catalog` edges.
- Done by CORE3 (`e907b802c`): the doc comments in `crates/core/src/lib.rs` and `crates/core/tests/registry.rs` no
  longer give a count (they said "39 sync functions"; there are 40 sync and 2 async methods). The registry test counts
  from `dispatch::METHODS` and `endpoints::ASYNC_METHODS`.

## Run tests
```
. ~/.cargo/env
~/Developer/heavy-lock.sh cargo test -p codebot-catalog --offline
~/Developer/heavy-lock.sh cargo build -p codebot-catalog --bin catalog-probe --offline
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts src/main/rust-bridge/catalog-client.test.ts
# Record the fixtures again from the TS code. This also writes 001-121: restore them with `git show :<path>`,
# then run `biome format --write` on 2xx and 3xx.
CATALOG_WRITE_FIXTURES=1 ~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts
# Record crates/catalog/tests/data/node-recorded.json again (Node 24), then format it with biome:
node crates/catalog/tests/data/record-node.mjs ~/.cargo/registry/src/index.crates.io-*/chrono-tz-0.10.4/tz
node node_modules/@biomejs/biome/bin/biome format --write crates/catalog/tests/data/node-recorded.json
```

## Coordination note from p4-db (memory area)
- DONE by p4-db (user decision: the catalog uses the db crate directly): the `AgentMemoryReader` copy is deleted from `crates/catalog/src/memory.rs`; `crates/catalog/Cargo.toml` gains `codebot-db = { path = "../db" }`; `tests/behavior.rs` `memory_reads_and_search` now runs `codebot_db::memory::AgentMemoryStore` on a migrated temp database. `cargo test -p codebot-catalog`: behavior 13, conformance 2, all pass. `memory.rs` keeps only the text, site, prompt line and `plan_save` helpers. Cargo.lock: the `codebot-catalog` entry needs a `codebot-db` line; cargo adds it locally, I did NOT commit it. p4-core must commit the lock after this commit.

## CATALOG-B handoff (2026-12-10, new Mac session)

Scope: `marketplaceAgents` (7), `agentTemplates` (5; `take-pending-link` is answered by the shell), `agentImport` (9,
zip and Hermes import), `leftover` (5) in `crates/app-catalog/src/{marketplace,templates,import,leftover}/` and the
core group modules `crates/core/src/channels/{marketplace_agents,agent_templates,agent_import,leftover}.rs`. All 26
rows are TAURI in `tauri-ipc.md`.

Done (commits: `227a375ea` WIP checkpoint of the paused work, `1b07fa0ba` this session):
- The paused edits compile: the clippy fixes, account routing as application-services.ts (`marketplace::authorized`,
  `with_absolute_avatar` and the install downloads use `services.marketplace_account()`, the child relay or the
  account; `marketplace::account_authorized` (always the account) for `templates::owned/publish/unpublish` and the
  avatar URL of `templates::get`, as `AgentTemplateService(centralAuth, ..., marketplaceAuth)`), the `child` relay pass
  of `tests/marketplace_parity.rs`, the `leftover::host` tests.
- RP-021 (filed to CATALOG, but `templates` is CATALOG-B's): `templates::contract::assert_no_secrets` uses
  `codebot_runtime::redaction::contains_secret` (the process registry, as `containsSecret` of `@codebot/logging`);
  `tests/qa_review_templates.rs` is no longer ignored and passes.
- RP-014, RP-015 (Windows paths of the import): fixed earlier; `tests/qa_review_import.rs` 2 pass here (a Windows run is
  still needed for the Windows case).
- `tests/hermes_parity.rs`: the replay also maps the `~/...` form of the temp root (`displayPath`), because TMPDIR is
  under the home folder on this Mac. No code change: TS `displayPath` does the same.
- Clippy (`--all-targets`) has no warning in CATALOG-B's files. `-D warnings` stops earlier in `codebot-providers`
  (`opencode_server.rs:249`, `result_unit_err`, CLIENT's untracked work), so run clippy without `-D` and filter.

Test results (`cargo test -p codebot-app-catalog --offline`): lib 45, crm 1, custom agents 1, hermes 1, import 1,
leftover 1, marketplace 1, qa_review_import 2, qa_review_secrets 1, qa_review_templates 1, skills 1: all pass.

Not verified: `cargo check -p codebot-core --tests` fails only in `channels/computer_use.rs:361` (WS-B, mid-edit), so
`cargo test -p codebot-core --lib -- channels` was not run this session. My four core modules compile.

Next steps, in order:
1. When `codebot-core` builds: `cargo test -p codebot-core --lib -- channels` (lib only, W-11).
2. A Windows run of `qa_review_import` (RP-014, RP-015).
3. Optional: translated dialog titles for the import (Electron uses `language.translate`; Rust sends the English
   source texts).

Known gaps: the skill rename keeps the frontmatter lines (the `yaml` library re-renders flow collections, folded
scalars and indentation); host-side upload functions of the remote import not ported; `resources/agent-import` must
be in the Tauri bundle (packaging, CORE3).

Open requests: CORE3: `agent-templates:take-pending-link` shows PORT in ipc-coverage, but the shell answers it
(`features/deep_links.rs` `TAKE_PENDING_AGENT_TEMPLATE`); please map it to the shell. RT-WIRE3: with an agent host,
`emit_event` should apply `leftoverEventForLocal` (`codebot_app_catalog::leftover::host::event_for_local`).

How to run:
```
. /Users/ibrahimbisen/OBC-Finish/tools/env.sh; cd $OBC/repo
$OBC/tools/heavy.sh cargo test -p codebot-app-catalog --offline --no-fail-fast
$OBC/tools/heavy.sh cargo clippy -p codebot-app-catalog --offline --all-targets --message-format=short   # filter crates/app-catalog
$OBC/tools/heavy.sh bun crates/app-catalog/tools/record-<leftover|import|hermes|marketplace>.ts   # record again, then biome check --write the fixture
```
