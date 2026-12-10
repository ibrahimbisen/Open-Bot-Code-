# PERF: RAM of the Electron app and the Rust/Tauri app

Owner: PERF. Product code: not changed. Tools (new): `e2e/perf/` (reuses the QA-E2E harness modules in `e2e/harness/`
and `e2e/mocks/`). Raw data: `.codebot-build/perf/runs/final2/` (`electron/`, `tauri/`, and `combined/` with one JSON per session and
`summary.md`). Binaries and bundles: built once from branch `rust-rewrite` at `d66486fb3` plus the live work of
the other workers (shared tree), by `e2e/perf/build.sh`; the measurement ran later at `3bf8758cc` with the same
binaries. An earlier run (`final`) was stopped by the 19:35 pause and is not used.

To repeat: `e2e/perf/build.sh`, then
`node node_modules/tsx/dist/cli.mjs e2e/perf/measure.ts --plan A,B --runs 3 --hidden-runs 3 --out <dir>` and
`... measure.ts --plan V,C --runs 3 --sequential --out <dir>` (Tauri sessions one at a time), then
`node node_modules/tsx/dist/cli.mjs e2e/perf/summarize.ts <dir>`.

## Results (run `final2`, 2026-12-09 20:51-21:29 local; median of 3 sessions)

### Headline: total memory of the app (sum of `phys_footprint` over all its processes, MiB)
| point | A Electron, Rust off | B Electron, Rust on | C Tauri + Rust core | V = C + Velm board | H = A, hidden |
|---|---|---|---|---|---|
| idle 60 s | **568** (540-588) | **595** (559-604) | **246** (245-264) | - | 576 (564-581) |
| after 1 chat turn | **589** (546-605) | **629** (579-643) | not run (see "What C could not run") | - | - |
| + browser panel, local page | **667** (626-684) | **860** (826-870) | not run (see "What C could not run") | - | - |
| + Velm tab, 12-note board | no Velm in A | **969** (941-984) | - | **329** (326-332) | - |
| after 10 min idle | **632** (590-644) | **963** (939-982) | **244** (243-256) | - | - |
| startup to first agent shown, ms | 2108 (1294-3385) | 1703 (1258-2816) | 2675 (2212-2855) | 1288 (949-2672) | 3775 (2839-6855) |

The range in brackets is the lowest and highest of the 3 sessions. RSS sums (MiB, median), only for reference:
A 387 / 396 / 644 / - / 210; B 374 / 376 / 740 / 835 / 412; C 45 / - / - / - / 21; V 44 (velm); H 293.

How to read it:
- **Same point (idle 60 s, the app open with its agent list):** Tauri C uses **246 MiB**, Electron A **568 MiB**: C is **57 % less**
  (322 MiB less). After 10 min the gap is larger (244 against 632 MiB), but A then still has its chat and browser
  page open and C has not, so that pair is not the same state.
- **Velm board open:** Tauri V **329 MiB**, Electron B **969 MiB** (B also still has its browser panel open;
  B without the browser host would be about 740 MiB, see the breakdown).
- **B is not smaller than A.** With the Rust parts on, Electron uses 27 MiB more at idle and 193 MiB more with the
  browser open. The Rust sidecars are small (codebot-core 4-22 MiB), but the Electron main process does not get
  smaller (226 -> 229 MiB) and the Rust browser host starts its own Chromium (about 225 MiB).
- **The C numbers are a lower bound, not an equal workload.** C is the shell with the real App on the preview mock
  (mock data, no agent runtime, no provider, no browser) and its page is suspended by WebKit about 8 s after load.
  Footprint counts compressed pages, so suspension does not hide memory (the suspended WebContent shows RSS 0-15 MiB
  but footprint 197-210 MiB). H shows that hiding does not make Electron smaller (576 against 568 MiB), so the
  difference between A and C is not caused by the hidden window. But C does less work than A after start.
- Startup times are noisy (load average 5-15 from the other workers) and not a valid speed comparison; all apps
  start in 1-4 s. C's start includes making the preview mock and the explorer.

### Process breakdown (median footprint MiB / median RSS MiB, number of processes)
**idle 60 s**
- A: 3 renderers 273 / 193 (main window 165, two more 53-55: most likely the Dynamic Island and agent dock overlay
  windows that `main-window.ts` makes at start; not confirmed per pid); **main process 226** / 111; GPU 49 / 42;
  AudioService 8; NetworkService 7; crashpad 2.
- B: renderers 293 / 181 (3); main 229 / 101; GPU 49 / 37; AudioService 8; NetworkService 7; codebot-core 4;
  provider-host 2; codebot-browser-host 2; crashpad 2.
- C: **WebKit WebContent 197** / 5; **tauri shell (with the in-process Rust core) 29** / 29; WebKit GPU 13 / 7;
  WebKit Networking 7 / 4.

**after 1 chat turn:** A: renderers 295, main 227, GPU 47. B: renderers 311, main 228, GPU 47, codebot-core 22
(+18 after its first turn), provider-host 3.

**browser panel open:** A: 4 renderers 307 (the page is one more renderer), main 246, **GPU 95** (+46, it draws the
page). B: renderers 306, main 233, **Chromium of the Rust browser host 227 MiB in 7 processes** (browser process 116, GPU 49, 3 renderers 12-18,
network and storage services; it started the installed `/Applications/Brave Browser.app`, see Findings), GPU 49, codebot-core 22, codebot-browser-host 4.

**Velm board open:** B: renderers 320 (+14), **GPU 155 (+106)**, browser host Chromium 222, main 228, codebot-core 22,
velmd 5 (debug build). V: **WebContent 267 (+70 over C)**, shell 29, WebKit GPU 24 (+11), Networking 7, velmd 5.
The same board costs about +109 MiB in Electron B and +83 MiB in Tauri V.

**after 10 min idle:** A: renderers 292, main 240, GPU 75 (it keeps the browser page textures). B: renderers 325,
main 226, browser host Chromium 210, GPU 159, codebot-core 22, velmd 5. C: WebContent 197, shell 29, GPU 12,
Networking 7 (flat: the page is suspended).

**Memory categories** (`footprint`, dirty MiB, summed over the app's processes, idle 60 s):
- A: App-Specific Tag 16 = **237** (V8 JavaScript heap), App-Specific Tag 14 = **231** (Chromium PartitionAlloc:
  DOM, strings, buffers), Untagged 20, `__DATA` 12, IOSurface 11, CG Image 10. The two tags are 82 % of the
  total; a large part is in the main process (V8 103, PartitionAlloc 80 MiB in one A smoke session). Tag
  names are inferred from Chromium's `PageTag` values (255 = V8, 253 = PartitionAlloc), not confirmed.
- C: **WebKit Malloc 182** (JavaScriptCore heap and bmalloc of the WebContent process), Malloc Small 32,
  IOSurface 9, `__DATA_DIRTY` 6, WebAssembly Memory 3.
- B with Velm: Tag 14 380, Tag 16 292, graphics (unmapped) 58, IOSurface 51 (the board's WebGPU surfaces).

### Bundle size (not packaged; macOS arm64)
| | Tauri (C) | Electron (A/B) |
|---|---|---|
| app binary | `codebot-tauri-shell` release **61.3 MB** (35 MB gzipped); it embeds the 52 MB web bundle (Velm 9.4 MB of it) and the Rust core | Electron.app 45.3.0 **253 MB** |
| app code | in the binary | `out-perf-app` 87 MB (renderer 70, main 17) |
| node_modules for production | none | about 110 MB (estimate: 223 transitive production packages; largest `effect` 23.6, `@1password/sdk-core` 13.3) |
| total, uncompressed | **about 61 MB** | **about 450 MB** (estimate, no DMG made) |
| Rust sidecars (B only, release) | - | codebot-core 37.9, codebot-main-db 6.6, codebot-browser-host 8.1, provider-host 4.1, codebot-db-host 2.4 MB |
| velmd | debug build 80 MB (no release build of velmd exists on this Mac; a release build will be much smaller) | same |
The sizes of the shipped releases were not checked (`gh release` was not allowed).

### What C could not run, and why
- **after 1 chat turn, browser panel:** the shell has no agent runtime, provider or browser channel yet
  (`SPIKE_MODE=explorer` runs the App on the preview mock). Also, in test mode (`CODEBOT_SHELL_TEST=1`, hidden
  window) WebKit suspends the page about 8 s after load: timers and fetch stop (a heartbeat test showed it;
  `-NSAppSleepDisabled YES` did not help). So no action can be driven after start. A visible window would fix the
  suspension, but the brief asked for windows out of the user's way.
- **Velm tab:** the preview mock has no Velm group, so V opens the app's Velm page (`/velm/boards.html?embed=1`) in
  an iframe made by the harness, with the same handshake as the app's Velm tab, right after start, before the
  suspension. It is the same page and board, but not the app's own tab.
- **Sessions one at a time:** the shell is single-instance (`tauri-plugin-single-instance`): a second shell gives its
  arguments to the first and exits. C and V sessions must not overlap (also true for any e2e of the shell).
- **10-min idle of C** measures a suspended page with no chat and no browser open. A and B at 10 min still hold
  the chat, the browser page (and in B the Velm board) from the steps before, so they are not the same state.

### Biggest memory users and what to do
1. **Electron main process, about 226 MiB** (Node with V8 heap and PartitionAlloc). It is the same in A and B: the
   TypeScript services still load when a Rust flag is on, the bridge only forwards to Rust. Tauri removes it: the
   shell with the whole Rust core is 29 MiB. Suggestion: move to the Tauri shell; until then, B does not save
   memory. In Electron, load the TypeScript service modules lazily when their Rust flag is on (today they load
   anyway).
2. **Renderer JavaScript heap, 165 MiB in the main window, 273-325 MiB for all renderers.** WebKit holds the same
   App in 197 MiB. Suggestions: make the two overlay windows (island, agent dock, 53-55 MiB each) only when they are
   first shown, or share one renderer; look at the main window's V8 heap with a heap snapshot (237 MiB Tag 16 over
   all renderers is large for 553 DOM nodes).
3. **The Rust browser host's headless Chromium, about 225 MiB (7 processes)** in B, more than the Electron browser
   page it replaces (+46 MiB GPU, +1 renderer in A). It stays alive after the panel is used (210 MiB after 10 min).
   Suggestions: start it only when the browser panel opens (today `codebot-browser-host` starts with the app; the
   Chromium starts with the first page), close it after some minutes with no browser use, and use one renderer
   process (`--renderer-process-limit=1`, no extra utility processes) for a single panel. Do not use the user's
   installed Brave (see Findings).
4. **Velm GPU memory: +106 MiB in the Electron GPU process** for a 12-note board, +11 MiB WebKit GPU and +70 MiB
   WebContent in Tauri. Suggestion: release the board's WebGPU surfaces when the Velm tab is hidden; check that a
   closed board frees its canvas.
5. **Small parts that are fine today:** codebot-core 4-22 MiB, provider-host 2-3, codebot-browser-host 2-4,
   velmd 5 (debug), tauri shell 29. Keep an eye on codebot-core (+18 MiB after the first turn) as more areas move.
6. **Electron GPU process keeps the browser page textures** (A: 95 MiB with the page, still 75 MiB 10 min later,
   49 MiB before). Low priority.

### Findings for the other workers
- The `CODEBOT_RUST_DB_<AREA>` flags make every Electron start wait about 60 s (same as the e2e `db-areas` FAIL).
- The Rust browser host started the user's installed **`/Applications/Brave Browser.app`** (with its own temp
  `--user-data-dir`, not the user's profile; no window was seen). It should use a bundled or a test Chromium, never the
  user's browser.
- In two smoke runs before the final run (A2, A3), a click on a link in the chat may have opened the user's system
  browser. Not confirmed; the final runs do not click links.
- The Tauri shell is single-instance and its hidden test-mode page is suspended after about 8 s; e2e of the shell
  needs one shell at a time and a driver that does its work in the first seconds (or a visible window).
- Another app on this Mac (not identified) started WebKit processes every 30-60 s during the run; one trio
  (WebContent 435 MiB, GPU 93 MiB) started inside C3's start window and was counted by mistake. I removed those 3 pids
  from C3's "idle 60 s" (raw file kept in `tauri/C-3.json`, corrected file in `combined/C-3.json`).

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
  `.Networking`; parent launchd) that appeared while that session was starting. WebKit processes that appeared at
  other times are logged and left out. Another app on this Mac started WebKit processes during the run; one trio
  fell into C3's start window and was removed by hand (see Findings). Every final session has exactly one shell
  and one of each WebKit service.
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
average 10-15, frequent cargo builds. The measurement ran with `nice -n 19` but NOT inside `~/Developer/heavy-lock.sh`:
about 40 jobs were waiting for the lock, and holding it for the 40-min run would have stopped all of them. So
cargo builds, tests and vitest of other workers ran at the same time. Startup times are therefore slow and noisy;
memory is less affected (footprint is the memory of each process, and includes compressed pages). The A/B sessions
and the C/V sessions ran at the same time (two drivers); each session reads only its own processes.
