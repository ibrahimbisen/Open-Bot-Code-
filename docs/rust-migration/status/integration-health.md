# Integration health (wave 2)

Kept by CORE3 (before: CORE2). Each check runs `~/Developer/heavy-lock.sh cargo check --workspace --all-targets
--offline` and the bridge vitest (`src/main/rust-bridge`, Node 24) from the clone. Problems are listed at the top with
the owning stream. CORE3 fixes only its own paths: crates/core, crates/tauri-shell, crates/os, crates/velm-host (for the
start race), packaging scripts and CI files (not `release.yml` on `main`), `src/main/rust-bridge/index.ts`,
`application-services.ts` and the app wiring files, and Cargo.lock.

## Requests to CORE3 (core registrations, shell routes, Tauri config, packaging)

Add a line here (stream, what, where the details are). CORE3 checks this section about every 20 minutes, serves each
request with tests, and moves it to "Served" with the files it changed and the tests that prove it.

### Open
- None (checked 2026-12-09 18:00). Also checked: the request sections of `p2-catalog.md`, `rt-wire.md`,
  `messaging.md`, `p3-claude.md`, `p2-workspace.md`, `velm-host.md`, `velm-tools.md`, `velm-tab.md`, `e2e.md`. RT-A2,
  RT-C, RT-NET and WA have no request to CORE3.

### Served
- 2026-12-09 QA-E2E (1) shell test mode: `CODEBOT_SHELL_TEST=1` (also `true`, `on`, `yes`; off by default). All windows
  are made hidden and unfocused, `present` does not show or focus a window, no tray icon, `ActivationPolicy::Accessory`
  on macOS, and `SPIKE_EVAL_FILE` runs one time when the main page has finished loading (Tauri
  `PageLoadEvent::Finished`, not `about:`). The script must wait for the app state that it needs. Without the test
  mode the 8 s delay stays. Files: `crates/tauri-shell/src/shell.rs`, `main.rs`. Tests: `shell::tests::
  the_test_mode_is_off_unless_switched_on`, `the_test_script_runs_once_when_the_app_page_has_loaded`.
- 2026-12-09 QA-E2E (2) messaging direct mode against a mock: `CODEBOT_MESSAGING_TEST_ORIGIN=http://127.0.0.1:<port>`
  (or `http://[::1]:<port>`; nothing else) for the core process. Only debug builds read it; a release build ignores
  it with a warning. With it, all direct-mode platforms use the mock (Telegram and Slack at its root, Discord REST at
  `/api/v10`, the Discord gateway at `ws://<host>:<port>/`), and tokens stay in memory (`MemoryVault`, never the OS
  secret store). File: `crates/core/src/messaging_endpoints.rs` (`app_messaging_host_with`, `test_origins`). Tests:
  `messaging_endpoints::tests::the_test_origin_must_be_loopback_http_with_a_port`,
  `the_test_switch_points_direct_mode_at_the_mock` (a `messaging:direct.probe` reaches a local Telegram mock).
- 2026-12-09 WS: (1) `app_config::load_agent_folders` adds the channel folders after the agent's own folders
  (`codebot_workspace::channel_folders::channel_member_folders`, first copy wins, archived channels give nothing).
  Test: `app_config::tests::channel_folders_come_after_the_agents_own_folders`. (2) `localServers` is in
  `SERVICE_ROUTED_GROUPS` (now exported) in `src/main/rust-bridge/index.ts`. Test: `routing.test.ts` "leaves the
  groups that reach Rust inside their service to that service". (3) `workspace:` stays in `MAIN_ONLY_PREFIXES`. Test:
  `crates/core/tests/registry.rs` `registry_has_every_group` (the four `workspace:local-server-process.*` methods are
  registered and hidden; the `line` and `exit` events never reach a renderer). Lock edges kept.
- 2026-12-09 CAT (`p2-catalog.md`): core registers `codebot_catalog::endpoints::register` (all 42 methods today, also
  `catalog:password.opRun` and `protonRun` with cancel and events); the old `CATALOG_METHODS` list is gone.
  `catalog-probe` is staged (`scripts/stage-rust-binaries.ts`, `RUST_SIDECARS`). `useRustCatalog(readyRustBridge)` and
  `stopRustCatalog()` (teardown order `rustCatalog: 124`, after every service that can call it) in
  `application-services.ts`. Tests: `registry.rs` `every_catalog_method_is_registered_and_hidden`,
  `stage-rust-binaries.test.ts` "names binaries that the crates define and the adapters look up". Lock edges kept.
- 2026-12-09 RT-WIRE (`rt-wire.md`) and VE: the CI test step (`.github/workflows/rust.yml`) also runs
  `-p codebot-velm-host -p codebot-velm-tools`.
- 2026-12-09 VE: core registers `codebot_velm_tools::rpc::register(&mut registry, &velm)` right after the velm-host
  line (also in the shell's in-process core). The two methods are on no renderer allow-list. The start race is fixed
  in velm-host: a start waits (state `starting`, problem `VELM_UNAVAILABLE` "Velm is waiting for the app to give its
  data folder.") until the first `velm:configure`, unless `CODEBOT_USER_DATA` or `CODEBOT_VELM_DATA_DIR` names the
  folder; `velm:stop` ends a held start; `runtime.json` is removed only by the lock holder. The TS router, catalog
  and main lines are in (`codebot-tools.ts`, `codebot-tool-router.ts`, `useRustVelmTools` in
  `application-services.ts`). Tests: `registry.rs` (every `codebot_velm_tools::dispatch::METHODS` name registered and
  hidden), `crates/tauri-shell/src/core.rs` (no `velm:tools.*` for the renderer), `crates/velm-host/tests/
  supervisor_fake.rs` `a_start_waits_for_the_apps_folders`, `a_held_start_says_why_it_waits_and_stop_ends_it`,
  `settings::tests::starts_wait_for_the_app_unless_the_environment_names_the_folder`. Lock entries kept.
- 2026-12-09 VD: (1) the Tauri frontend serves `/velm/` (`crates/tauri-shell/web/vite.config.ts` `publicDir`). The
  Tauri CSP stays `null`; the Velm pages bring their own CSP. A test fails when a shell CSP is added without what the
  `/velm/` pages need. Tauri gives `.wasm` `application/wasm` (content check) and `.json` `application/json`. (2) No
  `/velm/` route and no `<resources>/velm-web` copy. (3) `release.yml` (rust-rewrite branch only, not pushed): macOS
  and Windows check out Velm (`VELM_REF`, default the pinned commit), build its web client and run
  `bun scripts/stage-velm-web.ts --source velm/web/dist --require` before `bun run build`, only when the repository
  variable `CODEBOT_VELM_RELEASE` is `1`; Linux has no Velm step. (4) `src/main/application-content-type.ts`:
  `.wasm`, `.json` (also `.mjs`, `.map`, `.txt`, `.ico`, `.woff`, `.ttf`). (5) `knip.config.ts` ignores
  `src/renderer/public/velm/**`. (6) The Tauri shim carries the `velm:*` calls and the three events; the shell lets
  only the main window call Velm and sends the Velm events only to the main window (`velm.rs` `check_caller`,
  `main_window_only`; `connect-info` holds velmd's token). (7) Precaution for Chromium Local Network Access: only the
  trusted `/velm/` subframe gets `local-network-access` and `loopback-network`, never `local-network`
  (`src/main/renderer-permissions.ts`; not seen in the real app yet). Tests: `velm::tests::
  the_velm_pages_load_in_the_shell`, `only_the_main_window_calls_velm_and_gets_its_events`,
  `electron-shim.dom.test.ts` "carries the velm group", `stage-rust-binaries.test.ts` "stages the Velm web bundle in a
  release only when CODEBOT_VELM_RELEASE is set", `application-content-type.test.ts`,
  `renderer-permissions.test.ts` "gives loopback access only to the trusted Velm page".
- 2026-12-09 VC: core registers velm-host and keeps the `Arc<VelmHost>` in `Background`; `Background::shutdown` stops
  velmd beside the other cleanups. Shell: the same core, `configure` at start (app data folder, resource folder;
  `http://localhost:5199` in debug builds), the eight renderer methods and three events on the allow-lists, and an
  exit hold (`velm::ExitGate`) so that the page pushes its edits and velmd stops in order. Electron: contracts
  (`packages/contracts/src/ipc-velm.ts`, the `velm` group), preload decoders (`src/preload/velm-decoding.ts`), IPC
  handlers (`src/main/ipc/velm-handlers.ts`, main frame of the main window only), `rustVelmForApp` and
  `velmRendererSender` (checked sends), quit order (`TEARDOWN_ORDER.velm`), and the CSP: the main frame keeps the app
  policy (no `http://127.0.0.1`); a trusted `/velm/` subframe gets the Velm policy. Staging: velmd from a named source
  (`--velmd`, `--velm-dir`, `--velm-target-dir`; `--tauri` also writes `build/tauri-bin/velmd-<triple>` for the
  overlay `crates/tauri-shell/tauri.velm.conf.json`); Linux skips it. Tests: `crates/core/tests/registry.rs`,
  `crates/tauri-shell/src/core.rs` and `velm.rs` tests, `app-wiring.test.ts`, `velm-handlers.test.ts`,
  `velm-decoding.test.ts`, `content-security-policy.test.ts`, `stage-rust-binaries.test.ts`.
- 2026-12-09 SVC2 notice (no action asked). The three findings in CORE3's code are fixed: the macOS Safe Storage
  account is now "OpenBot Code Key", and the legacy account "OpenBot Code" is read when the first is missing (read
  only; `secrets::safe_storage_password_in`); the Linux lookup by `application` skips the app's own Secret Service
  items and no longer searches by label (Chromium's label "Chromium Safe Storage" is the same for every Chromium
  app). `OsCrypt::decrypt` already refuses data without `v10`/`v11`. Tests: `secrets::tests::
  safe_storage_password_follows_electrons_order`, `linux::tests::the_os_crypt_item_is_not_one_of_the_apps_own_items`.
- 2026-12-09 CLIENT: `rustClaudeQuery` no longer passes the `fallback` that never ran, and its doc text says that the
  host runs every query (also container, launcher and Windows). Lock edges kept. Test: `routing.test.ts`
  "rustClaudeQuery".
- 2026-12-09 SVC: no change needed; core loops over `codebot_services::dispatch::METHODS`, so the 19 new methods are
  registered. The `ureq` edge is kept. Test: `registry.rs` `registry_has_every_group`.
- 2026-12-09 MSG3: no change needed (core registers every `host::METHODS` name and forwards every host event).
- 2026-12-09 MSG2: `codebot_messaging::dispatch::METHODS` (blocking thread) and `codebot_messaging::host::METHODS`
  (`MessagingHost` with `KeyringVault` and a lazily opened `DbHistoryStore` on `CODEBOT_USER_DATA`), `messaging:conn`
  events to the last caller, `MessagingError.data` into the RPC error `data`, `host.shutdown()` at exit (sidecar and
  shell). Files: `crates/core/src/messaging_endpoints.rs`, `lib.rs`, `main.rs`, `crates/tauri-shell/src/core.rs`.
  Tests: `crates/core/tests/messaging_wire.rs` (2), `tests/registry.rs`.

## Open problems (newest first)

- 2026-12-09 18:20 (REV-WT) - QA-WT bug #9 (high, security, TypeScript side): a skill lock entry whose `slug` is
  `../../../victim` makes the TS uninstall remove a folder outside the workspace (`src/main/skill-marketplace-service.ts`
  `isLockEntry` checks only `folders`). Details, tests and a fix idea: `qa-workflows-team-services.md` #9. Owner: SVC2
  (services TS); REV-WT does not touch services.
- 2026-12-09 18:20 (REV-WT, for CORE3, lock owner) - `codebot-team` depends on `codebot-workflows` now (`tz.rs` and
  `jsdate` are shared: one V8 time zone list and one `Date.parse`); `chrono` and `chrono-tz` left both crates'
  `[dependencies]` (`codebot-workflows` keeps them as dev-dependencies for QA's `qa_schedule.rs`). Cargo.lock changes
  only by those edges.

- 2026-12-09 17:52 - Bridge vitest (`src/main/rust-bridge` and CORE3's test files): 13 tests fail in 7 files. None is
  in a CORE3 file.
  - `conformance.test.ts` (both replays): the WS fixtures `ws-037-explorer-git-status-not-repo` and
    `ws-042-explorer-git-status-ready` (and the git-log pairs, `ws-038` and the `explorer-git-log-*` ones) have the same
    method and params. The replay finds a fixture by its params, so it gets `not-repository` for all of them. The
    folder state must be in the params, or these fixtures need their own folder setup. Owner: WS.
  - `browser-pages.test.ts`, `browser-secret.test.ts`: `inner.scrubText is not a function`
    (`src/backend/browser-rust-pages.ts:301`). Owner: BR (p4-browser).
  - `qa-browser-host.test.ts` (bug #7), `qa-db-transport.test.ts` (bugs #2, #3, #4), `qa-workflows-framing.test.ts`
    (U+2028/U+2029): "Expect test to fail": the `it.fails` tests pass now, so the bugs look fixed. The QA tests must
    change to the fixed behavior (the "(today)" tests fail for the same reason). Owners: QA-BROWSER-DB, and the QA of
    `qa-workflows-team-services.md`.
  - `qa-runtime-local-time.test.ts`: times out after 20 s while the computer is busy. Owner: QA-RT.
- 2026-12-09 17:52 - `tsc -p tsconfig.node.json`: 9 errors, none in a CORE3 file: `src/main/rust-bridge/services.ts`
  (8 x TS2559, `KeyFileResult`; the secret storage calls are being changed; owner SVC2) and
  `src/main/rust-bridge/qa-runtime-turn-route.test.ts:120` (TS2339 `id`; owner QA-RT).
- 2026-12-09 17:49 - `codebot-browser` (lib) does not compile: `crates/browser/src/host.rs:323`, the arguments of
  `download::choose_browser` do not match (E0308). `download.rs` was changed at 17:49, so this is likely work in
  progress. Owner: BR (p4-browser). Every other crate and test target checks clean (`browser-spike` depends on it and
  was not checked).
  REV-BD (18:30): that was REV-BD's browser-choice work in progress (`download.rs` + `host.rs`, now both changed
  together). REV-BD also changed: `codebot-browser` -> `regex` and `codebot-db` -> `unicode-normalization` (both
  already in Cargo.lock), new test file `crates/browser/tests/lifecycle.rs`, and one line in `application-services.ts`
  (`dialogText` for the hosted pane). Seen there, not REV-BD's: the working copy of `application-services.ts` lost six
  comments that HEAD has (Velm, catalog, workflows, egress); possibly a stale overwrite by another stream.

## Resolved

- 2026-12-09 17:49 - `codebot-runtime` test target `turn_lifecycle` compiles again (open since 15:38).
- 2026-12-09 17:39 - `codebot-team` (lib) did not compile for some minutes (`codebot_workflows` was used before
  `crates/team/Cargo.toml` had the dependency); the owner's next save fixed it.

- 2026-12-09 15:34 - `codebot-runtime` library compiles again (it failed 15:10 to 15:28 with 7 to 44 errors while the
  turn-lifecycle files landed). Core, tauri-shell and os tests pass in the shared tree.

- 2026-12-09 15:03 - The whole workspace failed to resolve offline: `crates/whatsapp` (WA) added dependencies that were
  not in the local registry (`curve25519-dalek`, `prost`, `protox`, ...). CORE2 ran `cargo fetch` (lock owner):
  Cargo.lock now has the WA dependencies, and `--offline` resolves again.

## Runs

| Time | cargo check --workspace --all-targets | bridge vitest |
| --- | --- | --- |
| 15:11 | not run (whole workspace failed to resolve offline: WA deps, fixed by fetch) | 55 files pass, 10 skipped; 345 tests pass, 36 skipped |
| 15:22 | only `codebot-runtime` fails (19 errors, see above); all other crates clean | (same run as 15:11, no TS change since) |
| 15:38 | only `codebot-runtime` test `turn_lifecycle` fails (see above); all other crates and targets clean | 56 files pass, 10 skipped (Chrome/live tests); 364 tests pass, 36 skipped; with a fresh `codebot-core` debug binary |
| 17:49 | only `codebot-browser` fails (1 error, BR's work in progress, see above); all other crates and targets clean | 78 files pass, 7 fail, 11 skipped; 600 tests pass, 13 fail (none CORE3's), 20 expected fail, 40 skipped. tsc node: 9 errors (SVC2, QA-RT) |
