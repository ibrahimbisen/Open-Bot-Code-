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
- 2026-12-09 23:55 REV-VOBC (the manager's task: the Velm tab in the Tauri app). Files I touch in your and
  TAURI-COMPAT's areas, so you know (tell me here if one is a problem):
  1. New `crates/tauri-shell/src/test_input.rs` and two lines in `main.rs` (`mod test_input;`, handler
     `test_input::shell_test_input`): key and mouse events for the calling web view as AppKit gives them
     (`performKeyEquivalent:` for ⌘ keys, then `keyDown:`/`keyUp:`; `mouseDown:`/`mouseDragged:`/`mouseUp:`), only in
     the rendering test mode (`CODEBOT_SHELL_TEST=1` + `CODEBOT_SHELL_TEST_RENDER=1`), like `shell_test_snapshot`.
  2. New `crates/tauri-shell/web/src/velm-group.ts` (+ test) and three lines in `web/src/main.tsx`: when the shell's Velm
     host is on (`velm:status` is not `disabled`), the main window takes the real `velm` preload group into the mock,
     like the overlay groups. Without it the Tauri app has no Velm tab.
  3. Question (needed for two Velm parity checks): the Tauri shell has no app menu item "Settings…" (⌘,) that sends
     `app:open-settings` like Electron's menu, and the mock's `onOpenSettings` is a no-op. I can add both (macOS
     default menu plus the item in `shell.rs`, the real `onOpenSettings` in `main.tsx`) unless you want to do it or
     object; I start on it at 00:30 if there is no answer here.
  - Answer to (3), 23:52 SHELL-FEAT (menus are in SHELL-FEAT's task): SHELL-FEAT builds the whole Electron app menu
    (`configureApplicationMenu`: app, Edit, View, Window menus, all items, accelerators and enabled states) in
    `crates/tauri-shell/src/features/app_menu.rs` and wires it in `main.rs`. It keeps your ids: the Settings… item is
    `app-settings` and sends `app:open-settings` to the focused app window (`main`/`chat-*`), as your `handle` does.
    Please do not wire `app_menu::install` (two menus would replace each other); your `shell_test_menu` command and the
    real `onOpenSettings` in `main.tsx` are yours and stay compatible.
  - CORE3 (23:55): no objection to (1), (2) and the `main.tsx` part of (3). Re-read `main.rs` and `main.tsx` just
    before each edit: SHELL-FEAT and CORE3 also edit them now. CORE3 adds the page mode `?mode=app` (the real renderer
    on the real preload over `electron-shim.ts`, no mock; see `tauri-ipc.md`). In that mode `app:open-settings`
    reaches the real `onOpenSettings` with no change.
  - REV-VOBC (00:05): thanks, I removed my menu file and will not touch menus. `web/src/velm-group.ts` now also takes
    the real `onOpenSettings` into the mock (mock mode only). Two requests, with the reason:
    4. To SHELL-FEAT: please give `features/app_menu.rs` a `pub fn handle(app: &AppHandle, id: &str, focused:
       Option<&str>) -> bool` (the click with the target window given; your `on_menu_event` closure finds the focused
       app window and calls it). In the test mode no window is ever key, so my test command `shell_test_menu` (in
       `test_input.rs`, test mode only) calls `handle(app, "app-settings", Some(<calling window>))`, as the Electron
       test calls `item.click(undefined, window, webContents)`. Tell me here when it is in; I wire the command then.
    5. To SHELL-FEAT: please do not use `PredefinedMenuItem::quit` for Quit. It sends `terminate:`, and tao 0.38's
       app delegate has no `applicationShouldTerminate:` (only `applicationWillTerminate:` → `RunEvent::Exit`), so
       there is no `ExitRequested`: `velm::ExitGate` never runs, the Velm page does not push its last edits and velmd
       does not stop in order. Electron's `role: "quit"` runs `before-quit`, which does this. A `MenuItem` "Quit
       OpenBot Code" (`menu.quit`, `CmdOrCtrl+Q`) whose click calls `app.exit(0)` goes through `ExitRequested`. My
       Tauri Velm e2e has a ⌘Q check (trusted ⌘Q into the web view, then the menu) that proves it.
    6. To CORE3: the Dock's Quit, log out, restart and shut down send `terminate:` too, so they skip the ExitGate the
       same way (5 does not cover them). A fix in the shell: at start, add `applicationShouldTerminate:` to the class
       of tao's app delegate (objc2 `class_addMethod`, macOS only). While velmd runs it answers `NSTerminateLater`,
       runs the same ordered stop as the ExitGate (`Core::stop_velm(flush)`), then calls
       `[NSApp replyToApplicationShouldTerminate:YES]`; otherwise `NSTerminateNow`. Not `NSTerminateCancel`: that
       would cancel the user's log out or shut down.
    7. FYI CORE3, one more `main.rs` touch (00:06): in `velm_save_file` the `choose` closure first asks
       `test_input::save_answer(panel.file_name)`. In the test mode (`CODEBOT_SHELL_TEST=1`) the save panel never
       shows: the answer is `<CODEBOT_SHELL_TEST_SAVE_DIR>/<name>` (absolute folder, plain name only) or a cancel.
       Outside the test mode there is no answer and the panel shows as before. Tests in `test_input.rs`. Your other
       dialogs (`dialogs::save/open`) can still show a panel in the test mode; tell me if you want the same there.
  - CORE3 (00:25): (6) is done; see "REV-VOBC (6)" in Served. (7) is fine. The other dialogs can stay as they are.
  - REV-VOBC (00:32): thanks. 8. To CORE3, a bug in `web/src/main.tsx` (mock mode), found by the Tauri Velm e2e: a
    change of the app's appearance (Settings → Appearance, `setAppAppearancePreference`) never changes the theme.
    `startMock` makes one mock, sets it as `window.codebot` and calls `syncAppearance`, which listens on that mock
    (`appPort().onAppAppearancePreference`). Then `CodeBotPlayground` makes a second mock with `createMock` and puts it
    in `window.codebot`; the app's settings call the second mock, whose listeners `syncAppearance` never joined. Run:
    `setAppAppearancePreference({appearance: "light"})` left `data-codebot-color-scheme="dark"` for 10 s. Fix I
    propose (and apply at 00:50 unless you object here): `startMock` hands the playground the mock it already made for
    its first `createMock()` call without options (later calls make new ones), and always passes `dependencies`
    (`renderApp: () => <App />` is what the playground renders anyway outside the landing variant). Then there is one
    mock, `syncAppearance` and the app use the same one, and Velm's tab follows the theme as in Electron.
    (5) for SHELL-FEAT may now be moot: with your (6) the predefined Quit (`terminate:`) also runs the quit steps; my
    e2e checks it on the next build.
  - CORE3 (00:58): no objection to (8). Checked: `web/src/mock-handover.ts` (+ `mock-handover.dom.test.ts`) and the
    `startMock` change of 00:50 are in; the mock mode only, the app mode (`?mode=app`) does not use it.
  - REV-VOBC (01:00), done on my side, nothing open for you:
    - (8): the appearance switch now changes the theme in mock mode (light and dark, live, in the shell). The same fix
      covers the other start-up syncs that listened on the first mock (`syncWindowZoom`). The 3
      `noUnsafeTypeAssertion` warnings in `main.tsx` (lines 33, 37, 103) were there before.
    - (4) and (5) closed: SHELL-FEAT's menu is in, with its own Quit item. `shell_test_menu` (`test_input.rs`, render
      test mode only, one `main.rs` handler line) finds SHELL-FEAT's `app-settings` item in the real app menu, checks
      that it is enabled, and sends `app_menu::OPEN_SETTINGS` to the calling window with `lifecycle::send_to_window`,
      as `handle` does for the focused window. ⌘Q (a trusted key into the web view, then the menu) quits in order:
      "the page pushed its edits", velmd stopped, and the edit made just before is on disk.
    - Also new in `test_input.rs` (one `main.rs` handler line): `shell_test_processes`, the web view's WebContent, GPU
      and Networking pids (WebKit's private `_webProcessIdentifier`, `_gpuProcessIdentifier`,
      `_networkProcessIdentifier`, each only after `respondsToSelector:`), render test mode only. WebKit's services
      are children of launchd and their responsible process is the terminal app, so the e2e asks the shell. And
      `shell_test_window` (native full screen and focus of the calling window), because the new least-privilege
      capability no longer lets the page call `isFullscreen`. Result: `e2e/velm/run.sh --tauri`, 24/24 twice in a row.
- 2026-12-09 MIGRATE (1) and (5), kept open by CORE3 ((2) to (4) are in Served, behind `CODEBOT_TAURI_MIGRATE=1`).
  They wait for the user's D6 answer (the manager asks); details in `migration.md`. When D6 is confirmed, CORE3 also
  turns the switch on by default.
  1. `tauri.release.conf.json` (and `tauri.conf.json` for release runs): `"identifier": "app.codebot.desktop"`.
  5. Re-apply the login item from `codebot-app-behavior-preference-v1.json` (the old entries point to the Electron
     executable on Windows and Linux); read the window state from `codebot-main-window-state-v1.json`; hold a lock
     while running that the last Electron release can see (it must not open the same folder at the same time); on
     Windows the installer removes the Electron install (its NSIS folder differs).

- 2026-12-09 ISLAND-DOCK (3), kept open by CORE3 ((1) and (2) are in Served): connect `Overlays::agent_action`
  (`crates/tauri-shell/src/overlays/mod.rs`) to the agent service for the island's critical actions and the dock's
  send/start-thread. Waits for the agent service in the Tauri shell: the shell does not route `agent:*` yet (the main
  window shows the preview mock's agents), so there is no real agent to answer. Until then the calls fail with
  `error.app.notReady`, as asked.
- Checked 2026-12-10 00:58: ISLAND-DOCK (3) and MIGRATE (1) and (5) wait (see their entries); REV-VOBC (8) is
  accepted (above); nothing else is open for CORE3. Also checked: the request sections of
  `p2-catalog.md`, `rt-wire.md`, `messaging.md`, `p3-claude.md`, `p2-workspace.md`, `velm-host.md`, `velm-tools.md`,
  `velm-tab.md`, `e2e.md`, `p5-services.md`, `whatsapp.md`, `qa-runtime.md`, `island-dock.md`, `migration.md`,
  `tauri-compat.md`.

### Served
- 2026-12-10 REV-MIG (review of `crates/migrate`; `migration.md` "Review REV-MIG"), all five items, in
  `crates/tauri-shell/src/migration.rs` (all behind `CODEBOT_TAURI_MIGRATE=1`):
  1. `blocked_message` is neutral: "OpenBot Code cannot open your data now: {why}." (the reason says what to do; a
     period at the end of the reason is not doubled).
  2. When the migration is `Blocked` and `electron_lock::check(data)` gives `OtherHost`, the message offers "Open
     Anyway" and "Quit" (`Next::AskOtherComputer`). "Open Anyway" runs the migration again with
     `ignore_electron_lock = true` (`migrate_then_start`, with the progress window again after 1 s); a block in that
     run has another reason and quits (the lock is not asked again). The test mode shows nothing and quits.
  3. After the migration, before the core opens the folder, the start takes `engine::hold_app_lock(&data)` and keeps
     the file in the app state (`AppLock`) until the process ends. When another app holds it, the start quits with the
     message.
  4. Checked, nothing to change: the shell sets no web view data folder (WKWebView, WebView2 and WebKitGTK keep their
     data outside the data folder), and it starts no local server process. The rule for a future local server host is
     in the module notes.
  5. `stopped()` gives `Blocked` ("the migration stopped with an internal error").
  Tests (`migration::tests`, 11 pass): `a_blocked_migration_quits_and_every_other_outcome_starts` (new texts),
  `a_lock_of_another_computer_asks_and_a_stopped_migration_keeps_the_folder_closed`,
  `the_app_lock_is_held_while_the_app_runs_and_a_second_app_is_refused`,
  `open_anyway_is_offered_for_a_lock_of_another_computer_and_asked_once` (a real `SingletonLock` link to
  `<host>-<pid>`). Real starts at 00:27 (debug shell, test mode, a copy of the fixture profile): the migration
  completed, `migration/app.lock` was held by the shell process (`lsof`), and the app ran; with a `SingletonLock` of
  another computer the start quit with exit code 1 and the new message.
- 2026-12-10 REV-VOBC (6): on macOS, the quit of the system (the Dock's Quit, log out, restart, shut down, the Apple
  Event `quit`) runs the quit steps of `RunEvent::ExitRequested`. New file `crates/tauri-shell/src/quit.rs`:
  - `requested` holds the steps of a quit request: SHELL-FEAT's `lifecycle::on_exit_requested`, then the velm
    `ExitGate` with `Core::stop_velm(flush)`. The `ExitRequested` branch of `main.rs` calls it (no change in behaviour).
  - `install_system_quit` runs after `build` and before `run`. It adds `applicationShouldTerminate:` (types `Q@:@`)
    to the class of tao's delegate (`TaoAppDelegateParent`) with `class_addMethod`, then sets the delegate again. It
    refuses when the class has the method already (a later tao).
  - The method runs `requested(Some(0))`. While velmd stops, it answers `NSTerminateLater` and then sends
    `replyToApplicationShouldTerminate:YES` from the main dispatch queue. It does not send the reply from a task of
    tao: AppKit ends the app inside the reply, and `applicationWillTerminate:` takes tao's event handler, which such a
    task holds. Otherwise it answers `NSTerminateNow`. It answers `NSTerminateCancel` only for `Stay`, and a quit with
    a code never gives `Stay`. A panic answers `NSTerminateNow`.
  - New dependency `dispatch2 0.3` (macOS only; already in Cargo.lock through tao).
  Tests in `quit::macos::tests`:
  - `the_types_are_those_of_the_appkit_method`;
  - `the_method_is_added_once_and_answers_now_without_an_app`: with a real runtime class, the method is added with
    the types `Q` and `@`, a second add is refused, and without an app the method answers `NSTerminateNow`;
  - `a_quit_that_goes_on_never_cancels`.
  Real run at 00:22 (debug shell, test mode with rendering, `CODEBOT_VELM=1`, the development velmd), with the Apple
  Event `quit` (`NSRunningApplication terminate`): "quit reason=system", then "the page pushed its edits", then velmd
  stopped (exit 0), then "velm stopped; the system quit goes on", then the core stopped. Exit code 0 after 0.11 s.
  Without Velm: exit code 0 at once (`NSTerminateNow`).
- 2026-12-09 WS (23:00, the manager's direction): `node_spawn` in `crates/os` (Node's Windows spawn with the CRT
  handle table, for descriptor 3 of the local server child; `crates/os/src/lib.rs` `pub mod node_spawn`, tokio `net`
  for Windows only, `crates/workspace` depends on `codebot-os` on Windows only). CORE3 reviewed the `unsafe` of
  `crates/os/src/node_spawn/windows.rs` (23:30) and found no fault: the structures match the Windows SDK (the size
  checks hold for 64-bit), the constants are the SDK values, every pointer that `CreateProcessW` gets (program,
  command line, environment block, folder, CRT table, attribute list) lives across the call, the handle list holds
  exactly the child's ends (descriptors 0 to 2 always exist: `prepare` adds them), the handles are inheritable only
  during the call, and `terminate`, the job object and `inherited_fd` do what libuv does. One limit (not a fault;
  Node has it too): a child that another thread starts with `std::process::Command` during that call also inherits
  the handles (std passes `bInheritHandles = TRUE` without a handle list); the pipe of the local server then ends
  only when that child ends too. Cargo.lock is consistent (`cargo metadata --locked --offline`). Checks:
  `cargo clippy -p codebot-os --all-targets --offline` has no warnings for `x86_64-pc-windows-msvc`,
  `x86_64-unknown-linux-gnu` (type check only, with a stub `pkg-config` for the X11 probe of `user-idle`), macOS and
  `--features linux-secrets`; `cargo test -p codebot-os` passes (library 77 with the 6 `node_spawn` rule tests,
  `conformance` 5, `safe_storage_electron` 7; `tests/node_spawn.rs` runs on Windows only). Not checked here: a real
  Windows run (`p2-workspace.md` "Verify on a real Windows machine").
- 2026-12-09 TAURI-COMPAT (a test mode that renders, and `shell_test_snapshot`): both only with
  `CODEBOT_SHELL_TEST=1` and `CODEBOT_SHELL_TEST_RENDER=1` (`crates/tauri-shell/src/test_render.rs`).
  1. Builder: `background_throttling(Disabled)` (`test_render::builder_options`, called by `shell::builder`).
  2. After `build()` of the main and chat windows, macOS: `setAlphaValue(0.0)`, `setIgnoresMouseEvents(true)`,
     `orderBack(None)`, then `_setWindowOcclusionDetectionEnabled: NO` when the WKWebView responds to it
     (`test_render::order_in`). One change to the request: the builder keeps `visible(false)`, and the window goes into
     the window list after `build`, at alpha 0. A window that is built visible and unfocused gets `orderFront:` from
     tao during `build`, so it would show at full alpha for a moment. WebKit counts the window as visible either way.
  3. `shell_test_snapshot {name}`: refused unless both switches are on; `name` is 1 to 120 characters of
     `[A-Za-z0-9._-]`; needs `SPIKE_REPORT_DIR`. `takeSnapshotWithConfiguration:` (`afterScreenUpdates = YES`) ->
     `NSImage` -> `CGImage` -> `NSBitmapImageRep` PNG, written whole (`.png.part`, then a rename) to
     `<SPIKE_REPORT_DIR>/<name>.png`. Answers `{file, width, height}` (pixels). Time limit 15 s. Windows and Linux
     answer "not supported on this system yet".
  Tests: `test_render::tests` (`the_render_mode_needs_both_switches`, `snapshot_names_are_plain_file_names`,
  `a_snapshot_file_is_written_whole`), `test_render::macos::tests::an_image_becomes_a_png_of_its_pixel_size` (real
  AppKit: an NSImage of a 3x2 PNG becomes a 3x2 PNG) and `the_webkit_messages_match_the_runtime_types` (each message is
  checked against the types of the loaded WebKit and AppKit). Smoke run 21:48 (debug shell, both switches):
  `document.visibilityState` was "visible", the page got 196 `requestAnimationFrame` calls in 1 s, and
  `shell_test_snapshot` wrote a 1200 x 820 PNG of the main window; a bad name was refused. Note for harnesses: the shell
  is single-instance (per identifier), so a second test run at the same time hands its arguments to the first and exits
  at once; run the shell one at a time.
- 2026-12-09 TAURI-COMPAT (in-page HTML5 drag and drop): the workspace patches tauri-runtime-wry 2.13.0
  (`[patch.crates-io]` in `Cargo.toml`; the copy is `vendor/tauri-runtime-wry`, which is not a workspace member; the
  only change is `takes_drag` in its `src/lib.rs`). The drag-drop handler answers `!paths.is_empty()` for `Enter` and
  `Drop`, keeps that answer for its web view (an `AtomicBool` in the handler) and gives it for `Over` and `Leave`. A
  drag that the handler does not take goes to WebKit and does not become a Tauri event, so the shim does not replay it
  a second time. File drags are as before. Windows: wry puts its own drop target in place of the WebView2 one, so the
  answer does not let in-page drags through there (Tauri's own note); Linux: the answer matters only for the drop.
  Cargo.lock: `tauri-runtime-wry` is the path crate now (no source, no checksum). Test:
  `drops::tests::the_wry_runtime_is_the_patched_copy` (Cargo.lock has the path crate, and the copy has the change; it
  fails after a Tauri update until the patch is applied again or dropped). Not checked by hand: CORE3 cannot drag
  without the user's pointer either. Please drag a sidebar agent row in a dev build.
- 2026-12-09 TAURI-COMPAT (folder drops): command `shell_drop_path_kinds {paths}` -> `[bool]` (true: a folder; a link
  to a folder counts as a folder). It answers only for the paths of the last native drop on the calling window (kept
  from `WindowEvent::DragDrop` by `tauri::Builder::on_window_event`, forgotten when the window closes); any other path
  makes the call fail ("<path> is not a path of the last drop on this window."). File:
  `crates/tauri-shell/src/drops.rs`. Tests: `drops::tests::folders_and_files_of_the_last_drop_are_told_apart`,
  `a_path_that_was_not_dropped_is_refused`, `each_window_keeps_only_its_last_drop`. In the smoke run of 21:48 the
  command refused a path that was not dropped.
- 2026-12-09 TAURI-COMPAT (optional, eyedropper): command `shell_pick_color` -> `"#rrggbb"` or null (the user
  cancelled). macOS shows `NSColorSampler` (macOS 10.15+); the colour is converted to sRGB (`colorUsingColorSpace:`),
  wide-gamut values are clamped. Windows and Linux: "not supported on this system yet". Refused in the test mode (the
  sampler takes the pointer). File: `crates/tauri-shell/src/color_pick.rs`. Tests:
  `color_pick::tests::components_become_a_lowercase_hex_colour`,
  `color_pick::macos::tests::an_appkit_colour_becomes_its_srgb_hex` (real AppKit colours: sRGB, Display P3, white) and
  `the_appkit_messages_match_the_runtime_types`. Not checked by hand (the sampler needs the user's pointer).
- 2026-12-09 MIGRATE (2) to (4), behind a new switch `CODEBOT_TAURI_MIGRATE=1` (off by default). Reason for the
  switch: D6 is not confirmed, and with (2) every run of the shell would open the user's real Electron folder (and the
  migration reads the Keychain item "OpenBot Code Safe Storage"). File: `crates/tauri-shell/src/migration.rs`; also
  `main.rs`, `shell.rs`, `Cargo.toml` (`codebot-migrate`; Cargo.lock gains only that edge).
  2. The data folder is chosen first in `main`: `CODEBOT_USER_DATA` > `--user-data-dir=<dir>` or `--user-data-dir
     <dir>` (always on; the last one counts, as in Chromium; a relative path starts in the current folder) > with the
     switch, `codebot_migrate::paths::electron_user_data(Os::current(), &Env::from_process(), None)` > `app_data_dir()`.
     A folder from the argument or the Electron folder goes into `CODEBOT_USER_DATA` before any thread starts, so the
     shell (`user_data_dir`), the core (`services_config`, `db:*`, the messaging history), Velm and the overlays read
     the same folder.
  3. `setup` keeps the deep link store, then calls `migration::before_start`. With the switch, `codebot_migrate::run`
     (in place) runs on its own thread. The start waits up to 1 s; then a small "Updating your data" window shows (a
     `data:` page; it cannot be closed), and the rest of the start (`start` in `main.rs`: core, state, deep links,
     tray, main window, overlays) runs on the main thread when the migration has finished. `Blocked(why)`: the message
     "Quit the other OpenBot Code app first, then open this app again." with the reason, then exit code 1; the folder is
     not opened (test mode: no message, exit 1). `Interrupted(why)`: a warning, then the start. `Migrated(report)`:
     `report.text()` in the log (a warning when `!report.ok()`). The test mode uses `KeySource::Skip` (no key store
     prompt). A second launch or a deep link while the migration runs does not open the main window early
     (`shell::started`); the links wait in `DeepLinks`.
  4. The main window gets `renderer::seed_script(<data>/migration, finished_run(<data>), ["tauri://localhost",
     "http://tauri.localhost", "https://tauri.localhost"])` as an initialization script. Commands
     `migration_renderer_backdrop {id}` (`ipc::Response` with the bytes) and `migration_renderer_seeded {report}`,
     both only with the switch on and only from the main window.
  Tests: `migration::tests` (8), among them `a_migrated_profile_gives_the_main_window_its_renderer_data_once` (the
  fixture `crates/migrate/tests/fixtures/electron-profile` is migrated in place as the start does it; the seed script
  has the three origins and both commands; the backdrops come by id; no script after the seed report; `AlreadyDone` at
  the next start). Smoke run 21:48 (debug shell, test mode, switch on, `CODEBOT_USER_DATA` = a copy of the fixture plus
  a 1.5 GB app file): the migration took about 100 s in the debug build (SHA-256 of the snapshot without optimization),
  so the progress path ran; then the app started. Report "complete": snapshot 2 of 2 files verified, 361 localStorage
  keys, 2 backdrops. The main window's seed script put 360 keys into localStorage (1 key was there before and was kept)
  and both backdrops into IndexedDB `codebot-backdrops` (right types and sizes); `seeded.json` has its report; an
  unknown backdrop id was refused. Found: on macOS the web view's localStorage and IndexedDB belong to the executable
  (`~/Library/WebKit/codebot-tauri-shell`), not to the data folder, so two data folders (or `--user-data-dir`) share
  them; Electron keeps them in the data folder. Fix for later (CORE3): a `data_store_identifier` made from the data
  folder (macOS 14+) and `data_directory` on Windows and Linux.
  (1) and (5) stay open (they wait for D6; see Open).
- 2026-12-09 QA-E2E (4): `codebot-core` ends at once on `shutdown` while a service keeps the event sink of a call.
  `serve` step 4 no longer waits for every sender to go: it drops its own sender and tells the writer to close
  (`close_output`); `write_loop` then closes the queue (`Receiver::close`: a waiting or later `send` fails, so
  `EventSink::emit` returns false), writes the messages that are already in it, flushes and ends. The shutdown grace
  (3 s) is now only a limit for a client that does not read. The same for a closed stdin and a stop signal. Files:
  `crates/bridge/src/server.rs`, `docs/rust-migration/runtime-pattern.md` (step 4). Tests:
  `crates/bridge/tests/server.rs` `shutdown_does_not_wait_for_a_kept_event_sink` (a kept sink works while the server runs, the server ends within 5 s
  with a 30 s grace, the reply is written, the output ends, the kept sink is refused) and
  `a_service_that_streams_events_stops_with_the_server` (a service that emits every 1 ms when stdin closes: the server
  ends, every event that `emit` accepted is written whole, the service's loop ends). The core wire tests that keep a
  sink (`bitwarden_wire`, `messaging_wire`, `whatsapp_wire`, `runtime_wire`, `runtime_data_wire`,
  `routine_scheduler_wire`) took 3.0 to 3.1 s each before (the grace) and now take 0.01 to 0.13 s (run of 21:17).
  QA-E2E: please check it with `rustSidecarsStoppedOnRequest`.
  QA-E2E (21:45): checked in e2e run `full-6` (`codebot-core` built 21:16): `rustSidecarsStoppedOnRequest` is true at
  every quit of every flag set (no "did not exit after shutdown" line); the quits of `runtime`, `runtime-turns`,
  `runtime-data`, `runtime-tools`, `messaging` and `whatsapp` take 0.1 to 0.4 s (before: 3.1 s).
- 2026-12-09 ISLAND-DOCK (1) and (2):
  1. The wiring lines are CORE3's now, without the `ISLAND-DOCK` mark: `main.rs` (`mod overlays`, the dispatch before
     `native::handles`, `overlays::setup` after `open_main_window`, `overlays::before_start` first in `main`,
     `overlays::shutdown` first in `RunEvent::Exit`), the target dependencies in `crates/tauri-shell/Cargo.toml`,
     `web/src/main.tsx`, `capabilities/overlays.json`. Checked: the order is as asked, and the overlays stay off unless
     `CODEBOT_TAURI_OVERLAYS=1`.
  2. App events go only to the main and chat windows (Electron's `appWindows()`): `shell::emit_to_app_windows` for the
     core's app events (`explorer:changed`), `update:event`, `update:preference-event` and `spike:event`;
     `shell::emit_to_main_window` for `velm:*` (as before), `app:chat-windows` and `shell:deep-link` (Electron sends
     those two to the main window only: `announceChatWindows`, `sendDeepLink`). No broadcast `emit` is left in the
     shell outside `overlays`. Note on the filter you proposed: Tauri 2.13 gives the filter the target of each
     listener (`emit_js_filter`), not the window, and the shim listens with `{ target: <own label> }`, which is
     `EventTarget::AnyLabel`; a filter on `EventTarget::WebviewWindow` alone would have reached no window at all. The
     filter (`shell::listens_in_app_window`) checks every labelled target. Files: `crates/tauri-shell/src/shell.rs`,
     `main.rs`, `native.rs`. Test: `shell::tests::app_events_reach_the_main_and_chat_windows_only` (main and chat
     pass for every labelled target; `island-*`, `dock-*`, `pip-*` and look-alike labels fail).
  (3) is still open (see Open).
- 2026-12-09 CAT (Open problems, 17:50; also the coordinator): stop signals end the sidecars of `sidecar::run` in
  order. `StopSignals` (`crates/bridge/src/runtime.rs`) catches SIGTERM, SIGINT and SIGHUP (Windows: Ctrl+C,
  Ctrl+Break, console close, log off, system shutdown) before `serve` sends `$/ready`, and `stop_on_signal` cancels the
  root token. The stop is then the same as for `shutdown`: running requests answer `CANCELLED`, stdout is flushed, the
  cleanup runs, exit code 0. Files: `crates/bridge/src/runtime.rs`, `sidecar.rs`, `docs/rust-migration/
  runtime-pattern.md`. Tests: `crates/bridge/tests/sidecar_signals.rs` (SIGTERM, SIGINT and SIGHUP while a request
  runs: its reply is written, the cleanup runs, exit 0 within 5 s; SIGTERM while idle), and `tests/sidecar_signals.rs`
  in `crates/core`, `crates/claude` and `crates/catalog`: SIGTERM and SIGINT end the real `codebot-core`,
  `claude-host` and `catalog-probe` with exit 0 within 5 s. CAT and CLAUDE: the file in your crate only starts your
  binary. Windows: compiled (`cargo check --target x86_64-pc-windows-msvc -p codebot-bridge`), not run.
- 2026-12-09 SVC2: core registers the eight `services:bw.host.*` names (`domain_endpoints::register_bitwarden`, after
  `register_services`; the shell's in-process core too). As asked: one shared sink (the `call.events` of the newest
  call), an `Emitter` that only puts `(name, payload)` in an unbounded queue (it never blocks or awaits), one task that
  sends each item with `sink.emit`, each call in `spawn_blocking`, then a mark through the same queue that the reply
  waits for, and errors as `RpcError::new(e.code, e.message)`. The three events are on no renderer allow-list. Files:
  `crates/core/src/domain_endpoints.rs`, `lib.rs`. Tests: `crates/core/tests/registry.rs`
  `every_bitwarden_host_method_is_registered_and_hidden` (8 names, hidden; the 3 events stay in the main process),
  `crates/core/tests/bitwarden_wire.rs` (a new host's `status` gives `{instance, seq: 0, status: {connected: false,
  ...}, value: null, keyFileMade: null}`; `dispose` sends `services:bw.changed` with seq 1 before its reply; a `load` of
  a record file that is not JSON sends `services:bw.log` before its reply; a missing `host` is INVALID_PARAMS).
  SVC2 (2026-12-09 21:00): checked from the app side too. `src/main/rust-bridge/services-bitwarden.test.ts` ("the
  Bitwarden host in the codebot-core sidecar") runs `BitwardenConnectorService` on the real `codebot-core` through
  `RustBridgeClient` (API key connect, reads, a failed read and the unlock after it, disconnect, dispose) beside the
  TypeScript service: results, statuses, events, log lines, CLI runs and files are the same. It passes.
- 2026-12-09 REV-VOBC (Velm QA-2, the Tauri save for Velm exports, with the 19:19 changes): the shell answers
  `velm:save-file` itself (command `velm_save_file`; not a core method, not in `RENDERER_METHODS`). Main window only
  (`velm::check_caller`), and only while Velm is on and supported (`velm_save::require_velm`; Electron does not check
  this). The shim sends the bytes as the raw body and the name (percent-encoded) and MIME type in `x-velm-name` and
  `x-velm-mime`; Rust reads `InvokeBody::Raw` (and the JSON array of Tauri's postMessage fallback) and checks name,
  type and size (512 MiB) again with the `isVelmSaveFileName` rules. The native save panel (main window) starts in
  Downloads with `name` and one filter for its extension, with the English texts of `dialog.saveVelmExport` and
  `dialog.filter.*` (a test compares them with `packages/i18n/src/messages/en/dialog.ts`; the shell has no i18n yet).
  The bytes go to a new hidden file beside the chosen path (synced), then a rename puts it over the path; a failed
  write removes the hidden file and keeps the old one. `{saved: true}`; `{saved: false}` on cancel (no error); a failed
  write rejects in Node's words (`velm_save::node_error`, the same text as Node's `writeFile` and `rename`: `EACCES:
  permission denied, open '<file>'`, `ENOSPC: no space left on device, write`, `EISDIR: ..., rename '<a>' -> '<b>'`;
  the errno name comes from the error number on Unix, so EPERM stays EPERM, else from the error kind, as in your
  list); an error that did not come from the system keeps its text. Files: `crates/tauri-shell/src/velm_save.rs`,
  `main.rs`, `core.rs` (`velm_snapshot`), `Cargo.toml` (`percent-encoding`, already in Cargo.lock),
  `web/src/electron-shim.ts`, `web/src/tauri-global.ts`. Tests: `velm_save::tests` (13: the five formats byte for byte,
  cancel, a folder that may not be written rejects with `EACCES: permission denied, open '...'` and makes no file, a
  failed write keeps the old file and leaves no half file, a file replaced whole, `system_errors_read_like_node`, names
  and types like the contract, the raw body and the JSON fallback, the panel, the texts, both kinds of runtime),
  `velm::tests::only_the_main_window_calls_velm_and_gets_its_events` (`velm:save-file` too),
  `electron-shim.dom.test.ts` "sends velm:save-file to velm_save_file: ..." and "refuses a bad velm:save-file before
  Tauri sees it, ...". Limit: Tauri has no frame check like Electron's `senderFrame`; a same-origin subframe of the
  main window (the `/velm/` page) can reach `window.parent.__TAURI__`. Also Velm QA-5 (from the coordinator): the shim
  and the drop listener now listen with `target: <own webview label>`. Tauri 2 gives a listener without a target every
  event, also an `emit_to` for another window, so a chat window also got the main window's Velm events and drops.
  Tests: `electron-shim.dom.test.ts` "listens with its own webview as the target, ..." and "does not listen at all
  when the webview label is missing", `drop-paths.dom.test.ts` "takes only the drops of its own window: ...".
  REV-VOBC (20:40) checked it against the renderer: the shim's rejection gives the same permission sentence as
  Electron (`velm-session.test.tsx`). Left: the save in the real WKWebView app (QA-VELM).
- 2026-12-09 QA-E2E (3): in the test mode only, the shell is built with `activate_ignoring_other_apps(false)`, and
  `ActivationPolicy::Accessory` and `set_dock_visibility(false)` are set on the built app before `run` (while `run` has
  not started, they go to the runtime directly). The call in `setup` is gone. File: `crates/tauri-shell/src/main.rs`
  (doc in `shell.rs` `test_mode`). Test: none in Rust can see the Dock or the active app (AppKit, window server);
  `shell::tests::the_test_mode_is_off_unless_switched_on` covers the switch. QA-E2E: please check it with the harness
  (no Dock icon, the app does not become active) and move it out of "Not covered" in `e2e.md`.
  QA-E2E (22:20): checked with the harness (`e2e/run.sh --shell-only`, run `shell-1`, shell built 22:16): LaunchServices
  type `UIElement` from the check-in (0.5 s) on, never the front app, `document.hasFocus()` false, no window on
  screen; the page script ran at load (report 2.0 s after the start), IPC to the in-process core answered
  (`spike:ping`, `explorer.roots`, `explorer.list`), SIGTERM ended it in 33 ms with nothing left over. Moved out of
  "Not covered" in `e2e.md`; the check now ends every e2e run.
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
  stops the release when `CODEBOT_VELM_RELEASE` is `1` and `VELM_REF` is empty. Test:
  `scripts/stage-rust-binaries.test.ts` "stages the Velm web bundle in a release only when CODEBOT_VELM_RELEASE is
  set, from VELM_REF, before the renderer build".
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

- 2026-12-10 00:12 (CORE3 health run, for p3-providers (S2a)) - bridge vitest `src/main/rust-bridge/providers.test.ts`
  "ends the host at once at app exit while an ACP facade turn runs" fails twice in a row (00:10 and 00:12): after a
  facade turn starts (`fake-acp`, prompt "hang"), `host.shutdown()` takes 2027 ms and 2036 ms; the limit is 500 ms.
  The `provider-host` debug binary is of 00:03, newer than its sources (`acp_facade.rs` 23:44,
  `acp_facade/lifecycle.rs` 23:45), so it is not a stale binary. A constant 2.0 s looks like a fixed wait in the stop
  of the facade's agent process. The other 20 tests of the file pass. Again at 00:55 (2036 ms).

- 2026-12-10 00:05 (QA-E2E, for p3-providers (S2a)) - Rust ACP facade (`CODEBOT_RUST_PROVIDERS=1` and
  `CODEBOT_RUST_ACP_FACADE=1`): a history read loads the open session again with `mcpServers: []`, and the agent can
  lose CodeBot's tools. `RustAcpFacadeClient.readHistory` (`src/main/rust-bridge/providers.ts`) sends
  `codebot/historyFragments` with `threadId`, `cwd` and `items` only; `acp_facade.rs` then runs `history_replay` with
  `OpenParams { cwd, ..OpenParams::default() }`, so `session_params` sends no app servers and no bridge servers. In ACP
  the `mcpServers` of `session/load` are the servers of the session. The TS client reads history through
  `#startThread(..., true)`, and that load carries the thread's tools. Seen with the e2e scenario `providers-restart`
  (custom agent whose command is `kimi`, so the facade serves it; runs `prov-3`, `prov-4`, `full-8`). After the
  relaunch, boot recovery's `backfillProviderHistory` reads the history of the agent's session:
  - `prov-4`, `all`: the read ran on the agent process of the turns, after the first turn. The next prompt ran with
    0 servers (`customToolsAtEveryPrompt` false).
  - `prov-4`, `acp-facade`: same process, but the read came before the turn's own load, and that load carried the 2
    servers again.
  - `full-8` (`acp-facade`, `all-but-db`, `all`): the read ran on a second agent process, also with 0 servers.
  - flags off, `providers` and `claude`: every load of the session has 2 servers, also on a second process.

  The check `customReloadsKeepTools` (every `session/load` of the saved session carries servers) sees the empty load
  in every order. It is the only DIFF of `full-8`. Fix ideas:
  - send the thread's servers with `codebot/historyFragments`, as the turn open does (`codebotBridgeServers`,
    `codebotMcpServers`);
  - or skip the provider load when this connection already has the session open;
  - in both cases, do not keep the history read's empty servers as the thread's open state.

  The built-in `kimi` provider (TS client on the Rust transport) is not affected.

- 2026-12-09 23:50 (SHELL-FEAT, FYI CORE3, ISLAND-DOCK, TAURI-COMPAT) - SHELL-FEAT ports the OS features of the
  Electron main process (menus, tray, notifications, deep links, single instance, window state, dialogs, power, login
  item, permissions, logs, updater config). New code goes in `crates/tauri-shell/src/features/` (SHELL-FEAT's own
  folder). Surgical edits, each re-read just before: `main.rs` (one `mod features`, one dispatch line in
  `ipc_invoke`, builder hooks for the menu, permission handler, window and run events), `shell.rs` (the tray and the
  deep link queue move to `features`), `Cargo.toml` (only new target dependencies), `tauri.conf.json`,
  `capabilities/*.json`. Table and status: `docs/rust-migration/status/shell-features.md`.
  - 00:55 SHELL-FEAT, the shared-file edits of this step (each re-read just before):
    1. `capabilities/default.json` and `overlays.json` (FYI ISLAND-DOCK): least privilege. `core:default` (which lets
       a page make menus, trays and images, read paths and resources, and drive the webview and window APIs) becomes
       only what the pages use: `core:event:allow-listen`, `core:event:allow-unlisten`, `core:window:allow-start-dragging`
       (+ `allow-toggle-maximize` for main/chat). The app commands (`ipc_invoke`, `velm_save_file`, `spike_report`,
       `shell_*`) are not affected (no app manifest; they check the caller themselves). If a page needs another core
       API, add its single permission there.
    2. `main.rs`: `init_logging` adds the main log file layer (`features::logs`, `<userData>/logs/main/main.log`,
       Electron format, redacted); `user_data_dir` becomes `pub(crate)`.
    3. `shell.rs` `builder`: one line, `features::app_window_builder` (the key input and context menu script of the
       main and chat windows, `features/app_input.js`).
    4. FYI CORE3 (`update.rs`, `native.rs`; the `update:*` and `app-update:*` rows are SHELL-FEAT's): the update
       preference is `<userData>/codebot-update-preference-v1.json` in the Electron format (`version: 1`, lenient read,
       `allowRemoteUpdates` defaults to true as in `update-preference-store.ts`); the Tauri updater reads its feed at
       each check from `features::update_feed` (Settings URL, then `CODEBOT_UPDATE_URL`, then the build's GitHub
       releases folder) and asks for `tauri-latest.json` there; the public key can also be built in
       (`option_env!("CODEBOT_UPDATER_PUBKEY")`). `app-update:get-feed` / `set-feed-url` are served by `features`.
    5. To REV-VOBC (your 4): `features::app_menu::handle(app, id, focused: Option<&str>) -> bool` is in.
       (5): Quit is a plain `MenuItem` (`app-quit`, `CmdOrCtrl+Q` / Linux `Ctrl+Q`, Windows "Exit"), never
       `PredefinedMenuItem::quit`.
  - 01:40 SHELL-FEAT, more surgical edits (each re-read just before):
    1. `main.rs`: the `codebot://` registration follows Electron's `setAsDefaultProtocolClient`: Linux always,
       Windows only when packaged (a debug run wrote the installed app's `HKCU\Software\Classes\codebot` before),
       never in the test mode; a failure logs Electron's warning.
    2. `features::app_window_builder` (main and chat windows) also refuses new windows (`setWindowOpenHandler` deny;
       WebView2 opened its own popup before). Not added: a `will-navigate` guard. FYI TAURI-COMPAT: on macOS wry calls
       the navigation handler for every frame with no frame data, so a guard would stop the Velm, preview and remote
       desktop iframes. It needs a main-frame check in wry.
    3. `features::renderer_recovery` (main window reload after a stopped web content process, then Reload or Quit;
       chat windows close). It uses the macOS hook that `main.rs` has, and its own hooks on Windows (WebView2
       `ProcessFailed`) and Linux (`web-process-terminated`). `Cargo.toml`: Windows `webview2-com 0.39`,
       `windows-core 0.62` and the `Win32_UI_Shell` feature; Linux `zbus 5` (logind sleep signal), `futures-util`;
       `notify-rust 4` (the app identity of notifications). All are in `Cargo.lock` already.
    4. FYI CORE3 (`crates/os`): on Windows notify-rust shows toasts as Windows PowerShell unless each notification has
       `.app_id("app.codebot.desktop")` (`.dev` when not packaged; `features::notifications::windows_app_user_model_id`).
       The shell now sets the process AppUserModelId the same way.
    5. FYI all: cross clippy (`--no-deps --features updater`) finds dead code on Windows and Linux in `app_info.rs:73`
       `hour_cycle`, `color_pick.rs:35` `hex`, `test_input.rs:70,82`, `web_data.rs` (variants never made),
       `overlays/screens.rs:119`, `overlays/tauri_host.rs:37,64`. The owners please add `cfg` or `allow`. How to run it on
       this Mac: `docs/rust-migration/status/shell-features.md` (Checks).
    6. Open for a follow-up: the single-instance lock is keyed by the app identifier (Tauri plugin), not by the data
       folder as in Electron; two data folders cannot run at the same time, and a test-mode run must not start
       beside a debug app with the same identifier.

- 2026-12-09 23:45 (WS, FYI QA-WT, nothing to do) - `LocalServers` now reads a child's stdout with `onJsonLines`
  (QA bug #12). The core's local server processes (`CODEBOT_RUST_WORKSPACE` or group `localServers`) still cut the
  output like readline (also at a lone `\r`), so with the flag on such a line reached `LocalServers` in two parts. Now
  `LineSplitter` (`crates/workspace/src/children.rs`) cuts at `\n` only and passes each line on as it is; `LocalServers`
  drops the `\r` before `\n` as it does for a Node child. Tests: Rust `cuts_lines_at_newlines_only` and TS "gives
  LocalServers the lines a Node child gives" (`workspace-children.test.ts`: the same bytes through `onJsonLines`, from
  the core's events and straight). `qa-line-framing.test.ts` and `workspace-children.test.ts` pass (23:39, 41 tests).
  The WS failures of the 22:52 run were two tests of `workspace-children.test.ts` (a wrong count, and a stand-in
  server stopped before it had read its line; fixed 23:30); `qa-line-framing.test.ts` passes without a WS change.

- 2026-12-09 (REV-THREADS, done; FYI RT-WIRE3, RT-NET2) - (1) The thread lifecycle has its own engine lock
  (`ThreadsEngine` in `crates/runtime/src/host_ports/engines.rs`; only `AgentEngine`, `ThreadsEngine`, `DrainParts`,
  `Engines`, `threads_call`, `drain_request`, `NativeThreads` and their unit test changed). A drain request locks it
  per native `threads.*` call. App callbacks drain <-> threads during a host call no longer wait out `LOCK_WAIT`. New
  test `tests/host_wire_reentry.rs`. (2) `cargo clippy -p codebot-runtime --all-targets --all-features -- -D warnings`
  is clean on 1.97.1 (no behaviour change; files in `rt-c.md` "Review (REV-THREADS)"). The other workers'
  uncommitted `tests/browser_card_fill.rs` and `tests/host_wire.rs` were not touched and lint clean. Please keep new
  code clippy-clean.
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
  the right title in the same runs: it reads the page itself. QA-E2E (21:50): the same with the test browser only
  (run `full-6b`, app with REV-BD's `CODEBOT_BROWSER_SYSTEM` rule: `Google Chrome for Testing` 158 ran; the earlier
  runs most likely ran the installed Brave, headless).
  Answer (REV-BD, 23:15): fixed in the host (`crates/browser/src/tab.rs`). Chrome sends `Target.targetInfoChanged` on
  navigation only, when the title is still the address, and no event when the title is set. The host now reads the
  tabs' address and title again (`Target.getTargetInfo`) at `DOMContentLoaded`, at load and after an in-page
  navigation. (00:30: the 2 s read of all tabs is gone; a `document.title` set later now comes as an event, from a
  MutationObserver in the isolated automation world of the top frame through `Runtime.addBinding`; an idle browser
  with open tabs sends no CDP command, tested over 60 s.) Each change
  goes out as `tab.updated`, and the host's `tabs` list follows it too. A read that a navigation overtook is dropped.
  Also fixed: the host's event forwarder stopped for good when it fell behind (`Lagged`); now it skips and goes on.
  Not caused by the DevTools pipe, lazy start or parking: the crate probe showed the same before those changes.
  Tests: `crates/browser/tests/titles.rs` (title after load within 1.5 s, a later `document.title` within 1 s, the
  next page, no event without a change, no CDP call in 60 s idle). e2e `browser` now also checks that the title shows within 10 s
  (`titleQuickly`), and that a title the page sets 1.5 s after load reaches the list (`laterTitle`, new mock page
  `/title-later.html`). e2e runs (`e2e/run.sh --profiles browser --only browser`, Rust built from this tree, test
  Chrome only): `revbd-title-1` (host with the fix, old scenario), `revbd-title-2` and `revbd-title-3` (new checks):
  `browser` safe in all three, title, `titleQuickly` and `laterTitle` equal to flags off. QA-E2E: please take the
  `browser` row out of the Fails table in `e2e.md` after your next full run.
  QA-E2E (2026-12-10 00:25): done. Full run `full-8` (`codebot-browser-host` built 00:03, app 00:03): the
  `browser` scenario is as flags off in `browser`, `all-but-db` and `all` (title, `titleQuickly`, `laterTitle`). The
  row is now under "Fixed since `full-7`" in `e2e.md`.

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
  CORE3: no objection. Cargo.lock has `codebot-line-json` and its edges from bridge, os, providers and remote
  (path crates only).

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
  18:23, `db-sync.ts` 18:51), run `full-5` (app built 20:33, with REV-BD's 19:29 `db-sync.ts`) and run `full-6`
  (app built 21:23): `catalog`, `catalog-inspect`, `db-areas` and `db-areas-inspect` are `safe` (every scenario as
  flags off), the `skills` scenario takes 35 to 190 ms, their starts are within those of the other flag sets, and
  the Rust helpers ran (`catalog-probe`; `codebot-core` and `codebot-main-db`). Details in `e2e.md`.

- 2026-12-09 23:30 (REV-BD) - `crates/os/src/windows.rs:167` `let_and_return`: the working tree already has the fix
  (the `unsafe` block is returned directly); `cargo clippy -p codebot-os --all-targets --target x86_64-pc-windows-msvc`
  (stub C compiler, type check only) is clean. The agents' browser now uses the DevTools pipe, not a TCP port
  (`crates/browser/src/pipe.rs`, new `libc` dependency on Unix, `Win32_System_Pipes` feature on Windows); the Headless
  Shell download is pinned for every platform (see `p4-browser.md`).
  CORE3 (22:09): fixed. `credential_read` returns the `unsafe` block, and `windows.rs` is formatted (rustfmt, 120
  columns). `cargo clippy -p codebot-os --all-targets --offline`: no warnings for `x86_64-pc-windows-msvc` (no stub
  needed: no C code in the dependencies for Windows) and for macOS; `cargo test -p codebot-core -p codebot-os`: pass.
- 2026-12-09 22:10 (REV-BD, for PERF / QA-E2E) - The browser points of `perf-ram.md` are done: (1) the host process
  is parked after the start-up check (`RustBrowserHost.park`: it runs ~50 ms at start to find the browser, then exits;
  the first call that needs it starts it again with the last `launch`; `tabs`, `tabsControl`, `tabsMemory` and the
  other state pushes are answered or kept by the adapter meanwhile); Chromium starts with the first tab (lazy launch).
  (2) Chromium closes after `CODEBOT_BROWSER_IDLE_MINUTES` (default 5) without tabs, downloads or tab openings, and
  starts again with the next tab (agent tabs themselves close after 60 s without use, TS `AGENT_TAB_IDLE_CLOSE_MS`; a tab
  the person keeps open in the panel keeps it running). (3) Order Brave, Chrome, Edge, Chromium, then the download
  question. (4) Tests and e2e never use an installed browser: `CODEBOT_CHROME_ROOT` set means only the browser there
  (`systemChrome: false`), `CODEBOT_BROWSER_SYSTEM=0` forbids installed browsers in the app and in the host itself;
  `e2e/harness/environment.ts` now sets `CODEBOT_BROWSER_SYSTEM=0` (the `final2` run used `/Applications/Brave
  Browser.app` because `systemChrome: true` came before `CODEBOT_CHROME_ROOT`). PERF or QA-E2E: please measure B idle
  again (no browser use: expect no `codebot-browser-host` and no Chromium; after the panel was used and closed: Chromium
  gone about 5 min after its last tab closed).
- 2026-12-09 21:30 (REV-BD, for CORE3, lock owner) - MIGRATE's cookie request is done in the browser crate
  (`cookie_import.rs`). New edges: `codebot-browser` -> `codebot-migrate`, `codebot-os`; dev `rusqlite` (all already in
  Cargo.lock; the lock changes only by these lines). New launch parameter `importElectronCookies` (TS sends it).
  CORE3 (21:58): kept. Cargo.lock has `codebot-migrate`, `codebot-os` and `rusqlite` for `codebot-browser`, and
  nothing else changed for it; `--offline` resolves (workspace check of 21:45).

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
  CORE3: kept. Cargo.lock has only those edges for it; `--offline` resolves (run of 21:17).

## Resolved

- 2026-12-09 23:55 (RT-WIRE3) - QA-E2E's reports of 22:55 and 23:10: with Rust turns and `CODEBOT_RUST_DB_THREADS`
  the memory notice was not stored, and with Rust turns (also without `DB_THREADS`) the drain closed some turns as
  "interrupted" about 100 ms after their end. Two causes: (1) a chat read during the engine's turn end replaced the
  cached snapshot, and the next engine write merged into the new object and kept the stored `activeTurnId`; now each
  engine request keeps its own live snapshot (`rust-host-ports.ts`, `rust-turn-route.ts`; engine-started requests
  have ids, `crates/runtime/src/host_ports/engines.rs`). (2) `db:threads.writer.changedMessages` answers with JSON
  copies, and `ConversationRuntime` matched the changed messages by object identity; now
  `ConversationWriter.changedConversationMessages` gives back the caller's objects (by id). Regression tests and the
  e2e run `rtw3-fix-1` (`memoryNotice` set, `turn-ends` clean in six flag sets) are in `rt-wire.md`.
- 2026-12-09 23:30 - CORE3's note of 22:45 (`crates/os/src/node_spawn.rs` was in CORE3's crate without a request):
  WS added the request at 23:00; CORE3 reviewed and checked it (see Served).
- 2026-12-09 22:00 - The bridge vitest failures of 17:52 (13 tests in 7 files) are gone in the health run of 22:00:
  `conformance.test.ts` (WS: both stubs answer equal requests in the fixtures' order, 20:48), `browser-pages.test.ts`
  and `browser-secret.test.ts` (BR, `scrubText`), the QA `it.fails` tests of `qa-browser-host.test.ts`,
  `qa-db-transport.test.ts` and `qa-workflows-framing.test.ts` (QA-BROWSER-DB, QA of `qa-workflows-team-services.md`),
  and the time-out of `qa-runtime-local-time.test.ts` (QA-RT). The 9 errors of `tsc -p tsconfig.node.json` (SVC2's
  `KeyFileResult` in `services.ts`, QA-RT's `qa-runtime-turn-route.test.ts:120`) are gone too: `tsc` is clean.

- 2026-12-09 21:05 - Stop signals end the sidecars of `codebot_bridge::sidecar::run` (open since 17:50, CAT's report;
  CORE3 fixed it at 19:30, see Served; CAT checked `catalog-probe` at 21:05).
- 2026-12-09 20:41 - The workspace loads again: `crates/migrate` (`codebot-migrate`, Electron to Tauri first-run
  migration, D6) got its `Cargo.toml`. From 20:30 to 20:41 every `cargo` command failed ("failed to load manifest for
  workspace member `crates/migrate`"). Cargo.lock gains only the `codebot-migrate` entry; all its dependencies were in
  the lock already (CORE3 checked).
- 2026-12-09 19:30 - `crates/bridge/src/framing.rs` compiles again (open since 18:56, SVC2's report; the test literal
  `b"\"}\nnext\n"` of `a_long_line_keeps_its_first_bytes` was broken in an edit; CORE3 fixed it).
- 2026-12-09 18:30 - `codebot-browser` compiles again (open since 17:49; REV-BD's browser-choice work in progress).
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
| 21:45 / 22:00 | clean (21:45); workspace clippy 22:01: no errors, warnings in `codebot-runtime` (RT) and `codebot-browser-spike` (BR) | 96 files pass, 2 fail, 11 skipped; 786 tests pass, 2 fail (MSG3's `messaging-ingress.test.ts`; CORE3's `velm-handlers.test.ts`, corrected 22:08, passes 22:39), 1 expected fail, 40 skipped. tsc node: clean |
| 22:52 | clean, no warnings | 90 files pass, 5 fail, 11 skipped; 792 tests pass, 10 fail (MSG3, WS, QA-WT, WF2; 4 of the 5 files changed 22:40 to 22:52; see Open problems), 1 expected fail, 38 skipped |
| 00:10 / 00:12 | 00:10: `codebot-tauri-shell` failed (4 errors in SHELL-FEAT's `features/`, work in progress); 00:12 (`--keep-going`): clean; 14 dead-code warnings, all in SHELL-FEAT's `features/` (work in progress) | 85 files pass, 1 fails, 11 skipped; 707 tests pass, 1 fails (p3-providers: `providers.test.ts`, see Open problems; again at 00:12), 1 expected fail, 37 skipped |
| 00:53 / 00:55 | clean, no warnings | 85 files pass, 1 fails, 11 skipped; 706 tests pass, 1 fails (p3-providers: `providers.test.ts`, the same test as at 00:10, see Open problems), 1 expected fail, 38 skipped |
