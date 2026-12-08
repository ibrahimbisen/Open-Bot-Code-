# Brief p3-tauri (resume)
Read docs/rust-migration/tauri-spike-report.md, status/p2-tauri.md, status/p3-core.md.
A first run was stopped by a session restart; partial work committed in 52b8633bb2 (crates/tauri-shell, src/renderer/src/completion-sound.ts, perf-probes.ts). Continue from there.
Package: move the Tauri shell from mock data toward real data and fix the spike's compatibility breaks.
1. Renderer fixes (minimal, keep Electron identical): guard requestIdleCallback everywhere; cross-shell window dragging instead of -webkit-app-region; shell-agnostic dropped-file paths (Electron webUtils vs Tauri drag-drop event).
2. Real IPC: Tauri ipc_invoke forwards to the Rust services (crates/workspace explorer, catalog, os) per runtime-pattern.md and p3-core's codebot-core registry (do NOT edit crates/bridge, crates/core or src/main/index.ts) so the explorer shows real files in the Tauri app.
3. Shell-side OS pieces: tray, notification display, deep links (the app's URL scheme), main/chat windows, single-instance. Document the updater plan (D6) without building it.
4. Re-measure size, start time, memory; screenshot the explorer with real files into docs/rust-migration/tauri-spike/.
Debug builds only unless measuring; always through heavy-lock; delete your target dir at the end.
