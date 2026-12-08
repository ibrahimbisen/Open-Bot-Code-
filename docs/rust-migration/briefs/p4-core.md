# Brief p4-core
Read status/p3-core.md, status/p2-tauri.md, p3-tauri notes (status/p2-tauri.md and git log for 34faa7cbbd), runtime-pattern.md.
You own crates/core (codebot-core registry), crates/bridge, crates/tauri-shell, src/main/rust-bridge/index.ts, src/main/index.ts, package.json this phase.
1. Add a shared setup in crates/core (e.g. `Services::register_with(config)`) used by BOTH the codebot-core sidecar and the Tauri shell, and remove the shell's duplicated setup.
2. Make the Tauri shell use the real app config: real agent/project folders from the app's data (read-only from a COPY of the app data or a test profile — never write to ~/Library/Application Support/CodeBot), not the test setting.
3. Apply the wiring patches other agents left in their status files (status/p3-claude.md, status/p3-providers.md) for CODEBOT_RUST_CLAUDE / CODEBOT_RUST_PROVIDERS, behind flags (off by default), with TS fallback.
4. Smoke-test the dev Electron app (separate profile) and the Tauri shell. Kill everything you start.
