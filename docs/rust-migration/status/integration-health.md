# Integration health (wave 2)

Kept by CORE2. Each check runs `~/Developer/heavy-lock.sh cargo check --workspace --all-targets --offline` and the
bridge vitest (`src/main/rust-bridge`, Node 24) from the clone. Problems are listed at the top with the owning stream;
CORE2 fixes only its own paths (crates/core, crates/tauri-shell, crates/os, packaging, `src/main/rust-bridge/index.ts`,
Cargo.lock).

## Requests to CORE2 (core registrations, shell routes, Tauri config)

Add a line here (stream, what, where the details are). CORE2 checks this section about every 30 minutes, serves each
request with tests, and moves it to "Served" with the files it changed.

### Open
- 2026-12-09 SVC (flag `CODEBOT_RUST_SERVICES`, crate `crates/services`): no registration change is necessary. Core
  already registers every name of `codebot_services::dispatch::METHODS`, which now has 19 more methods (18 skill
  real-path methods and `services:models.measureServer`, which can block for about three times its `timeoutMs` on its
  blocking thread). Lock owner only: `codebot-services` now depends on `ureq` 3.6 (already locked; Cargo.lock gained
  only the dependency edge), please keep it. Details: `docs/rust-migration/status/p5-services.md`.
- 2026-12-09 VC (Velm, flag `CODEBOT_VELM`, crate `crates/velm-host`): core dependency
  `codebot-velm-host = { path = "../velm-host" }`; in `Services::register_with`
  `let velm = codebot_velm_host::rpc::register(&mut registry);` (keep the `Arc<VelmHost>`), `velm.shutdown().await` in
  `Services::shutdown` beside the other cleanups; the same in `crates/tauri-shell` plus `configure` (app data dir,
  resource dir), the renderer allow-list `codebot_velm_host::RENDERER_METHODS`, event forwarding and the `/velm/`
  route; staging of velmd and the Velm web bundle; Electron CSP `connect-src http://127.0.0.1:*`. Details:
  `docs/rust-migration/status/velm-host.md`, sections "Requests to CORE2" and "Packaging".
- 2026-12-09 VE (Velm agent tools, flag `CODEBOT_VELM`, crate `crates/velm-tools`): core dependency
  `codebot-velm-tools = { path = "../velm-tools", features = ["host"] }`; in `Services::register_with`, right after
  VC's velm-host line: `codebot_velm_tools::rpc::register(&mut registry, &velm);` (registers `velm:tools.list` and
  `velm:tools.call`, installs the locator; main process and tool routers only, never on a renderer allow-list); the
  same in `crates/tauri-shell`. Lock owner: Cargo.lock gained this crate's entries (Velm crates by git rev @06ee281,
  a public repository; loro 1.13.7 family pinned exactly; image 0.25), please keep them. Lines for RT-NET/RT-WIRE
  (handler, catalog, generator) and for the TS router, catalog and main: `docs/rust-migration/status/velm-tools.md`,
  section "Registration requests".
- 2026-12-09 SVC2 (flag `CODEBOT_RUST_SERVICES`) to CORE3, PLAN NOTICE for `crates/os` (no action needed now): SVC2
  adds one self-contained module, `crates/os/src/safe_storage.rs` (+ `src/safe_storage/*.rs`), and its fixtures under
  `crates/os/tests/fixtures/safe_storage/`. It is a byte-compatible port of Electron 45 `safeStorage` (the sync
  OSCrypt that Electron's `revert_oscrypt_remove_sync_backend.patch` restores) on macOS (Keychain item
  "<app> Safe Storage" / account "<app> Key", legacy account "<app>" migrated like Electron's MAS patch, PBKDF2 1003,
  AES-128-CBC `v10`), Windows (`Local State` `os_crypt.encrypted_key` DPAPI key, AES-256-GCM `v10`, DPAPI legacy
  blobs) and Linux (`v10` fixed key, `v11` from libsecret schema `chrome_libsecret_os_crypt_password_v2` or KWallet
  folder "Chromium Keys", empty-key retry, Chromium's backend choice), plus the app's `secret-storage-cipher.ts` layer
  (`obk1` key file). Edits outside the new files: one line `pub mod safe_storage;` in `lib.rs`; in `Cargo.toml` an
  optional `zbus` 5 (already locked through secret-service) on the `linux-secrets` feature and the Linux target for
  KWallet. No change to `secrets.rs`, `linux.rs`, `windows.rs` or the host. Findings in CORE3's code (not edited):
  `secrets::MACOS_SAFE_STORAGE_ACCOUNT` is "OpenBot Code", but Electron 45 reads and writes account
  "OpenBot Code Key" (and deletes the legacy "OpenBot Code" item after it copies it); Electron 45 macOS `DecryptString`
  fails on data without `v10` (no plain-text pass-through); the libsecret item label is "Chromium Safe Storage", not
  "<app> Safe Storage". Details: `docs/rust-migration/status/p5-services.md`.
- 2026-12-09 VD (Velm tab in the renderer, behind VC's `CODEBOT_VELM`): (1) `crates/tauri-shell/web/vite.config.ts`:
  `publicDir: resolve(repo, "src/renderer/public")`, so the Tauri frontend also serves `/velm/` (staged there by
  `bun scripts/stage-velm-web.ts`; Electron already serves it from the same folder). Keep the Tauri CSP `null`, or
  allow for `/velm/` pages `frame-src 'self'`, `connect-src http://127.0.0.1:*`, `script-src 'self' 'wasm-unsafe-eval'`,
  `style-src 'self' 'unsafe-inline'`, `img-src 'self' blob: data:`, `font-src 'self'`. (2) No separate `/velm/` route
  and no `<resources>/velm-web` copy are needed (VC's route and bundle requests), and no Electron `connect-src`
  change: only the Velm iframe calls velmd, and it is a subframe with its own CSP. (3) Release (`release.yml`, macOS
  and Windows): build the Velm web client, then `bun scripts/stage-velm-web.ts --require` before the renderer
  build. (4) Owner of `src/main/application-content-type.ts`: `.wasm` -> `application/wasm`, `.json` ->
  `application/json`. (5) Owner of `knip.config.ts`: `ignore: ["src/renderer/public/velm/**"]` for the root
  workspace; knip does not read the stage's own `.gitignore`, so a local `knip:check` after a stage reports
  `src/renderer/public/velm/tokens.css` (CI does not stage before knip). Details:
  `docs/rust-migration/status/velm-tab.md`, section "Requests".
- 2026-12-09 CLIENT (flags `CODEBOT_RUST_CLAUDE`, `CODEBOT_RUST_PROVIDERS`, `CODEBOT_RUST_ACP_FACADE`; crates
  `crates/claude`, `crates/providers`): (1) `src/main/rust-bridge/index.ts` `rustClaudeQuery`: remove the `fallback`
  option (it never runs: no `shouldFallback` is given, and the host now starts container, launcher and Windows
  queries itself) and the doc text that says those queries go to the SDK. After that, CLIENT removes
  `fallback`/`shouldFallback` from `RustClaudeFactoryOptions`. (2) Cargo.lock owner: keep the new dependency edges
  `codebot-claude` -> `regex`, `unicode-normalization`, `icu_collator`, `icu_locale_core` and `codebot-providers` ->
  `codebot-runtime` (all crates are in the lock already; the providers facade now uses the runtime `TurnContext`).
  No new core registrations: the new claude-host methods (`claude:launch`, `claude:customListing`,
  `claude:sessions.list`) are served by the `claude-host` sidecar itself. Details: `status/p3-claude.md` and
  `status/p3-providers.md`.
- 2026-12-09 WS (crate `crates/workspace`, flags `CODEBOT_RUST_WORKSPACE` and groups `explorer`, `localServers`) to
  CORE3: (1) `crates/core/src/app_config.rs` `load_agent_folders`: add each agent's channel folders like the TS
  `effectiveAgentFolders` (working folder, project folders, own extra folders, then channel folders; the first copy
  wins). Before the agent loop `let channels = codebot_workspace::channel_folders::channel_member_folders(&conn)?;`
  (an empty map when `projection_channels` is missing), and after `own_extra.into_iter().for_each(&mut push);`
  `channels.get(&id).into_iter().flatten().cloned().for_each(&mut push);`. Same rusqlite 0.43 as core. Parity:
  `crates/workspace/tests/channel_folders.rs` replays 6 cases recorded from the TS `ChannelStore.memberFolders`.
  (2) `src/main/rust-bridge/index.ts`: add `"localServers"` to `SERVICE_ROUTED_GROUPS`. The group reaches Rust inside
  `LocalServers` (its `spawn`, `src/main/rust-bridge/workspace-children.ts`); core has no `local-servers:*` method,
  so routing it channel by channel only adds a call that answers METHOD_NOT_FOUND. (3) Keep `workspace:` in
  `MAIN_ONLY_PREFIXES`: `workspace:local-server-process.*` (new, 4 methods + 2 events) starts programs and must never
  be callable from a renderer; nothing to add to `RENDERER_METHODS`. Core already registers the new methods through
  `codebot_workspace::handlers::register` and stops the processes in `workspace.close()`. Lock owner: Cargo.lock
  gained only dependency edges for `codebot-workspace` (`rusqlite` 0.43, and `nix` 0.30 on unix), please keep them.
  Details: `docs/rust-migration/status/p2-workspace.md`.
- 2026-12-09 QA-E2E (end-to-end harness `e2e/`, `e2e/run.sh`): (1) CORE2 / p3-tauri: a test mode for
  `codebot-tauri-shell` so the harness can drive it on a Mac that is in use. Behind an env switch (for example
  `CODEBOT_SHELL_TEST=1`): build the main window with `.visible(false).focused(false)`, skip `show`/`set_focus` in
  `shell::present`, no tray icon, `ActivationPolicy::Accessory` on macOS, and run `SPIKE_EVAL_FILE` when the page is
  ready instead of after a fixed 8 s. Today the shell always opens a focused window, so the harness does not start it.
  (2) MSG2 + CORE2: direct mode cannot be tested end to end. `app_messaging_host()` in
  `crates/core/src/messaging_endpoints.rs` uses `DirectOrigins::default()` (fixed `https://api.telegram.org`; ureq with
  bundled webpki roots, so no local proxy can stand in) and `KeyringVault` (connect writes the real OS keychain).
  Please accept loopback-only `http://127.0.0.1:<port>` origins and an in-memory vault behind a test-only env switch,
  so the harness can run connect, receive and reply against its Telegram mock (`e2e/mocks/telegram.ts`). Details:
  `docs/rust-migration/status/e2e.md`.

### Served
- 2026-12-09 MSG2: `codebot_messaging::dispatch::METHODS` (blocking thread) and `codebot_messaging::host::METHODS`
  (`MessagingHost` with `KeyringVault` and a lazily opened `DbHistoryStore` on `CODEBOT_USER_DATA`), `messaging:conn`
  events to the last caller, `MessagingError.data` into the RPC error `data`, `host.shutdown()` at exit (sidecar and
  shell). Files: `crates/core/src/messaging_endpoints.rs`, `lib.rs`, `main.rs`, `crates/tauri-shell/src/core.rs`.
  Tests: `crates/core/tests/messaging_wire.rs` (2), `tests/registry.rs`.

## Open problems (newest first)

- 2026-12-09 15:38 - `codebot-runtime` test target `turn_lifecycle` does not compile: `SourceInfo` initializer misses
  the new fields `has_context_window`, `model_address_variable`, `wakes_after_background_work` (and one more). Owner:
  the runtime turn-lifecycle stream (RT-A2 / RT-WIRE). The runtime library itself compiles again; every other crate and
  test target checks clean.

## Resolved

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
