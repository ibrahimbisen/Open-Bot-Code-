# WP5 status (browser spike), written 2026-12-08 13:25 CST

## Done
- Crate `crates/browser-spike` (lib + `codebot-browser-spike` binary, subcommands fetch/check/diff/perf/soak) compiles in release.
- Downloader with SHA-256 pin (mac-arm64 recorded; win64/linux64 URLs present, hashes UNRECORDED), launcher (profile dir, proxy flag, DevToolsActivePort), own CDP client, ports of navigate, snapshot, click/type, screenshot, screencast.
- 10 fixtures + `latency`, `anim`, `proxytest` pages; TS reference runner `tools/ts-snapshot.ts` (run with `--tsconfig-override tools/tsconfig.json` because the workspace link `@codebot/contracts` is missing from node_modules).
- Report: `docs/rust-migration/browser-spike-report.md` has all numbers and the D1 recommendation (go on mac).
- Chrome and profiles are in /Users/ibrahimbisen/CodeBot/browser-spike/ (chrome/ 375 MiB, profiles/, soak.log). No Chromium left running.

## Next (ordered)
1. Run `check`, `diff`, `perf` on Windows and Linux; record hashes with `spike fetch --record` and put them in `download.rs`.
2. Replace ps-based RSS/process counting with a Windows-capable approach (Job Object kill tree).
3. Check the iframe duplicate seen in the TS snapshot on an http page; port cross-origin frame contexts and the drawn-only fallback.
4. UI side of the pane: JPEG decode, input mapping, resize, IME; test hidden/offscreen headful window.
5. 30 minute soak (only 10 minutes run) and memory trimming ideas (flags, install pruning).

## Open problems
- Install is 375 MiB, not ~150 MB.
- RSS ~1.8 GB under churn on an 8 GB machine.
- Workspace links for bun (`@codebot/contracts`) are missing in node_modules of the new folder.

## Moved
All files moved from the old repo into this folder on instruction; old repo restored (crates/browser-spike/Cargo.toml and src/lib.rs back to scaffold, my Cargo.lock removed).
