# PERF: RAM of the Electron app and the Rust/Tauri app

Owner: PERF. Product code: not changed. Tools (new): `e2e/perf/` (reuses the QA-E2E harness modules in `e2e/harness/`
and `e2e/mocks/`). Raw data: `.codebot-build/perf/runs/final/` (one JSON per session, `summary.md`). Tree: branch
`rust-rewrite` at `d66486fb3` plus the live work of the other workers (shared tree).

__RESULTS__

## Method

### Apps
| id | what runs | build |
|---|---|---|
| A | Electron app, every `CODEBOT_RUST_*` switch off | `electron-vite build` (production renderer from `codebot-app://`, no packaging) into `out-perf-app/`, Electron 45.3.0 from the e2e cache |
| B | Same Electron bundle, Rust parts on where they work (list below), plus `CODEBOT_VELM=1` | Rust sidecars from ONE release build (`cargo build --release`): `codebot-core`, `codebot-db-host`, `codebot-main-db`, `provider-host`, `codebot-browser-host` |
| C | Tauri shell (`codebot-tauri-shell`, release, `tauri/custom-protocol`, renderer embedded) with the in-process Rust core, `SPIKE_MODE=explorer` (the real App on the preview mock, real explorer), `CODEBOT_VELM=1` | same release build; renderer built with `vite build --config crates/tauri-shell/web/vite.config.ts` into `.codebot-build/perf/tauri-web-dist` (passed with `TAURI_CONFIG`, the tracked `web/dist` is untouched) |
| V | C, plus a Velm board opened right after start (see "Velm") | as C |
| H | A with the windows hidden (never shown), only "idle 60 s": the same window state as C | as A |

B switches: `CODEBOT_RUST_CORE`, `GROUPS=explorer,localServers`, `WORKSPACE`, `WHATSAPP`, `DB`, `PROVIDERS`, `ACP_FACADE`,
`CLAUDE`, `RUNTIME=1`, `WORKFLOWS`, `BROWSER`, `BROWSER_PAGES`, `TEAM`, `SERVICES`, `CATALOG`, `CODEBOT_VELM`. Left out,
from the QA-E2E run `full-3` (2026-12-09) and my own smoke runs:
- the 14 `CODEBOT_RUST_DB_<AREA>` switches: every start waits about 60 s (e2e `db-areas` "startup FAIL": 62-65 s; my
  smoke run of B with them: 61 s before `window.codebot` existed, both on the prep and the measured launch);
- `RUNTIME=1,turns,channels,data`: the turn differs (`userMessages` off=2, here=1);
- `MESSAGING`: connect writes the real OS keychain (e2e note), and no messaging step is measured.
The browser switches stay on: the local page loads; only its title is not reported (`127.0.0.1:<port>/page.html`
instead of the page title; same as e2e `browser` FAIL).

velmd (A has no Velm: `CODEBOT_VELM` needs `CODEBOT_RUST_CORE`): the only velmd on this Mac is the DEBUG build
`~/Developer/.cargo-target-velm/debug/velmd` (77 MB), copied into the run folder. B and V use the same file.

### Sessions and points
Per session, a new temp folder (own `HOME`, `--user-data-dir`, registry, Codex home), `--use-mock-keychain`, the fake
Codex (`e2e/fixtures/fake-codex.cjs`, no model tokens), the egress proxy (only loopback allowed), the local web mock.
Electron windows: the e2e start hook (shown inactive, opacity 0, no focus, no Dock icon). Tauri: `CODEBOT_SHELL_TEST=1`
(hidden windows, no Dock icon, no tray).

Electron (A, B): a prep launch (not measured) saves the setup with the fake Codex and makes one agent "Perf Agent"
(its first message is a first turn), then a graceful quit. Then the measured launch on the same profile:
1. `idle60`: read at 60 s after the spawn.
2. `turn`: click the agent in the side bar (opens its chat), send one message through the fake Codex, wait for the
   finished reply, wait 15 s, read.
3. `browser`: `browser.open` of the local page with the agent's thread as owner (what the panel's address bar does),
   wait until it loaded, then open the side panel and its Browser pane with clicks (button "Open side panel", then
   "Open Browser"), wait 15 s, read. The browser stays open for the next points.
4. `velm` (B only): `velm.connectInfo` (starts velmd), a small board through velmd's import (12 sticky notes,
   `e2e/perf/velm-board.ts`), `velm.openBoard` (the app opens its Velm tab with the board), wait until the board's
   canvas exists (`boards.html` -> board iframe -> `canvas`), wait 20 s, read.
5. `idle10m`: 10 min with no action after step 4, read; then a graceful quit.
The 10-minute tail of a session runs while the next session starts (the tails overlap; each session reads only its
own processes).

Tauri (C, V): no action is possible after about 8 s (see "Limits"), so: C = start, `idle60`, `idle10m`, no action.
V = start, at once `velm:connect-info` through `ipc_invoke`, the same 12-note board through velmd's import, then a
same-origin iframe `/velm/boards.html?embed=1&board=<id>` with the app's handshake (`velm:hello` -> `velm:init` with
token and apiBase -> `velm:ready`), the board's canvas checked, read at 60 s after the spawn.

### What is read
At each point: three readings 2 s apart; the reading with the median total is kept. Per reading, for every process of
the app: `phys_footprint` from macOS `footprint -f bytes -j` (one call for all pids; the middle reading also with the
category breakdown) and RSS from `ps`. The app's processes:
- Electron: the main process and all its descendants (helpers, Rust sidecars, velmd, the browser host's headless
  Chromium, shells), plus any process whose arguments name the session folder (crashpad). The fake Codex (a Node
  process) and its children are left out of the totals (a real Codex CLI would take its own memory in both apps).
- Tauri: the shell, its descendants (velmd), and the WebKit XPC services (`com.apple.WebKit.WebContent`, `.GPU`,
  `.Networking`; parent launchd) that appeared while that session was starting (no other Tauri session was starting
  then; no other WebKit process ran on this Mac).
`footprint` totals are the headline numbers (what Activity Monitor calls "Memory"; includes compressed memory). RSS
sums count shared pages (Electron framework, dyld cache) once per process and drop compressed pages, so they are
higher or lower than the real use; they are shown only for reference.

Startup: from the spawn to the moment the first agent's name is in the page (`MutationObserver`, wall clock in the
page, no polling gap). Electron includes the start hook (the main process waits for the inspector; `hookResumedMs`
in the JSON, about 0.2-0.3 s). Tauri: the mock's first agent ("Chief"), A/B: "Perf Agent".

### Medians
3 sessions per app (A, B, C, V, H); the tables give the median of the 3 session values, with all 3 values.

## Environment
Mac18,5 (Apple M6, 12 cores, 24 GB), macOS 27.0 (26A425). The Mac was in use by about 20 other workers: load
average 10-15, frequent cargo builds. The measurement ran inside `~/Developer/heavy-lock.sh` (nice 19), so no other
lock holder (cargo build, vitest, e2e) ran at the same time, but cargo test/check/clippy of other workers did (slots
2 and 3). Startup times are therefore slow and noisy; memory is less affected (footprint includes compressed pages).
