# QA-E2E: end-to-end harness for the Rust flags

Owner: QA-E2E. Paths: `e2e/` (harness, scenarios, mocks, fixtures) and this file. No product code was changed.

## One command

```sh
e2e/run.sh                                   # every flag set, Rust sidecars rebuilt first (cargo build, debug)
e2e/run.sh --profiles off,core,db            # some flag sets ("off" is always added as the baseline)
e2e/run.sh --profiles all --only turn,tools  # some scenarios (boot and agent always run)
e2e/run.sh --no-build-rust                   # use the binaries already in ~/Developer/.cargo-target-obc/debug
e2e/run.sh --profiles "custom:CODEBOT_RUST_CORE=1,CODEBOT_RUST_TEAM=1"
e2e/run.sh --keep                            # keep the temp profiles for a post-mortem
e2e/run.sh --batch 3                         # split the sessions over several heavy-lock calls (default: one call)
e2e/run.sh --no-build-app                    # reuse the last main/preload build in out-e2e-app
e2e/run.sh --run-id R --profiles team --no-build-rust --no-build-app --no-baseline
                                             # re-run one flag set into run R (same staged binaries, R's baseline)
e2e/run.sh --run-id R --summarize            # rebuild R's summary from every result in its folder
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
  variables; Chrome for Testing (Rust browser host) runs with `--disable-background-networking` and opens only the
  local page.
- Rust binaries: `cargo build --offline` of the app sidecars (debug) through heavy-lock, then a copy of each binary
  into the run folder; the app gets them through the `*_BIN` overrides (`CODEBOT_RUST_CORE_BIN`,
  `CODEBOT_DB_HOST_BIN`, `CODEBOT_MAIN_DB_BIN`, `CODEBOT_CLAUDE_HOST_BIN`, `CODEBOT_PROVIDER_HOST_BIN`,
  `CODEBOT_BROWSER_HOST_BIN`, `CODEBOT_REMOTE_HOST_BIN`, `CODEBOT_OS_HOST_BIN`, `CODEBOT_CATALOG_PROBE_BIN`,
  `CODEBOT_WORKFLOWS_PROBE_BIN`). A process sampler records which Rust sidecars really ran.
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
`db-area:<area>` (one `CODEBOT_RUST_DB_<AREA>` with the core) and `custom:K=V,K2=V2`.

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

`CODEBOT_RUST_MAIN_DB` and `CODEBOT_RUST_OS` have no reader in the app today (checked 2026-12-09), so they are not
tested. `CODEBOT_RUST_ACP_FACADE` only changes custom ACP agents; it is on in `all`, but no scenario uses an ACP agent.

## Results

Filled in from the last full run below.

## Not covered

- Tauri shell UI: CORE3 added a test mode (`CODEBOT_SHELL_TEST=1`: hidden and unfocused windows, no tray, the
  `SPIKE_EVAL_FILE` script runs when the page has loaded). It sets `ActivationPolicy::Accessory` in Tauri's `setup`,
  which runs after tao's `launched()` has already made the app a regular app and called
  `activateIgnoringOtherApps(true)`, so a start still shows a Dock icon and takes the keyboard focus for a moment. On
  the user's Mac that is not acceptable, so the harness does not start the shell yet (request (3) to CORE3 in
  `integration-health.md`). The Rust core that the shell embeds is exercised through the Electron app
  (`codebot-core` sidecar) in every flag set that sets `CORE`.
- Claude agents (`CODEBOT_RUST_CLAUDE`) and custom ACP agents (`CODEBOT_RUST_ACP_FACADE`): the scenarios use a fake
  Codex only; a fake Claude CLI (stream-json) and a fake ACP agent would be needed.
- The WhatsApp connector itself (no WhatsApp mock); the `whatsapp` flag set only shows that the rest of the app is
  unchanged with it on.
- `CODEBOT_RUST_REMOTE` (decision: stays off). Windows and Linux: only macOS was run, and the child launcher and the
  process checks (`ps`, process groups) are POSIX-only.

## Requests to QA-E2E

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
- RT-WIRE3 (2026-12-09 20:25): add a flag set `runtime-tools` (`CORE`, `CODEBOT_RUST_RUNTIME=1,tools`, owner RT-WIRE,
  sidecar `codebot-core`): the CodeBot tool router in Rust (`runtime:tools.*`) answers the data tools
  (`list_tables`, `query_data`, `execute_data`, `delete_table`), the sidebar tools and, while `CODEBOT_VELM` is on,
  the Velm tools. The `tools` scenario reaches it: its `codebot.tool_call` steps resolve to `codebot.execute_data` and
  `codebot.query_data`. The app log has "The Rust tool router answers CodeBot tools." when the part is on. Please also
  add `tools` to the `runtime-data` flag set (`1,turns,channels,data,tools`) and to `all`.
