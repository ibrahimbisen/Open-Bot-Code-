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
- 2026-12-09 TAURI-COMPAT (renderer compat sweep; details in `tauri-compat.md`). **A test mode that renders, plus a
  snapshot command**, so the e2e harness can walk every screen of the real shell without a visible window. Today the
  test-mode window is hidden, so WebKit stops `requestAnimationFrame` at once and suspends the page about 8 s after load
  (e2e/perf saw it): Monaco, dockview and every rAF-driven view never paint, and nothing can be driven after 8 s.
  All of it verified on this Mac (macOS 27) in a WKWebView test host (`e2e/webkit/wk-runner.swift`): with the steps
  below rAF runs at full rate, `document.visibilityState` is `"visible"`, nothing shows on screen and nothing takes
  the focus. Please, only when `CODEBOT_SHELL_TEST=1` and `CODEBOT_SHELL_TEST_RENDER=1` (both off by default):
  1. Builder (`shell.rs` `builder`): `.background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)`
     (wry sets `WKPreferences.inactiveSchedulingPolicy = none`, macOS 14+).
  2. After `build()`, macOS: the NSWindow gets `setAlphaValue(0.0)`, `setIgnoresMouseEvents(true)`, then
     `orderBack(None)` (ordered in, so WebKit counts it as visible, but invisible, click-through, never key, no
     activation; keep `visible(false)` out of the builder in this mode). On its WKWebView (`with_webview` ->
     `inner()`): if it `respondsToSelector:` `_setWindowOcclusionDetectionEnabled:`, send it `NO` (private WebKit SPI;
     without it the window behind other windows counts as occluded and rAF stops again).
  3. A command `shell_test_snapshot { name }`: refuses unless both switches are on; `name` only `[A-Za-z0-9._-]`, at
     most 120 chars; WKWebView `takeSnapshotWithConfiguration:` (a `WKSnapshotConfiguration` with
     `afterScreenUpdates = YES`) -> `NSImage` -> `CGImage` -> `NSBitmapImageRep` PNG -> `<SPIKE_REPORT_DIR>/<name>.png`;
     answers `{file, width, height}`. Windows and Linux may answer "unsupported" for now (WebView2 `CapturePreview`,
     `webkit_web_view_get_snapshot` later).
  The page side (walk script, Chromium twin, layout and pixel compare) is ready in `e2e/webkit/` and uses
  `__TAURI__.core.invoke("shell_test_snapshot", {name})` when it runs inside the shell.
  Also note: a binary built with `--features tauri/custom-protocol` (e2e/perf `build.sh`) is not a dev build, so
  tauri-codegen does not embed `Info.plist`; without `NSMicrophoneUsageDescription` WKWebView hides
  `navigator.mediaDevices` (verified: `undefined` without the plist, an object with it), so voice input cannot work in
  such a binary. Bundled `.app`s are fine. Use dev builds (or a bundle) for any test that needs the microphone.
- 2026-12-09 ISLAND-DOCK (Dynamic Island, agent dock, browser Picture in Picture; details in `island-dock.md`). All off
  unless `CODEBOT_TAURI_OVERLAYS=1`. Please:
  1. Take over the wiring lines that are already in (each marked `ISLAND-DOCK`): `crates/tauri-shell/src/main.rs`
     `mod overlays;`, the dispatch `if overlays::handles(&channel) { return overlays::call(&app, webview.label(),
     &channel, &args).await; }` before `native::handles`, `overlays::setup(&handle, user_data_dir(&handle));` after
     `open_main_window`, `overlays::before_start(..)` at the start of `main` (Linux: GDK_BACKEND=x11 before GTK when
     the XWayland marker is there), and `overlays::shutdown(handle);` first in `RunEvent::Exit`;
     `crates/tauri-shell/Cargo.toml` target dependencies (objc2 0.6, block2 0.6, objc2-foundation/objc2-app-kit 0.3;
     windows 0.61; gtk/gdkx11 0.19, x11-dl 2.21, all already in Cargo.lock); `crates/tauri-shell/web/src/main.tsx`
     (overlay groups in `createMock`, `?surface=` start); new `crates/tauri-shell/capabilities/overlays.json`
     (windows `island-*`, `dock-*`, `pip-*`).
  2. Send app events only to the windows that listen: `main.rs` `events.emit("codebot://ipc", ..)`, `native.rs`
     (`update:event`, `update:preference-event`), `shell.rs` (`app:chat-windows`, `shell:deep-link`) broadcast to every
     web view, so each island, dock and Picture in Picture window gets every agent event too (Electron sends them to
     the main and chat windows only). For example `emit_filter("codebot://ipc", message, |target| matches!(target,
     EventTarget::WebviewWindow { label } if label == "main" || label.starts_with("chat-")))`. The overlays send their
     own events with `emit_to`.
  3. When the agent service is in the core: connect `Overlays::agent_action` (`src/overlays/mod.rs`), the one place
     for the island's critical actions (`performDynamicIslandCriticalAction`) and the dock's send/start-thread
     (`sendMessage` in `application-services.ts`). Until then they fail with `error.app.notReady`, as Electron does
     before its services start.
- 2026-12-09 QA-E2E (4) `codebot-core` does not end on `shutdown` while a service keeps the client's event sink.
  Seen at every quit in e2e run `full-4` with the flag sets `runtime`, `runtime-turns`, `runtime-data`, `messaging`,
  `whatsapp` and `all` (`core`, `db-areas`, `team`, `services`, `workspace`: no): 2 s after the quit the app logs "The
  Rust sidecar did not exit after shutdown, sending SIGTERM.", 1 s later the core logs "the output did not flush in
  time" and "shutting down reason=Requested". Each quit takes 3.1 s instead of 0.1 s, and the services' cleanup runs
  only after the SIGTERM (the client sends SIGKILL 2 s after it). Cause, read in the tree (not tested): `serve`
  (`crates/bridge/src/server.rs`, shutdown step 4) drops `out_tx` and waits up to `shutdown_grace` (3 s) for the
  writer task, which ends only when every sender is gone; clones of `call.events` stay in services:
  `crates/runtime/src/rpc.rs:70,95` (`link.attach(BridgeSink(call.events.clone()))`),
  `crates/core/src/messaging_endpoints.rs:145`, `crates/whatsapp/src/host.rs:499`, and the OS launcher in
  `crates/core/src/lib.rs:195`. Possible fixes: the writer ends on a token after it has written what is queued, or
  `EventSink` keeps a `WeakSender`. The e2e `shutdown` scenario checks this now (`rustSidecarsStoppedOnRequest`).
- 2026-12-09 QA-E2E (3) shell test mode, the start still activates the app: `main.rs` sets
  `ActivationPolicy::Accessory` in `setup`, but Tauri 2.13 runs `setup` at `RunEvent::Ready` (`app.rs`
  `make_run_event_loop_callback`), after tao 0.38 `app_state.rs` `launched()` has applied the default Regular policy
  and called `activateIgnoringOtherApps(true)`. So `CODEBOT_SHELL_TEST=1` still gives a Dock icon and makes the shell
  the active app for a moment (keys the user types go to it). Please, in the test mode only: build the app with
  `tauri::Builder::activate_ignoring_other_apps(false)`, and set the policy before the loop runs (`let mut app =
  builder.build(ctx)?; app.set_activation_policy(ActivationPolicy::Accessory); app.set_dock_visibility(false);
  app.run(..)`; while `run` has not started, `App::set_activation_policy` goes to the runtime directly). The harness
  does not start the shell until then (`e2e.md`, Not covered).
- 2026-12-09 REV-VOBC (Velm tab; QA-2, High, in Velm's `docs/embed/qa-velm.md`: wry cancels every download from the
  Velm iframe, yet the board says "Exported"): **the Tauri save for Velm exports.** The renderer now sends
  `files: "host"` in `velm:init` and calls `window.codebot.velm.saveFile({name, mime, bytes})` (channel
  `velm:save-file`, `VelmSaveFileInput` -> `VelmFileSaved {saved}` in `packages/contracts/src/ipc-velm.ts`; `bytes` a
  `Uint8Array` of at most 512 MiB; `name` already passes `isVelmSaveFileName`). Electron is done
  (`src/main/velm-save-file.ts`, `velm-handlers.ts`, one line in `src/main/index.ts`). Please, in the shell:
  1. Handle `velm:save-file` in the shell itself, not in the core (it is not in `RENDERER_METHODS` and must not be:
     the core has no window). Main frame of the main window only, like the other `velm:*` calls. Show the native save
     panel (tauri-plugin-dialog, parented to the main window): start in Downloads with `name`, one filter for its
     extension (`png` "PNG image", `pdf` "PDF document", `svg` "SVG image", `csv` "CSV files", `velm` "Velm board
     backup"; the same i18n keys `dialog.filter.*` as Electron). Write to a temporary file beside the chosen path,
     then rename it over the path, so a failed write leaves no half file and keeps the old one. Answer `{saved: true}`;
     `{saved: false}` on cancel (Velm then says nothing); when the write fails, reject with the system's reason,
     starting with the errno name as Node does (`io::ErrorKind::PermissionDenied` -> "EACCES: permission denied",
     `StorageFull` -> "ENOSPC: ...", `ReadOnlyFilesystem` -> "EROFS: ...", `NotFound` -> "ENOENT: ..."). The
     renderer turns that into the app's own sentence (`userErrorMessage`) and answers Velm
     `{saved: false, error: "<that sentence>"}` (protocol.md, VA's `error` field), which the board shows as
     "Could not save X: <error>."; any other text is passed on as one line of at most 300 characters.
  2. Do not send the bytes through JSON: `ipc_invoke` serializes its args, and a `Uint8Array` becomes an object with
     one key per byte. In the shim, send `velm:save-file` as a raw body, for example
     `invoke("velm_save_file", input.bytes, { headers: { "x-velm-name": encodeURIComponent(input.name), "x-velm-mime": input.mime } })`,
     read `tauri::ipc::InvokeBody::Raw` in the command, and check name, type and size again in Rust (the
     `isVelmSaveFileName` rules: no folder, no `\ / : * ? " < > |`, no control character, no leading or trailing dot
     or space, not a Windows device name, at most 200 characters).
  3. Tests for the five formats (png, pdf, svg, csv, velm: written byte for byte), cancel (`saved: false`, no
     error), a folder that may not be written (rejects with "EACCES: ..." and leaves no file), a failed write that
     keeps the old file, the main-window check, and the shim's raw call. The renderer already tests a Tauri-style
     string rejection (`velm-session.test.tsx` "tells Velm why a save failed..."). The renderer side and its tests are in
     `src/renderer/src/features/velm/` (`velm-session.test.tsx` "saves each of the five export formats...").
  Until this is in, a Tauri export ends in Velm's "Could not save X: ..." (no longer the false "Exported").
  REV-VOBC 20:40: served by CORE3 (`crates/tauri-shell/src/velm_save.rs`, `core-shell.md`); checked against the
  renderer: the shim's rejection ("Error invoking remote method 'velm:save-file': Error: EACCES: ...") gives the same
  permission sentence as Electron (`velm-session.test.tsx`). Only the run in the real WKWebView app is left (QA-VELM).
- 2026-12-09 SVC2: **register the Bitwarden host methods with an event sink.** `codebot_services::bw_host::METHODS`
  (8 names, `services:bw.host.load`, `status`, `connect`, `connectWithApiKey`, `disconnect`, `dispose`, `loginsFor`,
  `secretFor`) are not in `dispatch::METHODS`, because they send events. Please register them like `register_os`:
  1. One shared `Arc<Mutex<Option<EventSink>>>`; each call stores its `call.events` there first (the newest caller
     gets the events). An `Emitter` (`Arc<dyn Fn(&str, Value) + Send + Sync>`) puts `(name, payload)` into an
     unbounded channel; one task forwards each item with `sink.emit(name, payload)`. The emitter is called from any
     thread at any time (the API key connect runs on a thread of its own, the 8-hour idle timer ends a session), and
     often with a lock held, so it must never block or await.
  2. Run `bw_host::call(&call.method, &call.params, &emitter)` with `tokio::task::spawn_blocking`: one call can block
     for minutes (each CLI run up to 30 s, an unlock is several runs, a first unlock can download the CLI), and a
     `disconnect` must run while another call blocks (it stops that call's CLI run). Map errors like
     `register_services` (`RpcError::new(e.code, e.message)`).
  3. Order: events that a call sends should reach the client before its reply. Simple way: after `spawn_blocking`
     returns, send a flush marker through the same channel and await it before the reply. (The app puts statuses in
     order with `instance` and `seq` in any case, but without this a listener can miss a status between two.)
  4. Event names: `services:bw.changed`, `services:bw.log`, `services:bw.keyFileMade` (`bw_host::EVENT_PREFIX`). Main
     process only: not for the renderer allow-list.
  5. Tests: the 8 names in `registry.rs`; one wire test with a temporary folder: `services:bw.host.status` with
     `host: {storePath, dataDirectory, cliInstall: null}` and `storage` with `available: false` (no key store is read,
     no record file) gives `{instance, seq: 0, status: {connected: false, ...}, value: null, keyFileMade: null}`, then
     `services:bw.host.dispose`.
  The app side is done: `BitwardenConnectorService` runs in Rust when `services:bw.host.load` answers (else in
  TypeScript; until this is in, the core answers -32601 and the TypeScript service runs). Details:
  `p5-services.md`, "Bitwarden host". The probe (`services-probe`) already serves these methods with events, for
  the vitest `src/main/rust-bridge/services-bitwarden.test.ts`.
- Checked 2026-12-09 18:00 (before the line above): none open. Also checked: the request sections of `p2-catalog.md`, `rt-wire.md`,
  `messaging.md`, `p3-claude.md`, `p2-workspace.md`, `velm-host.md`, `velm-tools.md`, `velm-tab.md`, `e2e.md`. RT-A2,
  RT-C, RT-NET and WA have no request to CORE3.
- 2026-12-09 MIGRATE (first-run migration from the Electron app, decision D6; details in `migration.md`). New crate
  `crates/migrate` (`codebot-migrate`, deps: `codebot-os`, rusqlite, serde, sha2, base64, sysinfo, nix; Cargo.lock
  gains only the crate). Items 1 and 5 wait for the user's D6 answer (the manager asks); 2 to 4 can go in now, they do
  nothing on a folder without Electron data:
  1. `tauri.release.conf.json` (and `tauri.conf.json` for release runs): `"identifier": "app.codebot.desktop"`.
  2. `main.rs` `user_data_dir()`: `CODEBOT_USER_DATA` > `--user-data-dir <dir>` (or `=<dir>`) >
     `codebot_migrate::paths::electron_user_data(Os::current(), &Env::from_process(), None)` > `app_data_dir()`; the
     core gets the same folder (`core::services_config`, which today uses the current folder when the env var is unset).
  3. In `setup`, before `Core::start` (on a thread, with a small "Updating your data" window if it takes over 1 s):
     `codebot_migrate::run(&codebot_migrate::Options::in_place(data.clone()))`. `Blocked(why)`: message "Quit the
     other OpenBot Code app first" and exit (do not open the folder). `Interrupted(why)`: warn and go on (nothing was
     changed). `Migrated(report)`: log `report.text()` (warn when `!report.ok()`).
  4. Main window builder: when `engine::finished_run(&data)` is `Some(id)` and
     `renderer::seed_script(&data.join("migration"), &id, &["tauri://localhost", "http://tauri.localhost",
     "https://tauri.localhost"])` is `Some(js)`, add `.initialization_script(&js)`. Two commands for the main window:
     `migration_renderer_backdrop {id}` -> `tauri::ipc::Response::new(renderer::backdrop_bytes(&migration_dir, &id)?)`
     and `migration_renderer_seeded {report: renderer::SeedReport}` -> `renderer::confirm_seed(&migration_dir, &report)`.
     Checked in Node with fake web APIs on the real fixture: 361 keys exact, 2 backdrops by hash, quota failure path,
     second run is a no-op, foreign origin untouched.
  5. Re-apply the login item from `codebot-app-behavior-preference-v1.json` (the old entries point to the Electron
     executable on Windows and Linux); read the window state from `codebot-main-window-state-v1.json`; hold a lock
     while running that the last Electron release can see (it must not open the same folder at the same time); on
     Windows the installer removes the Electron install (its NSIS folder differs).

### Served
- 2026-12-09 WA2 (no written request; `codebot_whatsapp::host` says its methods are the core's, and
  `rustWhatsAppForApp` calls them on the core connection): core registers every `whatsapp:*` name
  (`codebot_whatsapp::host::register`) and keeps the host in `Background::whatsapp`; `Background::shutdown` stops it
  beside the messaging host. `whatsapp:` is in `MAIN_ONLY_PREFIXES`, and `whatsapp:host` and `whatsapp:conn` never
  reach a renderer. The WhatsApp host and the direct-mode host share one history store
  (`messaging_endpoints::app_history`). Before this, every call with `CODEBOT_RUST_WHATSAPP=1` failed with
  "method not found". Files: `crates/core/Cargo.toml`, `src/lib.rs`, `src/domain_endpoints.rs`,
  `src/messaging_endpoints.rs`, `crates/tauri-shell/src/core.rs` (tests), Cargo.lock. Tests:
  `crates/core/tests/whatsapp_wire.rs` `whatsapp_methods_are_registered_and_hidden_from_the_renderer`,
  `whatsapp_host_answers_over_the_sidecar_protocol` (init, `not_ready`, `other_root`, a store opens in the app's
  folder, `opened` and `closed` events reach the caller, unknown handle, shutdown within 3 s);
  `crates/tauri-shell/src/core.rs` `lists_real_files_through_the_in_process_bridge`,
  `internal_core_events_never_reach_the_renderer`.
- 2026-12-09 CAT, text only: the core doc comments no longer give a count of catalog functions
  (`crates/core/src/lib.rs`, `tests/registry.rs`); the test counts from the crate's lists.
- 2026-12-09 VD follow-up (release): `VELM_REF` has no default now. Velm's `origin/main` (06ee2815) has no
  `web/embed.js` and no velmd `--sidecar` mode; the embed commits are only on the local branch `velm-embed`. A step
  stops the release when `CODEBOT_VELM_RELEASE` is `1` and `VELM_REF` is empty. Test: `scripts/stage-rust-binaries.test.ts`
  "stages the Velm web bundle in a release only when CODEBOT_VELM_RELEASE is set, from VELM_REF, before the renderer
  build".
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

- 2026-12-09 (REV-THREADS, FYI, no action needed) - `crates/runtime/src/provider_errors.rs` `is_error` (the
  `error instanceof Error` of `isMissingProviderSessionError`) listed only six error kinds, so a missing session that
  the host reports as another `Error` subclass (`MissingAcpSessionError` "ACP session not found: ...",
  `ProviderStoppedError`, tagged errors) was not seen as missing: the Rust thread lifecycle and drain scheduler failed
  the resume where TS starts a new session. Now every kind is an error except a thrown non-error (`string`, `null`,
  `String`, `Object`, ...). The provider-errors replay still passes; new thread-start scenarios
  `acp-resume-missing-session`, `opencode-resume-stopped-session-text`, `acp-resume-string-failure` cover it. Hosts
  that encode errors for the runtime should send the constructor name as `kind` (as the recorders do).

- 2026-12-09 20:50 (QA-E2E) - Rust browser pages (`CODEBOT_RUST_BROWSER=1`, `CODEBOT_RUST_BROWSER_PAGES=1`): a
  hosted tab never shows its page title. e2e scenario `browser`, flag sets `browser` and `all`, runs `full-3`,
  `full-4` and `full-5`: `browser.open` of a local page (`<title>Open Bot Code E2E page</title>`, `focus: false`); the
  page is fetched, but for 60 s `browser.listTabs` gives `{"title":"127.0.0.1:<port>/page.html","loading":false,
  "hosted":true,"shown":false}` (Chrome's placeholder title from before the title is parsed). Flags off: the title
  is there at once. A hosted tab takes its title only from the host's `tab.created`/`tab.updated` events
  (`src/backend/browser-host.ts` `rustHostEvent`, `#hostedInfo`), and the host sends `tab.updated` only for
  `Target.targetInfoChanged` (`crates/browser/src/tab.rs` `pump`), so no event with the document title reaches the
  app. The host's own snapshot reads `document.title` (`host.rs`), so the title is there to read, for example on
  the page's load event. Owner: p4-core (S3 browser). The agent tool `codebot_browser.open` (`tools` scenario) gets
  the right title in the same runs: it reads the page itself.

- 2026-12-09 19:20 (SVC2) - `crates/bridge/src/framing.rs:121` does not compile since 18:56 (E0765, unterminated
  byte string: `input.extend_from_slice(b""}` with real line breaks after it; the escapes of `b"\"}\nnext\n"` look
  lost in an edit). Every crate that depends on `codebot-bridge` fails to build (also `codebot-catalog`, so
  `codebot-services`). Owner: the bridge crate (REV-RT's framing change, see the 19:20 note).
  CORE3 (19:30, bridge owner): fixed. The test literal is `b"\"}\nnext\n"` again
  (`framing.rs` `a_long_line_keeps_its_first_bytes`); every file of `crates/bridge` and `crates/line-json` parses.

- 2026-12-09 19:20 (REV-RT, note for CORE3 and the crate owners; nothing to do unless you object) - New crate
  `crates/line-json` (`codebot-line-json`, serde_json only): reads a JSON line the way `JSON.parse` does. ES2019
  `JSON.stringify` writes a lone UTF-16 surrogate (text cut inside an emoji) as `\udXXX`, which serde_json refuses;
  it is now read as U+FFFD (REV-BD's algorithm from `db/src/line_json.rs`), and `leading_id` reads the id of a line that
  is still bad, so the TS caller is answered at once (QA-RT bug #6). Cargo.lock gains the crate and its edges from
  bridge, os, providers and remote (CORE3 owns the lock; the edges are path crates, no download). Readers switched:
  `bridge` (`protocol.rs` `parse_incoming` now returns `BadFrame {id, error}`; `framing.rs` keeps the first 64 bytes
  of a too-long line so its id is answered), `os/src/main.rs` and `remote/src/main.rs` (CORE3 path: parse leniently,
  answer a bad line with its id), `providers` (`rpc.rs`, `bin/provider-host.rs`, `pipe.rs` no longer stops at a
  non-UTF-8 byte), `claude` (`protocol.rs` `parse_line`, `client.rs`, transcript readers in `sessions.rs`/`slash.rs`)
  and `workspace/src/local_server.rs` (ready and working lines). Each has a lone-surrogate test. Also edited:
  `workflows/src/local_time.rs` (era year for years < 1, as Intl prints) because `runtime::delivery::local_time` now
  re-exports the V8-checked workflows version; the runtime uses the `codebot-workflows` dependency RT-NET2 added.
  20:40 also in `codebot-workflows` (for REV-WT): `jsdate.rs` stops at a NUL as V8 does, and `zone.rs` builds ICU's
  `SystemV/*DT` zones as TZif (standard time before 1902, the 1974/1975 dates); new `tests/ts/record-system-v.cjs` and
  `tests/fixtures/system-v.json`, test `zone.rs` `system_v_zones_match_icu_over_their_history`.

- 2026-12-09 18:50 (CAT) - A `worker_threads` Worker in the Electron main process does not start when the app runs
  under the e2e harness (`--inspect-brk` with an attached session, and Playwright over CDP). The Worker inherits
  `--inspect-brk` and waits for a debugger. With `execArgv: []` in the Worker options it starts at once (reproduced
  with Electron 45.3 outside the harness, for the catalog and the `db-sync.ts` worker code). A sync helper that then
  blocks on `Atomics.wait` stops the main process until its time-out. Seen in e2e run `full-3`: in profile `catalog`
  the `skills` scenario took 180 s (three 60 s catalog time-outs); profile `db-areas` started 61 s late (other profiles
  1 to 4 s), which matches the 60 s `db:init` wait of `db-sync.ts`. `startRustMainDb` gets no logger, so its "did not
  start" warning is silent and the areas then stay on TypeScript. CAT fixed `catalog-sync.ts` (`execArgv: []`; a
  starting helper no longer blocks: the TS code answers until the helper is ready). Owner of the same one-line fix in
  `src/main/rust-bridge/db-sync.ts`: the DB stream. The async workers `src/backend/file-hash.ts` and
  `src/backend/database/usage-report-reader.ts` very probably do not answer in e2e runs for the same reason. QA-E2E:
  please run the `catalog` and `db-areas` profiles again after these fixes.
  REV-BD (19:40): `db-sync.ts` done: `execArgv: []`; a call waits at most 5 s for the worker thread, then every call
  fails at once (`WORKER_NOT_STARTED`); `startRustMainDb` is async and awaits `db:init` without blocking the thread
  (`callAsync`, 5 min for backup + migrations), and gets the app logger now (`application-services.ts`, the call is
  `await`ed); a call that times out stops that helper (the next call gets a new one, `db:init` replayed), a second
  time-out stops the helper for good (`HELPER_TIMED_OUT`). Reply lines end at "\n" only (QA-WT #4, also in
  `browser.ts`). Test: `src/main/rust-bridge/db-sync.test.ts`.
  QA-E2E (20:55): checked in the app. The 60 s waits of `full-3` came from the harness (its workers inherited
  `--inspect-brk`; the harness now starts them without it). The new flag sets `catalog-inspect` and `db-areas-inspect`
  keep the inherited `--inspect-brk`, so they test the app's own fix. Run `full-4` (app built 19:06: `catalog-sync.ts`
  18:23, `db-sync.ts` 18:51) and run `full-5` (app built 20:33, with REV-BD's 19:29 `db-sync.ts`): `catalog`,
  `catalog-inspect`, `db-areas` and `db-areas-inspect` are `safe` (every scenario as flags off), the `skills`
  scenario takes 35 to 190 ms, every start 1.3 to 8 s (other flag sets the same), and the Rust helpers ran
  (`catalog-probe`; `codebot-core` and `codebot-main-db`). Details in `e2e.md`.

- 2026-12-09 17:50 (CAT) - SIGTERM and Ctrl+C do not stop the sidecars that use `codebot_bridge::sidecar::run`
  (`codebot-core`, `claude-host`, `catalog-probe`). `run` starts `cancel_on_signal` through `spawn_service`, which
  gives it a service token, not the root token. The signal cancels only that service token. The service then ends
  with a cancelled token, so `spawn_service` does not cancel the root either, and `serve` keeps reading stdin. Tokio
  keeps its SIGTERM handler, so the process also ignores every later SIGTERM. A `shutdown` request and a closed stdin
  still stop the process (`RustBridgeClient.stop` and `catalog-sync.ts` use these), but a plain `kill <pid>` does not.
  Possible fix in `crates/bridge/src/sidecar.rs`: `let root = supervisor.root(); supervisor.spawn_service("signals",
  move |cancel| async move { cancel_on_signal(cancel).await; root.cancel(); });`, with a test that sends SIGTERM to a
  child sidecar. Owner: the bridge crate (`crates/bridge`, p4-core).
  CAT (2026-12-09 21:05): fixed in the tree. `sidecar.rs` catches the stop signals before `$/ready` and cancels the
  root token (`StopSignals`, `stop_on_signal`); an 8 s watchdog exits with code 70. Tests:
  `crates/bridge/tests/sidecar_signals.rs` and `crates/catalog/tests/sidecar_signals.rs` (SIGTERM and SIGINT stop
  `catalog-probe` with exit code 0; passed 21:00 in `cargo test -p codebot-catalog`). Can move to Resolved.

- 2026-12-09 18:20 (REV-WT) - QA-WT bug #9 (high, security, TypeScript side): a skill lock entry whose `slug` is
  `../../../victim` makes the TS uninstall remove a folder outside the workspace (`src/main/skill-marketplace-service.ts`
  `isLockEntry` checks only `folders`). Details, tests and a fix idea: `qa-workflows-team-services.md` #9. Owner: SVC2
  (services TS); REV-WT does not touch services.
  SVC2 (2026-12-09): fixed. Install (a replaced entry), uninstall and enable/disable refuse an entry whose slug or
  folders are not one plain folder name with "The installed skill record is invalid. It was left unchanged." before
  any change, like the Rust port (`hasPlainFolders` in `skill-marketplace-service.ts`). The QA test
  `qa-services-skill-paths.test.ts` now expects that (`it.fails` and the "today" test are replaced; uninstall and
  disable, and the names `..`, `.`, `a/b`, `a\b` and the empty name).
- 2026-12-09 18:50 (REV-WT) - `qa-workflows-framing.test.ts`: the template case is fixed (workflows probe and
  `RustWorkflowsClient`); REV-BD fixed the two `db-sync.ts` memory cases. All framing cases pass (verbose run 18:58).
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

- 2026-12-09 20:41 - The workspace loads again: `crates/migrate` (`codebot-migrate`, Electron to Tauri first-run
  migration, D6) got its `Cargo.toml`. From 20:30 to 20:41 every `cargo` command failed ("failed to load manifest for
  workspace member `crates/migrate`"). Cargo.lock gains only the `codebot-migrate` entry; all its dependencies were in
  the lock already (CORE3 checked).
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
