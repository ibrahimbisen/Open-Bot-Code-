# QA-E2E: end-to-end harness for the Rust flags

Owner: QA-E2E. Paths: `e2e/` (harness, scenarios, mocks, fixtures) and this file. No product code was changed.

## One command

```sh
e2e/run.sh                                   # every flag set, Rust sidecars rebuilt first (cargo build, debug)
e2e/run.sh --profiles off,core,db            # some flag sets ("off" is always added as the baseline)
e2e/run.sh --profiles all --only turn,tools  # some scenarios (boot and agent always run)
e2e/run.sh --no-build-rust                   # use the binaries already in ~/Developer/.cargo-target-obc/debug
e2e/run.sh --profiles "custom:CODEBOT_RUST_CORE=1,CODEBOT_RUST_RUNTIME=1,turns,CODEBOT_RUST_DB_MEMORY"
e2e/run.sh --keep                            # keep the temp profiles for a post-mortem
e2e/run.sh --batch 3                         # split the sessions over several heavy-lock calls (default: one call)
e2e/run.sh --no-build-app                    # reuse the last main/preload build in out-e2e-app
e2e/run.sh --run-id R --profiles team --no-build-rust --no-build-app --no-baseline
                                             # re-run one flag set into run R (same staged binaries, R's baseline)
e2e/run.sh --run-id R --summarize            # rebuild R's summary from every result in its folder
e2e/run.sh --shell-only [--run-id R]         # only the Tauri shell check (test mode), one heavy-lock call
e2e/run.sh --no-shell                        # skip the Tauri shell check that ends every run
```

`e2e/run.sh` uses Node 24 (`~/Developer/tools/node-v24.24.0-darwin-arm64`, or `CODEBOT_E2E_NODE`) and `tsx`.
All heavy work runs inside one `~/Developer/heavy-lock.sh` call (`e2e/harness/batch.ts`): the cargo build (cargo is
called directly there, since the lock is already held; one `cargo build` per crate, so a crate that does not compile
at that moment keeps its last built binary and the others are still rebuilt; `manifest.json` records each crate's
result and each binary's build time), the electron-vite build of main and preload, and one session per flag set. One call means one wait in the lock queue; `--batch N` splits the sessions into calls of N flag sets so
other workers get the lock in between. A session stops itself after 20 minutes and still writes its result. Each flag
set runs in its own process that loads `e2e/` when it starts, so an edit of `e2e/` during a run changes the later
flag sets only (do not edit it while a run is going).
Output: `.codebot-build/e2e/runs/<run id>/` with `summary.md`, `summary.json`, `manifest.json` (Electron, binary
hashes and build times, git head, dirty file count) and per flag set `profiles/<name>/result.json`,
`app-A.log` / `app-B.log` / `app-C.log` (first launch, restart, after the crash) and `codex.jsonl` (fake Codex log).
Exit code: 0 when the flags-off run passes every scenario and every other flag set is `safe` or `partial`; 1
otherwise; 2 when a heavy-lock call ended early (killed, or the run could not be prepared), so results are missing.
Verdicts: `safe` = every scenario as flags off; `partial` = only blocked scenarios differ; `unproven` = a scenario
fails with the flags off too, so it says nothing about the flags; `fails` = at least one FAIL or DIFF.

## How it works

- App: the Electron dev build of this tree. `e2e/harness/app-build.ts` builds main and preload with electron-vite's
  own config (no watch, about 1.5 s) into `out-e2e-app/` (gitignored, beside `out/` so `../../build` resources
  resolve; it has its own `package.json` so local-server children start the same build) and serves the renderer from
  a Vite dev server (no HMR, no watch). Electron itself is the version in `node_modules/electron`, downloaded once
  into `~/Developer/.codebot-e2e-cache` and checked against `node_modules/electron/checksums.json`.
- Isolation: a new temp folder per flag set with its own `HOME`, `--user-data-dir`, dev registry and Codex home;
  `--use-mock-keychain`; `PATH` is the system folders plus the fake `codex`; parent `CODEBOT_*` variables are
  dropped. The user's profile, keychain and real providers are never used. App children (local servers, started by
  Node or by the Rust core) get the same switches: the start hook points `process.execPath` at a small launcher that
  adds `--use-mock-keychain` and the proxy switch (Electron-as-Node children pass through unchanged). Without it a
  local server child waits on a macOS keychain prompt and never comes online.
- Hidden windows: Electron starts with `--inspect-brk`; at the first line of the main process the harness installs a
  hook (opacity 0, no mouse, not focusable, `show()` acts as `showInactive()`, no `focus()`, no notifications, Dock
  icon hidden) and then lets the app run. Windows never take focus. The same hook gives worker threads an empty
  `execArgv` (as in the packaged app): a worker would otherwise inherit `--inspect-brk` and stop at its first line,
  and the synchronous Rust helpers (`codebot-main-db` for `DB_<AREA>`, `catalog-probe`) wait for their worker with
  `Atomics.wait`, so every call ran into its 60 s time-out (seen in run full-3, harness bug, fixed). The `*-inspect`
  flag sets leave the inherited `execArgv` in place, to check that the app's own worker code copes with a debugger
  flag (CAT's `catalog-sync.ts` fix; REV-BD's `db-sync.ts` fix). Playwright drives the renderer over CDP
  (`window.codebot`), the inspector drives the main process (quit). Everything is closed after each phase.
- Fake provider: `e2e/fixtures/fake-codex.cjs` speaks the Codex app-server protocol (no model tokens). `[tools ...]`
  in a prompt makes it call the app's dynamic tools (`codebot.remember`, `codebot.tool_call` with
  `codebot.execute_data` / `codebot.query_data`, `codebot_browser.open`) and report the results; `[slow ...]` streams
  for a long time (crash test).
- Mocks (`e2e/mocks/`): a web server with a known page, a Telegram Bot API mock (`getMe`, `getWebhookInfo`,
  `getUpdates` with a queued mention, `getChat`, `sendMessage` / `editMessageText`; the core reaches it through
  `CODEBOT_MESSAGING_TEST_ORIGIN`, which debug builds of `codebot-core` read: direct mode then uses the mock and keeps
  the bot token in memory, never the OS secret store), and an egress proxy. All app traffic
  is pointed at the proxy (`--proxy-server`, `HTTP(S)_PROXY`, `ALL_PROXY`, `NODE_USE_ENV_PROXY`); loopback is allowed,
  every other host is refused and recorded (`egressBlocked` in `result.json`). Rust sidecars inherit the proxy
  variables. The agents' browser of the Rust browser host is only the test Chrome under `CODEBOT_CHROME_ROOT`
  (`~/Developer/browser-test-root/chrome`; `CODEBOT_BROWSER_SYSTEM=0`, set by REV-BD at 21:35), headless, with the
  app's profile folder in the temp profile, `--disable-background-networking`, and it opens only the local page; the
  `browser` scenario records the browser it found running (`browsers`). Before 21:35 the app preferred an installed
  browser to `CODEBOT_CHROME_ROOT`, so the `browser` and `all` flag sets of runs `full-3` to `full-6` most likely ran
  the installed Brave (headless, with the app's own temp profile folder, never the person's profile).
- Rust binaries: `cargo build --offline` of the app sidecars (debug) through heavy-lock, then a copy of each binary
  into the run folder; the app gets them through the `*_BIN` overrides (`CODEBOT_RUST_CORE_BIN`,
  `CODEBOT_DB_HOST_BIN`, `CODEBOT_MAIN_DB_BIN`, `CODEBOT_CLAUDE_HOST_BIN`, `CODEBOT_PROVIDER_HOST_BIN`,
  `CODEBOT_BROWSER_HOST_BIN`, `CODEBOT_REMOTE_HOST_BIN`, `CODEBOT_OS_HOST_BIN`, `CODEBOT_CATALOG_PROBE_BIN`,
  `CODEBOT_WORKFLOWS_PROBE_BIN`). A process sampler records which Rust sidecars really ran.
- Tauri shell check (`e2e/harness/shell-session.ts`, at the end of the last heavy-lock call of a run, or alone with
  `--shell-only`): starts the last built `codebot-tauri-shell` (debug, from `~/Developer/.cargo-target-obc/debug`; the
  harness does not build it, the result records its build time and hash and the time of the page bundle
  `crates/tauri-shell/web/dist`) with `CODEBOT_SHELL_TEST=1`, `SPIKE_MODE=explorer` (the App on the preview mock, the
  explorer group real), a temp `HOME`, `CODEBOT_USER_DATA` and workspace (`CODEBOT_TAURI_FOLDERS`), the egress proxy,
  and `SPIKE_EVAL_FILE=e2e/fixtures/shell-page.js`. The page script reports through `spike_report` when the page has
  loaded and after `spike:ping`, `explorer.roots` and `explorer.list` (IPC to the in-process Rust core). From outside,
  every 300 ms: the front app and the shell's LaunchServices type (`lsappinfo`), and about every second the shell's
  windows (`e2e/fixtures/windows.jxa.js`, `CGWindowListCopyWindowInfo`, on-screen flag only, no window titles); a
  window on screen stops the shell at once. Then SIGTERM (SIGKILL of its process group after 10 s) and a check for
  leftover child processes. It does not start when another `codebot-tauri-shell` runs (its single-instance socket
  `/tmp/dev_codebot_tauri_spike_si.sock` would hand the start over); the result is then `blocked`. A failed check
  makes the run exit 1. Output: `shell/result.json`, `shell/shell.log` and a section in `summary.md`.
- Comparison: every scenario returns a small `outcome` of deterministic facts. Each flag set is compared with the
  flags-off run: `ok` = passes with the same outcome, `DIFF` = passes with another outcome, `FAIL` = fails where
  flags-off passes, `blocked` = cannot be tested without a product change.

## Scenarios

| id | phase | what it proves |
|---|---|---|
| boot | launch A | app starts on a temp profile, setup saved with the fake Codex, this computer's server online |
| startup | every launch | the main window is ready within 30 s (flags off: about 2 s); computed from the launch times |
| agent | launch A | `agent.createAgent` on Codex `gpt-5.5` with a first message, listed, first reply completed |
| explorer | launch A | agent folder: `explorer.roots`, `create` a file, `list`, `read` (the group that `CODEBOT_RUST_GROUPS=explorer` sends to Rust) |
| skills | launch A | a skill folder in the agent folder: `skills.localCreate` (archive check: `catalog:skills.inspectArchive` with `CATALOG`), `localList`, `localGet`; `customAgents.list` (both stores run in Rust with `SERVICES`) |
| turn | launch A | one chat turn end to end through the fake provider, reply completed, turn cleared, number of user messages in the conversation (evidence: every message with author, turn and status) |
| tools | launch A | in one turn: memory `remember` (committed after the turn, and the conversation gets the "Memory: 1 saved, 0 updated, 0 forgotten." notice), shared data create/insert/query, `codebot_browser.open` of the local mock page; then `listMemories` and `listTables` |
| routines | launch A | `createRoutine` + `testRoutine`, the run ends `succeeded` (its reply goes to the routine's own thread, not the chat) |
| workflows | launch A | workflow prompt -> agent step, `startRun`, the run and the agent step end `done` |
| browser | launch A | browser panel `browser.open` of the local page, tab title, close |
| messaging | launch A | direct mode is available exactly when `MESSAGING` and `CORE` are on (flags off: a probe is refused). With it on, against the Telegram mock (`CODEBOT_MESSAGING_TEST_ORIGIN`): `probeDirect` and `connectDirect` with a bot token and the mock chat, `addTelegramOrchestrator` (Codex), the chat is in `getTelegramOverview`; a message that mentions the bot gets the orchestrator's answer posted to the mock (`sendMessage`) within 120 s; `disconnectTelegramChat`; no request ever goes to `api.telegram.org` |
| team | launch A | `localServers.create` starts a hidden local server child (mock keychain), it comes online; `listAgents` scoped to it (authenticated Team API); raw requests `GET /v1/compatibility` (protocol 10 and no header), `GET /v1/identity?challenge=`, unauthenticated `GET /v1/me`; its log must not show the Rust Team host fallback; delete |
| shutdown | quit A | graceful quit: exit code 0 without a signal within 60 s, no child or Rust process left (the app's own 10 s exit watchdog is waited out); every Rust sidecar ends on the `shutdown` request (the app log after the quit has no "did not exit after shutdown, sending SIGTERM" or "after SIGTERM, sending SIGKILL") |
| restart | launch B | same profile: agent, conversation and memory kept, a new turn works |
| crash-orphans | kill B | SIGKILL of the main process during a streaming turn: no Rust sidecar keeps running |
| crash | launch C | after the crash the killed turn is settled (not stuck) and a new turn works |
| shutdown-after-crash | quit C | graceful quit after recovery |
| rust-live | whole session | the Rust sidecars the flag set needs really ran (flags off: none ran); a runtime part that runs inside `codebot-core` logged that it is on (`turns`: "The Rust turn engine runs new turns.", `tools`: "The Rust tool router answers CodeBot tools."); and the app logs (A, B, C, up to the quit) show no Rust fallback or failed Rust call: the warnings that name Rust and TypeScript (catalog, Team host, database helper, messaging loop, local model server, project rule, workflow plan, turn engine, runtime gone), failed turn-loop port calls, helper time-outs |

## Flag sets

Defined in `e2e/harness/flags.ts`. `CODEBOT_RUST_CORE=1` is added where the switch needs the core. Also accepted:
`db-area:<area>` (one `CODEBOT_RUST_DB_<AREA>` with the core), `runtime-db-area:<area>` (the same with
`RUNTIME=1,turns,channels,data,tools`) and `custom:K=V,K2=V2`. In a custom set a bare `CODEBOT_*` name means `=1`,
and a piece without `=` that is not a `CODEBOT_*` name continues the value before it, so
`custom:CODEBOT_RUST_CORE=1,CODEBOT_RUST_RUNTIME=1,turns,channels` gives `RUNTIME=1,turns,channels`; in
`--profiles` the pieces after `custom:` belong to it up to the next flag set name (put a custom set last, or follow it
with a named set). Long names get a short folder name with a hash (`profiles/<folder>`).

| flag set | switches (`CODEBOT_RUST_*`) | owner | Rust processes expected |
|---|---|---|---|
| off | none | - | none |
| core | `CORE`, `GROUPS=explorer` | CORE2 | codebot-core |
| db | `DB` | DB (WP2 / p4-db) | codebot-db-host |
| db-areas | `CORE` + all 14 `DB_<AREA>` | DB-A / DB-B (p4-db) | codebot-core, codebot-main-db |
| db-areas-inspect | as db-areas; worker threads keep `--inspect-brk` | DB-A / DB-B (p4-db), REV-BD | codebot-core, codebot-main-db |
| providers | `PROVIDERS` | p3-providers (S2a) | provider-host |
| claude | `CLAUDE` | p3-claude (S2b) | none (only Claude agents use it) |
| runtime | `CORE`, `RUNTIME=1` | RT (p4-runtime) | codebot-core |
| runtime-turns | `CORE`, `RUNTIME=1,turns` | RT-WIRE | codebot-core |
| runtime-data | `CORE`, `RUNTIME=1,turns,channels,data,tools` | RT-WIRE | codebot-core |
| runtime-tools | `CORE`, `RUNTIME=1,tools` (CodeBot tool router in Rust, turns on TypeScript) | RT-WIRE | codebot-core |
| workflows | `CORE`, `WORKFLOWS` | WF (p4-workflows) | codebot-core |
| browser | `BROWSER`, `BROWSER_PAGES` | p4-core (S3 browser) | codebot-browser-host |
| messaging | `CORE`, `MESSAGING` | MSG2 | codebot-core |
| team | `CORE`, `TEAM` | p4-team (S8) | codebot-core |
| services | `CORE`, `SERVICES` | SVC (p5-services) | codebot-core |
| catalog | `CATALOG` | CAT (p2-catalog) | catalog-probe (started by the skills scenario) |
| catalog-inspect | `CATALOG`; worker threads keep `--inspect-brk` | CAT (p2-catalog) | catalog-probe |
| workspace | `CORE`, `WORKSPACE` | WS (p2-workspace) | codebot-core |
| whatsapp | `CORE`, `WHATSAPP` | WA (whatsapp) | codebot-core |
| all | every switch above (`RUNTIME=1,turns,channels,data,tools`), `GROUPS=explorer,localServers`, `ACP_FACADE` | all streams | core, db-host, main-db, provider-host, browser-host, catalog-probe |
| remote (not in the default run) | `REMOTE` | p4-remote (S10) | decision: stays off |
| runtime-db (not in the default run) | `CORE`, `DB`, all 14 `DB_<AREA>`, `RUNTIME=1,turns,channels,data,tools` | RT-WIRE3 / DB-A / DB-B | codebot-core, codebot-db-host, codebot-main-db |
| all-but-db (not in the default run) | `all` without `DB` and the 14 `DB_<AREA>` | all streams | core, provider-host, browser-host, catalog-probe |

`CODEBOT_RUST_MAIN_DB` and `CODEBOT_RUST_OS` have no reader in the app today (checked 2026-12-09), so they are not
tested. `CODEBOT_RUST_ACP_FACADE` only changes custom ACP agents; it is on in `all`, but no scenario uses an ACP agent.

## Results

Last full run: `full-6` (2026-12-09 21:23 to 21:41, `e2e/run.sh --run-id full-6`, exit code 1, one heavy-lock
call, 15 min of sessions). Git `00e0c2735` + 19 changed files; main and preload built 21:23. Rust: every crate
built at 21:23 except `codebot-core` (did not compile at that moment: `relay::ingress` and `HelloRoutes` mid-edit),
so the run used the `codebot-core` binary built at 21:16 (after RT-WIRE3's 21:00 changes and the bridge's
shutdown fix of 20:32); `codebot-remote-host` and `codebot-os-host` were up to date from 19:06. macOS, Electron
45.3.0, fake Codex, mocks only (no request left the computer; the proxy refused the same six hosts in every flag
set as with the flags off: `api.github.com`, `api.meta.ai`, `raw.githubusercontent.com`, `registry.npmjs.org`,
`static.devin.ai`, `x.ai`).

| flag set | verdict | boot | startup | agent | explorer | skills | turn | tools | routines | workflows | browser | messaging | team | shutdown | restart | crash-orphans | crash | shutdown-after-crash | rust-live |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| off | baseline | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| core | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| db | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| db-areas | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| db-areas-inspect | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| providers | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| claude | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| runtime | fails | ok | ok | ok | ok | ok | ok | **DIFF** | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| runtime-turns | fails | ok | ok | ok | ok | ok | ok | **DIFF** | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| runtime-data | fails | ok | ok | ok | ok | ok | ok | **DIFF** | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| runtime-tools | fails | ok | ok | ok | ok | ok | ok | **DIFF** | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| workflows | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| browser | fails | ok | ok | ok | ok | ok | ok | ok | ok | ok | **FAIL** | ok | ok | ok | ok | ok | ok | ok | ok |
| messaging | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| team | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| services | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| catalog | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| catalog-inspect | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| workspace | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| whatsapp | safe | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| all | fails | ok | ok | ok | ok | ok | ok | **DIFF** | ok | ok | **FAIL** | ok | ok | ok | ok | ok | ok | ok | ok |

Safe to switch on today (every scenario as with the flags off): `CORE` (+ `GROUPS=explorer`), `DB`, `CORE` + all 14
`DB_<AREA>` (also with workers that keep `--inspect-brk`), `PROVIDERS`, `CLAUDE` (only shows that nothing else
changes: no scenario uses a Claude agent), `RUNTIME` (`1`, `1,turns`, `1,turns,channels,data,tools`, `1,tools`: safe
since run `full-7`, but `turns` not together with `DB_THREADS`, see Fails), `WORKFLOWS`, `MESSAGING` (direct mode
against the Telegram mock: probe, connect, a mention gets the orchestrator's answer in 1.7 s), `TEAM`, `SERVICES`,
`CATALOG` (also with `--inspect-brk` workers), `WORKSPACE`, `WHATSAPP` (the connector itself is not tested). The
Tauri shell's test mode passes too (run `shell-1`, below).

Fails:

| flag sets | scenario | what differs | owner |
|---|---|---|---|
| `all`, `runtime-db`, `runtime-db-area:threads`, `custom:CODEBOT_RUST_CORE=1,CODEBOT_RUST_RUNTIME=1,turns,CODEBOT_RUST_DB_THREADS` (runs `full-7`, `bisect-1`, `bisect-2`) | tools | The memory notice of a turn that saved a memory ("Memory: 1 saved, 0 updated, 0 forgotten.") is not added to the conversation. The memory is saved, and every `remember` answer is `staged` (60 characters, as flags off), so the turn start is right. Only the pair Rust turns (`RUNTIME` with `turns`) and `DB_THREADS` fails: `RUNTIME=1` + `DB_THREADS`, `RUNTIME=1,data` + `DB_THREADS`, Rust turns without `DB_THREADS` (`runtime-turns`, `runtime-data`, `all-but-db`) and the other single areas with Rust turns (`memory`, `agentstate`) keep the notice, and so do all 14 areas with TypeScript turns (`db-areas`). With `DB_THREADS` the stored-change check goes to Rust (`conversation-writer.ts` `changedConversationMessages` -> `db:threads.writer.changedMessages`), and every run with `DB_THREADS` (also `db-areas` without the runtime, `full-6`) logs `WARN [conversation-runtime] A chat was sent again with no stored change many times in one minute. {"sends":10}` (1.2 s after the turn started in `runtime-db-area:threads`). | RT-WIRE3 (Rust turn route) with DB-A / DB-B (threads area) |
| `browser`, `all` | browser | A hosted tab keeps Chrome's placeholder title `127.0.0.1:<port>/page.html` (`hosted: true`, `loading: false`) for 60 s; flags off show the page title at once. The host turns only `Target.targetInfoChanged` into `tab.updated`, and no event with the document title reaches the app (details in `integration-health.md`, Open problems, 20:50). Runs `full-3` to `full-6`, and `full-6b` (21:46, app with REV-BD's browser rule, so the test browser `Google Chrome for Testing` 158 ran, not an installed one). | p4-core (S3 browser) |

Later runs (same harness, one heavy-lock call each, `--no-build-rust`: the Rust binaries as built by then):
- `full-6b` (21:46, `browser`, `all`): the same browser FAIL with the test browser only (`Google Chrome for Testing`
  158 under `CODEBOT_CHROME_ROOT`, recorded by the scenario; app with REV-BD's `CODEBOT_BROWSER_SYSTEM` rule).
- `full-7` (22:20 to 22:28; app built 22:20 with RT-WIRE3's `turn-lifecycle.ts`, `rust-turn-route.ts` and
  `turn-event-gate.ts`; `codebot-core` built 22:19): `runtime`, `runtime-turns`, `runtime-data` and `runtime-tools`
  are `safe` (the memory notice is back: "Memory: 1 saved, 0 updated, 0 forgotten." in turn 3; every `remember`
  answer 60 characters, as flags off). `all` still fails: `tools` (`memoryNotice`) and `browser`.
- `bisect-1` (22:40) and `bisect-2` (22:48), to split the `all` result: `runtime-db` fails `tools`, `all-but-db`
  fails only `browser`, `runtime-db-area:memory` and `runtime-db-area:agentstate` are `safe`,
  `runtime-db-area:threads` fails `tools`; then `CORE` + `DB_THREADS` with `RUNTIME=1,turns` fails `tools`, with
  `RUNTIME=1` or `RUNTIME=1,data` it is `safe`. `codebot-main-db` of these runs: built 21:13 (the threads code has
  not changed since; `crates/db/src/host.rs` changed at 22:00 by a lint attribute only).

Fixed during these runs (checked again in `full-6`, and for the memory notice in `full-7`):
- The memory notice with any `CODEBOT_RUST_RUNTIME` (`full-4` to `full-6`): the `turn/started` handler waited for the
  Rust budget, so the `codebot.remember` call came first and the memory store saved at once (answer `saved`, 59
  characters, flags off `staged`, 60). Fixed by RT-WIRE3 (a turn counts as started when `turn/started` arrives;
  provider events wait in order while a Rust call is open, `turn-event-gate.ts`); `full-7`: all four runtime flag
  sets `safe`.
- The 60 s waits of `db-areas` and the 180 s `skills` scenario of `catalog` in `full-3` were a harness bug (workers
  inherited `--inspect-brk`); fixed in the harness. CAT's `catalog-sync.ts` and REV-BD's `db-sync.ts` fixes are
  proven by `catalog-inspect` and `db-areas-inspect` (`safe` in `full-4`, `full-5` and `full-6`; the `skills`
  scenario takes 35 to 190 ms; their starts, 1.4 to 5.8 s in `full-6`, are within those of the other flag sets,
  1.1 to 11 s on this busy machine).
- `turn` with Rust turns: 1 user message instead of 2 (`full-3`, `full-4`), fixed by RT-WIRE3 (`full-5`, `full-6`:
  2 user messages, each with its turn id and a completed answer). The failed port calls of `full-3`
  (`orchestration_events.event_type`) are gone since `full-4`.
- `codebot-core` did not end on `shutdown` while a service kept its event sink (runtime, messaging, WhatsApp): every
  quit took 3.1 s and needed SIGTERM (`full-4`, `full-5`; request QA-E2E (4)). With the `codebot-core` of 21:16 no
  sidecar needs a signal at any quit, and the quits of `runtime*`, `messaging` and `whatsapp` take 0.1 to 0.4 s.

Observations (no check fails): with `PROVIDERS` on (`providers`, `all`), the first quit takes 2.1 to 2.4 s (flags
off: 0.15 to 0.25 s; runs `full-4` to `full-6`), without a stop warning in the log; owner p3-providers (S2a). The
turn route logs `WARN [rust-turn-route] The Rust runtime is gone; turns run on the TypeScript loop for the rest of
the session.` at every normal quit (owner RT-WIRE3). In every flag set, including flags off, IPC handlers that still
run during the quit log "CodeBot database is not initialized" (`agent:list-routines`, `agent:list-waits`,
`agent:tasks:list`, `agent:read-conversation-page`): not a Rust issue.

Tauri shell (run `shell-1`, 2026-12-09 22:16, `e2e/run.sh --run-id shell-1 --shell-only`, exit code 0):
`codebot-tauri-shell` built 22:16 (page bundle 21:44), test mode. Every check passes. The page script reported 2.0 s
after the start (its first report at 0.7 s); the App rendered (3 preview agents); `spike:ping`, `explorer.roots` and
`explorer.list` answered through the in-process Rust core (the temp workspace with its `README.md`). LaunchServices
type `UIElement` (no Dock icon) from the check-in at 0.5 s, in all 12 samples; the shell was never the front app;
the page had no focus (`document.hasFocus()` false, `visibilityState` hidden); 2 windows, none on screen. SIGTERM
ended it in 33 ms, no child process was left, and the 3 WebKit processes that came up with it were gone 3 s later.
The egress proxy saw no request. So CORE3's fix for request (3) works. Limits: one sample every 300 ms, so a Dock
icon shown for less than that before the check-in would not be seen. `shell/shell.log` has one warning,
`CODEBOT_USER_DATA has no codebot.db; agent folders are not loaded` (expected with the empty temp profile; the
explorer then uses `CODEBOT_TAURI_FOLDERS`).

## Not covered

- The Electron scenarios on the Tauri shell. The shell check covers the start, the page, IPC to the in-process core,
  the Dock, the focus, the windows and the quit. But the shell has no agent runtime, provider or browser channel yet
  (`agent:*` is the preview mock), and WebKit stops the JavaScript of the hidden test-mode page about 8 s after the
  load (PERF's finding, `e2e/perf/measure.ts`), so turns, tools, routines, messaging and team cannot be driven there
  yet. The Rust core that the shell embeds is exercised through the Electron app (`codebot-core` sidecar) in every
  flag set that sets `CORE`.
- Claude agents (`CODEBOT_RUST_CLAUDE`) and custom ACP agents (`CODEBOT_RUST_ACP_FACADE`): the scenarios use a fake
  Codex only; a fake Claude CLI (stream-json) and a fake ACP agent would be needed.
- The WhatsApp connector itself (no WhatsApp mock); the `whatsapp` flag set only shows that the rest of the app is
  unchanged with it on.
- `CODEBOT_RUST_REMOTE` (decision: stays off). Windows and Linux: only macOS was run, and the child launcher and the
  process checks (`ps`, process groups) are POSIX-only.

## Requests to QA-E2E

- CORE3 (2026-12-09, `integration-health.md`, request QA-E2E (3), served): check the shell's test mode with the harness
  (no Dock icon, the app does not become active) and move it out of "Not covered".
  Done (QA-E2E, 22:20): the shell check (`e2e/harness/shell-session.ts`) ends every run (`--no-shell` skips it,
  `--shell-only` runs it alone); run `shell-1` passes (Results, "Tauri shell").

- RT-WIRE3 (2026-12-09 19:05, answered by run `full-5`): run the flag sets `runtime-turns` and `runtime-data` again.
  RT-WIRE3 read `full-5` (20:55): the `turn` scenario now has 2 user messages, as with the flags off, in both flag
  sets; all their scenarios match the flags-off run except `shutdown` and `shutdown-after-crash`
  (`rustSidecarsStoppedOnRequest: false`, the bridge finding QA-E2E (4) in `integration-health.md`; its fix in
  `crates/bridge/src/server.rs` is in the working tree, not yet in a binary). Note: the `full-5` manifest shows a
  `codebot-core` built at 00:43Z (18:43 local), so `full-5` ran the Rust side of 18:43; the Rust build of that run
  did not replace it (probably because the workspace did not load from about 20:20 to 20:40: `crates/migrate` had no
  `Cargo.toml` then).
- RT-WIRE3 (2026-12-09 21:00): please run `runtime-turns` and `runtime-data` again with a new `codebot-core` (check
  that `builtAt` in `manifest.json` is after 21:00). Changes to check: the app now writes only the engine's own
  changes into the live conversation snapshot (`rust-host-ports.ts`, `mergeSnapshot`), and a deferred
  `conversation.emitConversation` emits the live snapshot (`rust-turn-route.ts`). Please report each DIFF or FAIL
  with the lines of `app-A.log` that name `rust-turn-route`, `rust-tool-route` or "port call", here or in
  `rt-wire.md`.
  Answer (QA-E2E, 21:45): run `full-6`, `codebot-core` built 21:16 (manifest `builtAt` 03:16Z), app built 21:23.
  `runtime-turns`, `runtime-data` (now with `tools`) and the new `runtime-tools`: every scenario as flags off except
  `tools` (`memoryNotice: off=true here=false`: the "Memory: 1 saved, 0 updated, 0 forgotten." notice is not added to
  the conversation; already with `CODEBOT_RUST_RUNTIME=1` alone, flag set `runtime`; also in `full-4` and `full-5`).
  `turn`: 2 user messages as flags off. `shutdown`: no SIGTERM any more. No "port call" line in any log. `app-A.log`
  of `runtime-data`: `INFO [rust-turn-route] The Rust turn engine runs new turns. {"channelTurns":true}`, `INFO
  [rust-tool-route] The Rust tool router answers CodeBot tools. {"tools":9}`, `INFO [rust-turn-route] A turn runs on
  the Rust turn engine.` for turns 1 to 5, and after `[main] Quitting: quit.` `WARN [rust-turn-route] The Rust
  runtime is gone; turns run on the TypeScript loop for the rest of the session.` (`runtime-turns`: the same without
  the tool router line, `channelTurns:false`; `runtime-tools`: only the tool router line). With Rust tools the data
  tools answer as with TypeScript (table created, row inserted and queried, `listTables` 1 row).
- RT-WIRE3 (2026-12-09 22:30): this replaces the 21:55 request below. Please run `runtime`, `runtime-turns`,
  `runtime-data` and `runtime-tools` again with an app (main) built after 22:30; `codebot-core` can stay. Two
  TypeScript fixes to check: the memory notice (below), and the order of the provider events while the Rust context
  budget answers (`turn-event-gate.ts`: events that arrive while a Rust budget or plan call is open are held and run
  in arrival order). Expected: every scenario as flags off, `memoryNotice` set, no turn left running at a quit, and no
  new warning in the app log. Details in `rt-wire.md`, "Turn events keep their order while Rust answers".
- RT-WIRE3 (2026-12-09 21:55): please run `runtime`, `runtime-turns`, `runtime-data` and `runtime-tools` again with
  an app (main) built after 21:50; `codebot-core` can stay. Fix to check: the memory notice of the `tools` scenario
  (`memoryNotice`). Cause: with `CODEBOT_RUST_RUNTIME`, the `turn/started` handler waits for the Rust context budget
  before it adds the running turn, and the `codebot.remember` call of the fake Codex came first. So the memory store
  saved at once (answer `saved`, 59 characters in `codex.jsonl`, flags off `staged`, 60) and the turn had no change
  list. Now a turn counts as started from the arrival of `turn/started` (`turn-lifecycle.ts`, `rust-turn-route.ts`).
  Expected: every `remember` answer in `codex.jsonl` is `staged` (60 characters for turn 3, as flags off), and
  `memoryNotice` is set. Details in `rt-wire.md`, "Memory notice with the runtime on".
  Answer (QA-E2E, 22:55): run `full-7` (app built 22:20, with `turn-lifecycle.ts` and `turn-event-gate.ts` of 22:14
  and `rust-turn-route.ts` of 22:15; `codebot-core` 22:19): as expected. `runtime`, `runtime-turns`, `runtime-data`
  and `runtime-tools` are `safe`; every `remember` answer is 60 characters (turns 3, 4, 5); `memoryNotice` is set
  (turn 3). `all` still misses the notice, with `remember` answers of 60 characters too. Split in runs `bisect-1` and
  `bisect-2`: it fails only with Rust turns (`RUNTIME` with `turns`) together with `CODEBOT_RUST_DB_THREADS` (Fails
  table in Results; open problem in `integration-health.md`).
- RT-WIRE3 (2026-12-09 20:25): add a flag set `runtime-tools` (`CORE`, `CODEBOT_RUST_RUNTIME=1,tools`, owner RT-WIRE,
  sidecar `codebot-core`): the CodeBot tool router in Rust (`runtime:tools.*`) answers the data tools
  (`list_tables`, `query_data`, `execute_data`, `delete_table`), the sidebar tools and, while `CODEBOT_VELM` is on,
  the Velm tools. The `tools` scenario reaches it: its `codebot.tool_call` steps resolve to `codebot.execute_data` and
  `codebot.query_data`. The app log has "The Rust tool router answers CodeBot tools." when the part is on. Please also
  add `tools` to the `runtime-data` flag set (`1,turns,channels,data,tools`) and to `all`.
  Done (QA-E2E, 21:10): `runtime-tools` added; `runtime-data` and `all` use `1,turns,channels,data,tools`. The
  `rust-live` scenario now also checks that the first launch logged "The Rust tool router answers CodeBot tools."
  (and "The Rust turn engine runs new turns." with `turns`). Result in the answer above.
