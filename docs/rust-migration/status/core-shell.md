# core-shell status: core, Tauri shell, OS cross-platform, packaging

Owner stream CORE-SHELL (wave 2: CORE2). Paths: `crates/core`, `crates/tauri-shell`, `crates/os`, `scripts/stage-rust-binaries.ts`,
`electron-builder.yml`, `.github/workflows/rust*.yml` (never `release.yml`), `src/main/rust-bridge/services.ts`, `Cargo.lock`.
Everything here is off by default. Nothing changes the shipped Electron app.

## Wave 2 (CORE2, 2026-12-09)

### Core registrations
- `messaging:*` (`src/messaging_endpoints.rs`): the 18 pure methods of `codebot_messaging::dispatch::METHODS` on a
  blocking thread, and the 12 direct-mode host methods of `codebot_messaging::host::METHODS` (`messaging:direct.*`,
  `messaging:conn.*`) on one `MessagingHost` (tokens in `KeyringVault`, history in `codebot.db` of `CODEBOT_USER_DATA`
  through `LazyHistory`, which opens its own connection on the first history call and retries a failed open after
  30 s; no variable means no history). The host's `messaging:conn` events go to the last caller (like `os:launcher`).
  `MessagingError.data` becomes the RPC error `data` (`ADAPTER_FAILED` platform error, `DIRECT_FAILED` token code).
  `Services::shutdown` stops the routine timer, the messaging connections and the workspace; the sidecar and the shell
  both call it. Core depends on `codebot-messaging` with features `db` and `keyring`. Tests: `tests/registry.rs` (every
  name registered and hidden from the renderer) and `tests/messaging_wire.rs` (real line protocol: pure methods, a
  `DIRECT_FAILED` error with `data.code`, `UNKNOWN_HANDLE`, an event forwarded to the client).
- `workflows:projectService.*` (stat/realpath on disk) now run on a blocking thread; the cron and webhook helpers stay inline.
- `os:machine.metrics` and `os:machine.load` (`{ dataPath }`): new `crates/os/src/machine.rs`, a port of
  `MachineMetricsSampler` + `machineLoadReading` (disk via `statfs` / Windows `GetDiskFreeSpaceExW`, memory via `vm_stat`,
  `/proc/meminfo` + cgroup v2 limit, or sysinfo on Windows; CPU share since the last reading, first reading waits 1 s,
  cgroup v2 quota on Linux; GPU via `ioreg` / `nvidia-smi`, a missing command is remembered). One sampler per data folder
  in the os host. Unit tests on recorded texts (vm_stat, meminfo, cgroup files, ioreg, nvidia-smi, ISO time) plus a real
  reading of this Mac. Deliberate difference: the machine CPU share comes from `sysinfo`, not Node's `os.cpus()` ticks.
- Requests: other streams post them in the request section of `integration-health.md`; CORE2 serves them with tests
  and moves them to "Served". Served so far: MSG2 (both messaging registrations). WA, RT-WIRE, WF2, RT-A2, VC, VD,
  VE, CAT and SVC had posted none at the time of writing.

### Renderer allow-list (security change)
- `domain_endpoints::renderer_may_call` is now an explicit allow-list (`RENDERER_METHODS`: the 15 `explorer:*` request
  channels), not a prefix deny-list. Before, every `workspace:*` method (`local-server.start` runs a command,
  `port.open`) was reachable from the renderer through `ipc_invoke`, and `messaging:*` would have been too.
  `MAIN_ONLY_PREFIXES` gained `messaging:` and `workspace:`. A test reads `ipc-endpoints.ts` and checks that every allowed
  name is an app request channel (`contract_request_channels`, a text reader that also handles calls broken over lines
  and `untypedRequest`).
- Why db/runtime/os/catalog/workflows/services/team/messaging are not opened to the renderer: their core methods are
  internal helpers (`workflows:cron.next`, `db:memory.search`, `os:secrets.keyring.get`, ...), not app channels. Some app
  channels even share the prefix with different meaning (`workflows:list` is an app channel, no core method has that
  name). The renderer reaches these crates only through app channels that the shell routes (below).

### Shell routes (`crates/tauri-shell/src/routes.rs`)
App channels answered by composing internal core methods, ported from the Electron handlers:
- `notifications:get-preference`, `:set-preference` (same file `codebot-notification-preference-v1.json`, same bytes,
  `prefs.rs` with the atomic write of `writeJsonFileAtomically`; macOS first-save welcome notification), `:test`
  (`os:notify.isSupported` + `os:notify.show`), `:open-settings` (`os:notify.settingsUrl` + the opener). English texts
  checked against the i18n catalog by a test.
- `storage:get-machine-metrics`, `:get-machine-load` (scope checked like `agentScope`; another server answers `null`,
  as Electron does for a server without the capability; the shell has no remote servers yet).
- App data folder: `CODEBOT_USER_DATA` when set (a copy or test profile), else the shell's app data folder.
- Tests: contract check (each route is an app request channel and not a core name), texts, preference round trip, macOS
  welcome once, settings URLs per platform, unsupported notifications, a real machine reading through the in-process core.

### Preload shim
- `web/src/electron-shim.ts`: a failed `invoke` now rejects like Electron (`Error("Error invoking remote method '<ch>':
  Error: <msg>")`), so `normalizeMessage` and code reading `error.message` behave the same; the Tauri global is typed,
  event payloads are checked; biome clean. New `electron-shim.dom.test.ts` (invoke arguments, rejection shape, event
  delivery and removal). Window drag, drop paths, tray and deep links were already done and tested (see below).

### Not done (and why)
- Other app groups (custom agents, local model servers, skills, workflows, events, messaging overviews, team host admin,
  memory) need the stateful TypeScript services behind them (agent service, monitors, run stores, remote servers). They
  stay unanswered in the shell ("channel not implemented"), never guessed.
- Island/dock/PiP windows, clipboard plugin, strict CSP: not started.
- `src/main/rust-bridge/os.ts` (not CORE2's file) has no wrapper for `os:machine.*`; the Electron app keeps its TS sampler.

## Done (wave 1)

### Core registrations (task 1), `crates/core`
- `workflows:*`, `services:*` and `team:*` pure methods were already registered (each crate's `dispatch::METHODS` is looped
  over). Added at TEAM+WF's request:
  - `team:host.*` and `team:store.*` (`codebot_team::service::METHODS`, 33 names): one `TeamService` per registry, every call in
    `spawn_blocking` (scrypt). `register_team_service` in `domain_endpoints.rs`; test `tests/team_wire.rs` opens a team file
    in a temp folder, configures it and closes it over the line protocol. Needs the staged `crates/team/src/service.rs`.
  - Routine scheduler (`src/routine_scheduler.rs`, `workflows:scheduler.*`, 9 names): `DbRoutineBackend` implements
    `codebot_workflows::scheduler::RoutineBackend` over `codebot_db::routines::RoutineStore` through the shared `MainDb`
    (`register_db` now returns it; `Services.routines` holds the scheduler). `HostHooks` implements `SchedulerHooks`: the agent
    side (paused agents, usage limit, live runs, the mailbox) is still TypeScript, so the host PUSHES it
    (`workflows:scheduler.state {excludedAgents, usageLimitedAgents, liveRuns:[{agentId,routineId}]}`) and the hooks send
    events back: `workflows:scheduler.enqueue {run}` (host queues the run, then answers `workflows:scheduler.enqueued
    {runId, error?}`; no answer in 30 s is a failed delivery), `.changed {agentId}`, `.error {code,error,agentId}`.
    `workflows:scheduler.start` (needs `db:init` first) starts `RoutineTimer`; `.arm` after routine writes; `.suspend`, `.resume`,
    `.hold`, `.release`, `.stop`. Idle until the host calls `start`, so nothing runs by default. The core sidecar stops it on
    shutdown. Test `tests/routine_scheduler_wire.rs`: a real database file with a due `once` routine, the real timer, the host
    plays the mailbox over the protocol.
  - Not done: the TypeScript caller (a `workflows.ts` or routine-service change that calls `start`/`arm`/`state` and answers
    `enqueue`) belongs to the TS owners; channel routines (`kind: "channel"`) are supported by `DbRoutineBackend` but not started
    (one timer source: agents); `crates/runtime` has its own heavier `RoutinePorts` port that nothing implements yet.
- `src/main/rust-bridge/services.ts` now takes the shared core connection: `servicesApi(client: Pick<RustBridgeClient,"request">)`
  with typed wrappers (host scan targets, GPU status, Bitwarden address, GitHub app config, skill install state, local skill
  library, agent command form). The old probe client and its binary resolver are gone. Flag helper `rustServicesEnabled` kept.
  `services-client.test.ts` covers the flag, the request names (recording client) and a real `codebot-core` round trip.

### Shell sweep (task 2), `crates/tauri-shell`
- `src/native.rs`: channels the shell answers before the core. `app:open-url` (http and https only, same rule as
  `openHttpLink`, length limit 8192, system browser via tauri-plugin-opener), `update:*` (10 channels), `shell:dialog.open|save|message`.
  A test reads `packages/contracts/src/ipc-endpoints.ts` to prove every `app:` and `update:` name is a real channel.
- `src/dialogs.rs`: Electron option names and result shapes on top of tauri-plugin-dialog. Pure parse/shape functions with tests.
  Limits: at most 3 message-box buttons; `detail` is appended to the text; `checkboxLabel`, `icon`, `noLink` are ignored.
- `src/update.rs`: updater state machine over a `Backend` trait (tested with a fake backend), preference file
  (`update-preference.json` in app data), `feed_endpoint` (https folder + `tauri-latest.json`). The real backend uses
  tauri-plugin-updater and exists only with cargo feature `updater`; it starts only with `CODEBOT_TAURI_UPDATER=1`,
  `CODEBOT_UPDATE_URL` (https folder) and `CODEBOT_UPDATER_PUBKEY` (minisign public key). Without those the updater reports
  "unsupported" and does nothing.
- `main.rs`: plugins dialog and opener always; `ipc_invoke` asks `native::handles` before the core.
- Renderer side (`web/src`): window drag and drop-paths already existed; DOM tests added (`window-drag.dom.test.ts`,
  `drop-paths.dom.test.ts`).
- Tray, deep link and windows were done earlier (p3-tauri).

### Packaging (task 3)
- `scripts/stage-rust-binaries.ts` stages every host the adapters look up in `<resources>/bin`: codebot-core, claude-host,
  provider-host, codebot-remote-host, codebot-db-host, codebot-main-db, codebot-os-host, codebot-browser-host, workflows-probe.
  Flags `--profile --target-dir --target --build --require`. A drift test fails when an adapter looks for a binary that is not
  staged. Team has no separate host: `team:*` is served by `codebot-core`.
- `scripts/sign-rust-binaries.ts`: macOS codesign of the staged binaries (hardened runtime, entitlements, `--adhoc`, `--verify`,
  `--require-identity`). Identity from `--identity`, `CODEBOT_RUST_SIGN_IDENTITY` or `CSC_NAME`. No-op off macOS. electron-builder
  still does the real signing and notarization of the app; this script is for staging checks and for the Tauri path.
- `crates/tauri-shell/tauri.release.conf.json`, `entitlements.plist`, `Info.plist`: release bundle config (hardened runtime,
  entitlements, updater block, deep link scheme). The bundle identifier is unchanged (open decision D6).
- `.github/workflows/rust.yml`: test on macOS, Windows and Linux; Windows cross-check; Linux Secret Service feature check;
  stage job. `.github/workflows/rust-shell-package.yml`: manual installer build per OS (dmg, nsis, AppImage and deb), optional
  macOS signing with release.yml's secrets.

### OS cross-platform (task 4), `crates/os`
- Windows: `windows.rs` with raw `extern "system"` FFI (no new dependency): `dpapi_unprotect`, `dpapi_protect`,
  `credential_read`. `secrets.rs` parses Chromium `Local State` (`os_crypt.encrypted_key`, base64 `DPAPI` + blob), derives the
  AES-GCM master key and reads Claude credentials from Credential Manager. Host scheme `windows-local-state`.
- Linux: `linux.rs` with Secret Service through secret-service 5.2 (zbus): `SecretServiceStore`, the Chromium "Safe Storage"
  password lookup for v11. Host scheme `linux-secret-service`. Compiles on any OS with `--features linux-secrets` (so macOS CI
  type-checks it). macOS host scheme `macos-keychain`.
- New error variant `SecretError::Unavailable`; host codes `UNSUPPORTED` and `UNAVAILABLE`. Keyring and osCrypt calls are async.

## What could and could not be checked here
- Windows: `cargo check --target x86_64-pc-windows-msvc -p codebot-os --all-targets --offline` passes. The code never ran on
  Windows; only the parsing logic runs in macOS unit tests.
- Linux: `cargo check --target x86_64-unknown-linux-gnu -p codebot-os` fails on this Mac because the `x11` crate (user-idle)
  needs pkg-config for a cross build. Not fixable locally. `--features linux-secrets` on macOS type-checks and unit-tests the
  Secret Service module; only the CI Linux job (rust.yml) can run it against a real D-Bus. Round-trip tests are gated by an env var.
- `ring` (team crate) needs a cross C compiler for foreign targets, so the cross-check covers `codebot-os` only.
- CI workflows were never run on GitHub. Expect small fixes on the first run.
- Signing and notarization: no secrets exist locally. Config and scripts only. The updater needs a real minisign key pair
  (`cargo tauri signer generate`) and a feed; none exists.

## Open problems
- `cargo clippy -p codebot-core ... -D warnings` fails on `codebot-db` (another stream's crate, 17 errors), so rust.yml has no
  clippy step yet. Add it once db is clean.
- D6: the Tauri app cannot update existing Electron installs (different updater format, separate signing key). A one-time
  migration release is the plan; not built. The bundle identifier is deliberately unchanged until that decision.
- Idle and scheduled restart channels (`update:restart-when-idle`, `update:cancel-idle-restart`,
  `update:cancel-scheduled-restart`) return the unchanged status; not ported.
- Message boxes with more than 3 buttons and `checkboxLabel` are not supported by the plugin.
- Linux Secret Service: a locked collection or item is unlocked through the desktop prompt (`ensure_unlocked`); no session bus or
  no service gives `Unavailable`. The real-store round trip test runs only with `CODEBOT_OS_KEYRING_TESTS=1` (rust.yml starts a
  session bus and an unlocked gnome-keyring for it); never run on real Linux hardware by this work.
- Clipboard plugin and strict CSP are still open (p3-tauri list). `shell:dialog.*` is new and has no renderer caller yet; the
  shim maps nothing to it until the Electron handlers that call `dialog.show*` are ported.

## Next steps
1. Run `rust.yml` and `rust-shell-package.yml` on GitHub once; fix the first-run problems.
2. Generate the updater key pair and a test feed; run `cargo test -p codebot-tauri-shell --features updater` and a real update.
3. Decide D6 (identifier, migration release).
4. Map renderer-facing dialog calls onto `shell:dialog.*` in `web/src/electron-shim.ts`.
5. Route more app channels in `routes.rs` as their Electron services get Rust owners; the direct allow-list is
   `RENDERER_METHODS` (explorer only), never a prefix rule.

## How to test
```
cd ~/Developer/open-bot-code-rust && . ~/.cargo/env
~/Developer/heavy-lock.sh cargo test -p codebot-core -p codebot-tauri-shell --offline
~/Developer/heavy-lock.sh cargo test -p codebot-os --offline
~/Developer/heavy-lock.sh cargo test -p codebot-os --features linux-secrets --offline
~/Developer/heavy-lock.sh cargo check -p codebot-tauri-shell --features updater --offline
~/Developer/heavy-lock.sh cargo check --target x86_64-pc-windows-msvc -p codebot-os --all-targets --offline
# bridge, stage and sign scripts under Node 24
PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH \
  ~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge scripts/stage-rust-binaries.test.ts scripts/sign-rust-binaries.test.ts
# shell renderer pieces (shim, window drag, drop paths)
PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH \
  ~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run crates/tauri-shell/web/src
```

## Commits (the permission system denied `git commit --no-verify` to this worker, so nothing of this stream is committed)
Run from the clone, in this order. No co-author trailer (the stream rule). Each group is independent except the core group,
which needs TEAM+WF's `crates/team/src/service.rs` (and the rest of its crate changes) committed first, or `codebot-core` does
not compile at that commit.
```
git add scripts/stage-rust-binaries.test.ts scripts/sign-rust-binaries.ts scripts/sign-rust-binaries.test.ts \
  .github/workflows/rust.yml .github/workflows/rust-shell-package.yml \
  crates/os/src/linux.rs crates/os/src/windows.rs \
  crates/tauri-shell/Info.plist crates/tauri-shell/entitlements.plist crates/tauri-shell/tauri.release.conf.json \
  crates/tauri-shell/src/dialogs.rs crates/tauri-shell/src/native.rs crates/tauri-shell/src/update.rs \
  crates/tauri-shell/web/src/drop-paths.dom.test.ts crates/tauri-shell/web/src/window-drag.dom.test.ts \
  crates/core/src/routine_scheduler.rs crates/core/tests/team_wire.rs crates/core/tests/routine_scheduler_wire.rs \
  docs/rust-migration/status/core-shell.md
git commit --no-verify -m "rust: services: adapter on the shared core connection" -- src/main/rust-bridge/services.ts src/main/rust-bridge/services-client.test.ts
git commit --no-verify -m "rust: packaging: stage every host, sign script, tests" -- scripts/stage-rust-binaries.ts scripts/stage-rust-binaries.test.ts scripts/sign-rust-binaries.ts scripts/sign-rust-binaries.test.ts
git commit --no-verify -m "rust: ci: Rust test matrix, Windows cross-check, Linux Secret Service, shell package workflow" -- .github/workflows/rust.yml .github/workflows/rust-shell-package.yml
git commit --no-verify -m "rust: os: Windows DPAPI/CredRead/Local State, Linux Secret Service, macOS keychain scheme" -- crates/os
git commit --no-verify -m "rust: shell: native dialogs, open-url, updater state machine, release bundle config" -- crates/tauri-shell
git commit --no-verify -m "rust: core: team service, routine scheduler (workflows:scheduler.*), shared MainDb" -- crates/core
git commit --no-verify -m "rust: core-shell status, overview rows" -- docs/rust-migration/status/core-shell.md docs/rust-migration/status/overview.md
git commit --no-verify -m "rust: Cargo.lock" -- Cargo.lock
```
(`git commit -- <dir>` takes the tracked changes plus the files added with `git add` above; check `git status` first so no
other stream's file rides along.)
