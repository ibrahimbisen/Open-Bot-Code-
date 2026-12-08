# p3-tauri status

## Done
1. Renderer fixes (Electron unchanged): `requestIdleCallback` guarded in `completion-sound.ts` and `perf-probes.ts` (no other callers); window drag via `web/src/window-drag.ts` (reads `--codebot-app-region`, which `vite.config.ts` mirrors from `-webkit-app-region`; also `data-tauri-drag-region`; double click maximizes); dropped paths via `web/src/drop-paths.ts` (`tauri://drag-drop` -> synthetic drop with path-bearing `File`s -> shim `getPathForFile`). Real OS drag/IME still untested by hand.
2. Real IPC: `ipc_invoke` -> `src/core.rs` (in-process bridge server on its own 2-thread tokio runtime, joined by a duplex pipe, wire = bridge protocol) -> codebot-workspace (`explorer:*`, `workspace:*`), codebot-catalog, codebot-os (notify, idle). Allow-list = registered methods; everything else is rejected. `SPIKE_MODE=explorer` = mock app + real `explorer` preload group: the Files panel lists real files with git dots (`tauri-spike/explorer-real-files.jpg`). Unit test lists real files through the pipe. Folders come from `CODEBOT_TAURI_FOLDERS` (the shell has no agent list yet). It re-registers methods itself instead of calling `codebot_core::Services::register`, because that one cannot take a folder source and I may not edit crates/core. Next: add `Services::register_with(config)` there and use it.
3. Shell pieces (`src/shell.rs`): tray (open/quit, left click shows main), main window 1200x820 and chat windows 560x760 (one per server+agent, Overlay title bar, traffic lights 12,13), deep link scheme `codebot://` (cold-start queue `shell:take-pending-deep-links`, live event `shell:deep-link`), single instance (second launch shows main window and forwards links), notification via `os:notify.show`. Tray, deep links and single instance compile and are wired; only the window/tray open path was run by hand (macOS). Deep link and second-launch paths not clicked.
4. Measurements below; screenshot added.

## Updater plan (D6, not built)
Tauri updater needs its own signed manifest (`tauri-plugin-updater`, ed25519 key, `latest.json` per target). Existing Electron installs cannot self-update into it. Plan: (a) ship one last Electron release whose update feed points to the Tauri installer (download + run, then quit) or ship Tauri as a new app id side by side; (b) from then on use `tauri-plugin-updater` against the same server as today's feed (no upstream calls from this repo); (c) keep the renderer's existing "update available" UI, mapped to the `updater:*` channels in Rust; (d) macOS needs notarization, Windows signing, Linux AppImage/deb manifests.

## Measurements (this Mac, 8 GB, other agents running: noisy)
- Release binary 25.9 MB (previous spike 23.8 MB; added tray, deep link, workspace, catalog, os). The .app is binary + 56 MB renderer compressed inside; not re-bundled this run.
- First paint, release, explorer mode, 3 runs: 3.2 s, 2.7 s, 3.2 s (spike mock: 2.8-3.4 s). Debug: 2.7 s when idle, 7 s under load.
- Memory 12 s after start (RSS sum of shell + WebKit GPU/WebContent/Networking): release about 600 MB (shell 130, WebContent 349, GPU 120, Networking 15), debug about 175 MB right after panel open (different moment; do not compare). The method is ps RSS, not the earlier one.

## Next (ordered)
1. Use a shared `Services::register_with` in crates/core; real agent folders instead of the env var.
2. Route the rest of the IPC groups (db, providers, claude) when those crates are ready; native dialogs (tauri-plugin-dialog), clipboard plugin.
3. Island/dock/PiP windows, vibrancy, strict CSP (currently null), capability scopes.
4. Windows and Linux runs; real IME and file-drag checks.
5. Updater (see plan).

## Run
```
heavy-lock.sh node node_modules/vite/bin/vite.js build --config crates/tauri-shell/web/vite.config.ts
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p3-tauri
heavy-lock.sh cargo test -p codebot-tauri-shell
SPIKE_MODE=explorer CODEBOT_TAURI_FOLDERS=/some/dir $CARGO_TARGET_DIR/debug/codebot-tauri-shell
```
Test hooks: `SPIKE_TRACE=1` logs channels; `SPIKE_EVAL_FILE=x.js` runs a script in the main window after 8 s.
