# Shell features (SHELL-FEAT)

The OS features of the Electron main process (`src/main/`), ported to the Tauri 2 shell (`crates/tauri-shell`).
SHELL-FEAT's code is in `crates/tauri-shell/src/features/`. The shared files have small hooks only (see
`integration-health.md`, entries of 2026-12-09 23:50 and 2026-12-10 00:55).

Status words:
- **Done**: the behaviour is the Electron behaviour. Tests or a test-mode run show it.
- **Signed build**: the code is done, but only a signed bundle or real hardware can show it. Verify on the signed build.
- **Partial**: a part is done. The table gives the missing part and the reason.
- **Waits**: the code is ready, but it needs a service that the Tauri shell does not have yet.
- **N/A**: the Electron app does not have this feature.

## Checks

- `cargo clippy -p codebot-tauri-shell --all-targets --offline -- -D warnings` (macOS, also with `--features updater`):
  clean.
- `cargo test -p codebot-tauri-shell --offline --features updater`: 257 passed (all tests of the crate).
- Windows (`x86_64-pc-windows-msvc`) and Linux (`x86_64-unknown-linux-gnu`) cross clippy with `--no-deps
  --features updater`: no finding in `features/`, `update.rs`, `native.rs` or `main.rs`. The findings that stay are
  dead code in other agents' files (`app_info.rs`, `color_pick.rs`, `test_input.rs`, `web_data.rs`, `overlays/`), see
  `integration-health.md`. The cross check needs stub C, archiver, `pkg-config` and resource compiler scripts and a
  temporary `icon.ico` (`TAURI_CONFIG`), because this Mac has no Windows SDK and no Linux sysroot. That is a type
  check only, not a build.
- `npx vitest run --project renderer crates/tauri-shell/web/src/app-input.dom.test.ts`: 11 passed (the key and
  context menu script in a DOM).
- Test-mode runs (`CODEBOT_SHELL_TEST=1`: no Dock icon, never focused, temporary `HOME` and data folder, no network):
  - `window.__codebotAppInput` is installed.
  - `shell:app-input`, `app:get-behavior-preference`, `app-update:get-feed`, `app-update:set-feed-url` (a refused
    `http://` URL and a saved `https://` URL) and `update:get-preference` answer.
  - Events can be listened to.
  - `plugin:tray|new`, `plugin:app|version` and `plugin:menu|new` are refused (capabilities).
  - `window.open` is refused.
  - `<data>/logs/main/main.log` exists with mode 0600 and the Electron line format.
  - `codebot-update-feed-v1.json` is `{"version":1,"url":"https://mirror.test/codebot/"}`.

## Table

| Feature | Electron source | Rust | Status | Verified by |
| --- | --- | --- | --- | --- |
| App menu: the macOS menu bar (app, Edit with Speech, View, Window). Windows and Linux hide the menu but keep its keys. Same items, accelerators, roles and enabled states. Quit is a plain item with the quit guard. | `main-window.ts` `configureApplicationMenu` | `features/app_menu.rs` | Done. "Stop all agents" waits for the agent service. "Check for Updates…" opens the update settings and starts a check. | Unit tests (items, accelerators, the TS source); test-mode run |
| Context menu of the app pages: Copy Link, Copy Image, spelling guesses (at most 5), Undo to Select All with the editor's enabled states, Paste and Match Style. | `main-window.ts` `attachAppInput`, `chatContextMenuItems` | `features/app_input.rs`, `features/app_input.js` | Done on macOS (a native `NSMenu`: WebKit's own edit actions and `NSSpellChecker`). Windows and Linux: a Tauri menu; the edit items use `SendInput` (Windows) and the WebKitGTK editing commands (Linux). Partial: there are no spelling guesses off macOS (WebView2 and WebKitGTK give no guesses to the app). Linux shows Undo and Redo as enabled always. Shift+right-click shows WebKit's own menu with Inspect Element. | Unit tests (items, params, macOS spell checker); DOM tests (11) |
| App keys: F12 and Cmd/Ctrl+Alt+I (developer tools), interface size keys, Select All (input, canvas, contentEditable), Shift tracking. | `main-window.ts` `attachAppInput`, `interface-size-service.ts` | `features/app_input.js`, `features/app_input.rs`, `features/mod.rs` `interface_size_step` | Done. Waits: the interface size needs the `app:*-interface-size-preference` channels (CORE3 port). Cmd/Ctrl+W (close the browser tab) waits for the browser service. | DOM tests; unit tests |
| Quit key: hold Cmd+Q, or press it two times, with the hint event. | `quit-shortcut.ts` | `features/keys.rs` | Done (macOS, as Electron). | Unit tests against the TS constants and events |
| Quit guard: Cmd+Q asks while it is on. Close the main window while agents work: Keep Running, Quit or Cancel. | `main-window.ts`, `index.ts` | `features/lifecycle.rs` | Done. The count of working agents waits for the agent service (it is 0 now). | Unit tests (`close_action`, the second launch) |
| Tray (macOS menu bar icon): shown only while the app keeps running in the background, while hidden with working agents, or while remote control is on. Open and Quit. | `background-tray.ts` | `features/tray.rs` | Done. The "remote control" lines wait for the remote desktop host. | Unit tests (menu, visibility rule) |
| Notifications: the test and welcome notifications. The app is the sender (name, icon, a click opens the app). | `desktop-notifications.ts`, `ipc/notification-handlers.ts`, `index.ts` `setAppUserModelId` | `routes.rs` (CORE3; the core shows them), `features/notifications.rs` | Partial. Done: macOS packaged bundles post as the app (`set_application` with the bundle identifier; else macOS shows them as Finder's). Windows: the process has the AppUserModelId `app.codebot.desktop` (`.dev` when not packaged). Waits: the click targets (`notifications:opened-event`, `notifications:workflow-opened-event`, machine alerts) and the retained set of 50 need the agent, workflow and machine services. | Unit test; Signed build (the bundle identity, Windows toasts) |
| Deep links: `codebot://` and https app links (invite, plugin, agent template, Marketplace), MCP sign-in codes, Slack and Discord install grants. One slot, newest link wins; sent when the main page is ready. | `deep-link-router.ts`, `index.ts` | `features/deep_links.rs`, `features/mod.rs` | Done. A page load, a stopped web content process and a closed main window make the receiver not ready again. | Unit tests (parsers, router) |
| Scheme registration. | `index.ts` `setAsDefaultProtocolClient`, `linux-desktop-entry.ts` | `main.rs` (`register_all`), `tauri.conf.json` `plugins.deep-link` | Partial. As Electron: Linux always, Windows only when packaged (a debug run must not take the installed app's links), macOS from the bundle. Never in the test mode. Missing: Electron's AppImage launcher entry (`~/.local/share/applications/codebot.desktop` with the icon, `StartupWMClass=codebot` and the launcher choice). The Tauri plugin writes `<binary>-handler.desktop` instead. This needs the Linux package names first (binary name, WM class). | Signed build |
| Open-file event, global shortcuts, Dock badge and bounce, About panel. | (none) | - | N/A: the Electron app does not use them. | Search of `src/main` |
| Single instance: a second start gives its arguments to the running app (link first, then the main window; during the quit, a start after the exit). | `index.ts` `requestSingleInstanceLock`, `second-instance` | `main.rs` (`tauri-plugin-single-instance`), `features/lifecycle.rs` `on_second_instance` | Partial. The plugin keys the lock by the app identifier, but Electron keys it by the data folder. So two data folders cannot run at the same time, and a test-mode run must not start beside a debug app. Electron's log line "Another CodeBot (process N) uses this data folder…" is also missing. The fix is an own lock in the data folder (Unix socket and Windows named pipe); it is not done. | Unit tests (`second_launch_response`) |
| Window state: position, size, the display (multi-monitor), clamped into the work area. Maximized, full screen and minimized bounds are not saved (as Electron). | `main-window-state.ts` | `features/window_state.rs` | Done. The same file as Electron (`codebot-main-window-state-v1.json`). | Unit tests (placement, writes) |
| Main window life: close hides (macOS, or "keep running in the background"), quit with the last window (Windows, Linux), Dock click shows it again, quit hides all windows first. | `main-window.ts`, `index.ts` | `features/lifecycle.rs` | Done. | Unit tests |
| Stopped web content process: the main window loads again with `?restarted=1`, at most 3 times in 60 s, then asks Reload or Quit (when it is shown). A chat window closes. | `main-window.ts` (`render-process-gone`) | `features/renderer_recovery.rs` | Done. macOS: WebKit gives no reason (a crash). Windows: WebView2 `ProcessFailed` with its reason. Linux: WebKitGTK `web-process-terminated`. | Unit tests (rule, reasons, URL, TS constants); a real crash is not run |
| New windows from a page are refused. | `main-window.ts` `setWindowOpenHandler` | `features/mod.rs` `app_window_builder` | Done. | Test-mode run (`window.open` is refused) |
| Navigation guard of the main window (`will-navigate` to a URL that is not the app). | `main-window.ts` | - | Not done. On macOS wry calls the navigation handler for every frame, with no frame information. A guard would also stop the Velm, preview and remote desktop iframes. It needs a main-frame check in wry (FYI TAURI-COMPAT). | - |
| Native dialogs (open, save, message box). | `ipc/*-handlers.ts`, `folder-dialog.ts` | `dialogs.rs`, `native.rs` (CORE3) | CORE3's rows. SHELL-FEAT's own dialogs (close while working, quit, renderer stopped) use the same parts. | (CORE3) |
| Open external links, show an item in its folder. | `shell.openExternal`, `shell.showItemInFolder` in services | `native.rs` `app:open-url` (CORE3); the service channels | CORE3 and service rows. | (CORE3) |
| Clipboard: text, and images (Copy Image) with PNG and TIFF (macOS), DIB and PNG (Windows), GTK pixbuf (Linux). | `webContents.copyImageAt`, `clipboard` | `features/clipboard.rs` | Done. | Unit tests (macOS private pasteboard, not the user's; DIB; data URL) |
| Keep this computer awake (also on battery when set). | `keep-awake.ts` | `features/power.rs` | Done on macOS (IOKit assertion) and Windows (power request). Not on Linux (as Electron: the switch does not exist there). | Unit tests (rule, start and stop of the assertion) |
| Sleep and wake: routines stop before the sleep and start again when the network is back (at most 120 s). | `routine-wake.ts`, `index.ts` `powerMonitor` | `features/power.rs` | Done: macOS (NSWorkspace sleep and wake), Windows (`PowerRegisterSuspendResumeNotification`), Linux (logind `PrepareForSleep`). Waits: the other wake work of `index.ts` (messaging, remote servers, island and dock) belongs to those services. | Unit tests (wake rule, deadline); Signed build (real sleep) |
| Launch at login. | `login-item.ts` | `features/login_item.rs` | Done: macOS `SMAppService`, Windows `Run` value, Linux autostart file. Development runs have no login item (as Electron). | Unit tests (Windows and Linux rules); Signed build (macOS) |
| App behaviour settings (launch at login, background, keep awake, quit guard). | `app-behavior-service.ts`, `ipc/app-inputs.ts` | `features/app_behavior.rs` | Done. The same file as Electron. | Unit tests; test-mode run |
| Web permissions of the app pages (microphone, location, full screen; refuse the rest). | `renderer-permissions.ts` | `features/permissions.rs` | Done. | Unit tests |
| System permission prompts: the texts of the microphone, screen, audio, Automation, calendar, reminder and location prompts; the entitlements. | `electron-builder.yml` `mac.extendInfo`, `build/entitlements.mac.plist` | `Info.plist`, `entitlements.plist` | Done: the same texts and entitlements, less the two JIT entitlements of V8. The screen recording status belongs to the screen capture service. | Unit test (compares the files); Signed build (the prompts) |
| macOS activation policy. | `index.ts` `ensureMacApplicationPresence`, `app.dock.hide` | `main.rs` | Done: a regular app; the test mode is an accessory app with no Dock icon. | Test-mode runs |
| Main log file: `<data>/logs/main/main.log`, 1 MiB then `.1`, mode 0600, redacted, `ISO LEVEL [main] message`. Rust panics go to it. | `provider-log.ts` `startMainLog` | `features/logs.rs`, `main.rs` `init_logging` | Done. | Unit tests; test-mode run |
| Crash dumps and the run marker. | `index.ts` `crashReporter.start`, `RunMarker`, `StartAttempts` | - | Partial. There is no Crashpad: native crashes go to the system's reports (macOS `~/Library/Logs/DiagnosticReports`, Windows Error Reporting, Linux core dumps), panics go to the main log. Not ported: the run marker (the warning for a previous run that did not quit cleanly) and the start attempts with the start recovery window. | - |
| Update server URL (Settings > Updates): the saved URL, then `CODEBOT_UPDATE_URL`, then the build's GitHub releases. https, or http on the own network only. | `app-update/update-feed.ts`, `update-feed-service.ts`, `ipc/app-update-handlers.ts` | `features/update_feed.rs` | Done: `app-update:get-feed`, `app-update:set-feed-url`, the same file and log lines as Electron. | Unit tests (URL rules, order, file, catalog texts); test-mode run |
| Updater: check, download (signature checked), install, restart. | `update-service.ts` | `update.rs` (with CORE3), `tauri.updater.conf.json` | Prepared. On in a packaged app with a public key of the build; `CODEBOT_TAURI_UPDATER` turns it on or off. It reads the feed at each check and asks for `tauri-latest.json`. Windows installs in the passive mode and starts the app again (`quitAndInstall(false, true)`). Release steps below. | Unit tests; Signed build |
| Update preference: `codebot-update-preference-v1.json` in the data folder, `{version: 1, ...}`, defaults as Electron. | `update-preference-store.ts` | `update.rs`, `native.rs` | Done (it was `update-preference.json` in the shell's own folder, with another default). | Unit tests |
| Tauri capabilities (least privilege). | - | `capabilities/default.json`, `capabilities/overlays.json` | Done: only event listen and unlisten, window start dragging, and toggle maximize (main and chat). | Test-mode run (refused calls) |

## Release steps for the Tauri updater (not done here)

No key is made and no workflow is changed here.

1. Make the updater key pair one time: `cargo tauri signer generate`. Keep the private key and its password as
   repository secrets (`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`).
2. Put the public key in `crates/tauri-shell/tauri.updater.conf.json` (`plugins.updater.pubkey`). Alternatively, set
   `CODEBOT_UPDATER_PUBKEY` when you build.
3. Build with `--config tauri.release.conf.json --config tauri.updater.conf.json`. This makes the signed updater
   files (`createUpdaterArtifacts`).
4. Make `tauri-latest.json` from the `.sig` files and the file URLs, and upload it with the files to the GitHub
   release. The app reads
   `https://github.com/ibrahimbisen/Open-Bot-Code-/releases/latest/download/tauri-latest.json`.
5. `dangerousInsecureTransportProtocol` is on so that an http server on the own network works (as in Electron).
   `features/update_feed.rs` refuses all other http URLs.
6. Recommended when all releases are signed by this Tauri CLI: set `requireSignedVersion` (it stops a downgrade
   through an old signed file).
