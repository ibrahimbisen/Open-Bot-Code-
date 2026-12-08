# p2-tauri status: Tauri 2 shell spike

Done: crate `crates/tauri-shell` (compiles, clippy clean, release and debug .app bundles built). Renderer builds without electron-vite (`web/vite.config.ts`), runs the full App in WKWebView on mock data, the real preload runs over Tauri invoke/events, compat probes run and report. Full results: `docs/rust-migration/tauri-spike-report.md`. Screenshots: `docs/rust-migration/tauri-spike/`.

## Next (ordered)
1. Guard `requestIdleCallback` in `src/renderer/src/completion-sound.ts` (renderer fix; the shell polyfills it meanwhile).
2. Window drag: replace `-webkit-app-region` with `data-tauri-drag-region` / `startDragging`; test `titleBarStyle: Overlay` and traffic-light inset.
3. Drag-drop paths: fill `droppedPaths` from `tauri://drag-drop`; native dialogs via tauri-plugin-dialog; clipboard plugin for readText.
4. Real `ipc_invoke` dispatcher into the Rust core with a channel allow-list; strict CSP; capability scopes.
5. Run `SPIKE_MODE=compat` on Windows (WebView2) and Linux (WebKitGTK); real IME and file drag tests by hand (compat mode has the panel).
6. Other windows (island, dock, PiP), vibrancy, other preloads, updater, signing.

## Open problems
- Windows and Linux untested. Real IME and OS file drag untested.
- Cargo.lock was updated by this crate's dependencies; I did not commit it (shared file).
- Memory/start numbers are noisy (8 GB machine, other agents running).

## How to run
```
cd <repo>; heavy-lock.sh node node_modules/vite/bin/vite.js build --config crates/tauri-shell/web/vite.config.ts
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p2-tauri
heavy-lock.sh cargo build -p codebot-tauri-shell
SPIKE_MODE=mock|bridge|compat [SPIKE_REPORT_DIR=/tmp/x] $CARGO_TARGET_DIR/debug/codebot-tauri-shell
(cd crates/tauri-shell && heavy-lock.sh cargo tauri build --bundles app)   # add --debug for debug bundle
```
