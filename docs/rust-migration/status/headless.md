# headless status: the local server child of the Rust app (crates/local-server)

Owner: HEADLESS. Port of `src/main/local-server-child.ts` and of the child parts of `src/main/index.ts` and
`src/main/application-services.ts` (integration-health item 6, "local-server-child").

## Decision: the Tauri binary is the child (no sidecar)

The desktop app starts its own executable as each server on this computer, as Electron does today. Reasons:
- One executable to sign, notarize and update. The child always has the same version as the desktop app that starts it.
- A sidecar would link every service a second time (size, build time, a second update path).
- The child never builds Tauri (`codebot_local_server::take_child` runs first in `main`). It needs no display and
  shows no Dock icon. It has no window, menu, tray, deep links, single-instance plugin, updater, notifications,
  first-run migration, start recovery, run marker or start attempts. Electron's child has none of these either.

## Handoff (2026-12-10, new Mac)

The crate is in the tree: `crates/local-server` (commit f41601c4b; the `staging/` copy and its move script are gone).
Paths: `$OBC=/Users/ibrahimbisen/OBC-Finish`, repo `$OBC/repo`; every cargo or vitest run goes through
`$OBC/tools/heavy.sh`.

Verified (2026-12-10, macOS):
- `cargo check -p codebot-local-server --offline --all-targets`: clean, no warnings.
- `cargo clippy -p codebot-local-server --offline --all-targets --no-deps -- -D warnings`: clean. Without `--no-deps`
  clippy stops in HOSTADMIN's `codebot-host-admin` (`picker.rs`, 3 lints; filed in integration-health.md).
- `cargo test -p codebot-local-server --offline`: 19 unit, `tests/base64.rs` 1 (424 cases), `tests/parent.rs` 3, all pass.
- `tools/smoke.sh <probe> $OBC/data/headless`: start, READY, members request answered, marketplace request answered,
  publish ran, control end, exit 0.
- `CODEBOT_PARITY_NODE=<node 24.22.2> cargo test --test parent`: 3 pass (Rust child and the Electron child's code under
  tsx give the same transcript).
- `tools/parity.test.ts` (TS `LocalServers` with real `spawn`, both children): 7 pass. Fixed: the transcript now hides
  the owner secret, which `LocalServers` makes at random for each server (the start test still checks it).
- `biome check crates/local-server/tools`: clean.

Next steps, in order:
1. Done by CORE3: the entry in `main.rs` (`run_local_server_child`) and the dependency in
   `crates/tauri-shell/Cargo.toml`. The lines as asked:
   ```rust
   // In main(), after use_test_keys/use_system_keys, before migration::choose_user_data():
   if let Some(child) = codebot_local_server::take_child() {
       std::process::exit(run_local_server_child(child));
   }

   fn run_local_server_child(child: codebot_local_server::Child) -> i32 {
       init_logging();
       let Some(_lock) = child.hold_folder() else { return 0 };
       features::logs::start(child.user_data());
       features::crash_note::install(child.user_data()); // Electron's child runs crashReporter.start too
       let core = Core::start(
           ServicesConfig::from_env()
               .with_user_data(child.user_data().to_path_buf())
               .with_app_version(<the app version without an AppHandle>)
               .with_packaged(features::packaged())
               .with_system_key_store(!shell::test_mode())
               .with_resources(<the resource folder without an AppHandle>)
               .with_local_server_child(Some(child.local_server())),
           Arc::new(|_, _| {}),
       );
       let code = child.serve(&core.runtime_handle(), core.app_services());
       core.shutdown();
       code
   }
   ```
   `take_child` must run while the process has one thread (it calls `set_var`). Cargo.lock: the working tree has the
   `codebot-local-server` entry; CORE3 commits it.
2. Done by SRV2 (3b8aeb82b): `LoopbackTeamApi` (`crates/host/src/api_server.rs`) binds 127.0.0.1, so
   `start_loopback_only` gives `apiUrl` and the child can reach READY. SRV2 also routes `listRemoteMembers` through
   `AppServices::parent()` in the child. Not run yet with the real services (needs step 1).
3. Done 2026-12-10 05:12 (CORE3 added the main.rs lines): the real child (debug `codebot-tauri-shell`, test mode,
   test keys, HOME inside the run folder) in `$OBC/data/headless`: `SMOKE_REAL=1 bash crates/local-server/tools/
   smoke.sh $OBC/target/slot4/debug/codebot-tauri-shell $OBC/data/headless` gave READY with a real identity and
   `apiUrl` `http://localhost:<port>`, the Team API at that address answered (HTTP 426 for an unknown path without
   the protocol headers), an account directory line was taken without a warning, and the control end stopped the child
   with exit 0. Publish is left out of the real mode: it would reach the account and signal servers.
4. Next: the Rust `LocalServers` of the Tauri parent (WS) starts this binary; then run `tools/parity.test.ts` style
   checks against the real child once fake account and signal servers exist.

How to run the tests (from `$OBC/repo`, after `. $OBC/tools/env.sh`):
- `$OBC/tools/heavy.sh cargo test -p codebot-local-server --offline`
- `CODEBOT_PARITY_NODE=$(command -v node) $OBC/tools/heavy.sh cargo test -p codebot-local-server --offline --test parent`
- probe: `$OBC/tools/heavy.sh cargo build -p codebot-local-server --bin codebot-local-server-probe --offline`, then
  `bash crates/local-server/tools/smoke.sh <target>/debug/codebot-local-server-probe $OBC/data/headless` and
  `CODEBOT_LOCAL_SERVER_PROBE_BIN=<probe> $OBC/tools/heavy.sh node_modules/.bin/vitest run --config
  crates/local-server/tools/vitest.config.ts`

## Done

- Crate `crates/local-server` (lib `codebot_local_server`):
  - `protocol`: the lines, byte for byte. READY, WORKING, the members request and the marketplace request are
    written like `JSON.stringify` (`codebot_team::js::stringify`). Commands are read like `JSON.parse`
    (`codebot_line_json`) and checked like `localServerCommandSchema`: other keys are ignored and a line that does not
    match is ignored. `members` is decoded with `decode_remote_members`. Also `takeLocalServerChildEnvironment`
    (the values are trimmed, the secret is not; Node `isAbsolute` per platform) and Chromium's `--user-data-dir=`
    switch rules.
  - `lines`: `onJsonLines`. A line ends at `\n` only, one `\r` is dropped, bad UTF-8 becomes U+FFFD, and text with no
    `\n` at the end is a last line.
  - `members`: `LocalServerMembers`. There is one open request for all callers. Each caller has its own 30 s limit,
    and the open request is closed when a caller's wait ends. `members-unavailable` fails the request.
  - `marketplace`: `LocalServerMarketplace`. Ids are UUIDs and the limit is 60 s. Only GET and POST are sent, and a
    body is sent only when it is text. The answer's `error` text becomes the error. A download with no `bytes` fails
    with `error.team.requestFailed`. The bytes are decoded like `Buffer.from(bytes, "base64")` of Electron's Node
    (fixture recorded in Electron).
  - `working`: `reportLocalServerWorkingAgents`. The list is read 100 ms after the first `event` of the agent
    service, and a line is written only when the JSON changed (the start value is `[]`).
  - `child`: `startLocalServerChild`:
    1. If no team is configured, configure it (name, `owner`, the secret).
    2. Call `startLoopbackOnly`. If the identity, `apiUrl` or the owner member id is missing, fail with "The local
       server has no identity or API address.".
    3. Read the commands. Control lines that come before this are dropped.
    4. Write READY.
    The command dispatch and the publisher are those of `application-services.ts`. Publish and unpublish run one at
    a time, in order.
  - `timezone`: `applyServerTimezone` (`TZ`, `CODEBOT_SYSTEM_TZ`).
  - `control`: the control input on its own thread (stdin, or descriptor 3 on Windows through
    `codebot_os::node_spawn::inherited_fd`). Its end or a read error is the quit. The output is written in order by
    one thread and flushed at the quit.
  - `headless`:
    - `take_child()` removes the five variables in all cases. For a child, it also sets `CODEBOT_USER_DATA` to the
      child folder and applies the server time zone.
    - `Child::hold_folder()` is `requestSingleInstanceLock`. If the folder is in use, it warns "Another CodeBot uses
      this data folder. ..." and the child ends with exit 0.
    - `Child::serve(handle, services)` installs the relays as `AppServices::install_parent` (the marketplace reads,
      the connect starts and the host's members). It also catches SIGINT/SIGTERM/SIGHUP. Exit code 0.
    - `Child::local_server()` gives the `ServicesConfig::with_local_server_child` value.
- app-services (CORE3 wired these): `parent.rs` (`ParentApp`, `MarketplaceAccount`, `marketplace_account`,
  `LocalServerChild`), `CentralAuth::use_host_credential`, the HostService child methods,
  `AgentService::working_agents`.

## Tests

- Unit tests: 19 (protocol texts against the TS source and i18n, lines, members, marketplace, working delay,
  timezone, control, output order).
- `tests/base64.rs`: 424 cases from `tools/record-base64.cjs`, recorded in Electron 45.3.0 (Node 24.22.2). Electron's
  Node reads a UTF-16 unit by its low byte. Standalone Node 24.24 does not, so record in Electron.
- `tests/parent.rs`: the Rust parent is the core's process layer (`workspace:local-server-process.*` through the real
  bridge loop). It drives the Rust probe (`src/bin/probe.rs`: the real child with fake services). With
  `CODEBOT_PARITY_NODE=<node 24>`, it also drives the Electron child's code (`tools/ts-child.ts`: real
  `local-server-child.ts` under tsx), and the two transcripts must be the same. Covered:
  - early lines are dropped; READY; the command schema;
  - publish, publish, unpublish in order;
  - members: shared request, unavailable, answer, timeout, a list nobody asked for;
  - marketplace: value, error, download, a download with no bytes, a refused method, timeout, late and unknown
    answers;
  - the WORKING delay and dedupe;
  - control end, SIGTERM, crash (exit 3), a failed start, no child (none and invalid variables), a folder in use.
- `tools/parity.test.ts` (vitest, run by hand): the TS parent is the real `LocalServers` with a real `spawn`. It
  drives both children: create and publish, the members and marketplace relays through the parent's allow-list,
  timeouts, WORKING into `workingAgents()`, a stop within the grace time, a crash and its restart after 5 s, a failed
  start. Both transcripts must be the same.

## Open items (owners)

- Team API server with a loopback port: served by SRV2 (`LoopbackTeamApi`, 3b8aeb82b); `/v1/events` sockets and the
  route groups after the team front are SRV2's open gaps (`srv2.md`).
- Publish fails with `error.host.webRtcNotConfigured` until the WebRTC gateway (S10) exists (SRV2).
- `refresh_webhook_principal` and `reconnect_signal_ingress` do nothing until the `events` group makes them (SRV2).
- CATALOG/MSG3: use `AppServices::marketplace_account()` in the skill and agent marketplace, the template catalog and
  the Slack/Discord connect starts.
- RT-WIRE3: `AgentService::working_agents`. Agent events must be published as `("event", [AgentEvent])`.
- The Rust parent: there is no Rust `LocalServers` for the Tauri app. `codebot_workspace::local_server::RunningServer`
  does not answer members or marketplace requests and does not add `--user-data-dir=`. Whoever ports `LocalServers`
  must start `current_exe()` with Electron's environment and `--user-data-dir=<folder>`.
- CORE3 (main.rs): the entry lines (sent to CORE3). Also, in the child:
  - `RoutineWake`, messaging resume and `renewHostSignal` on power events, without an AppHandle;
  - `agentInitialization.start()`, which has no Rust port yet.
- Logs: Rust has no `registerSecretValue`. The child never logs the token.
- REV-BD: the agents' browser needs an AppHandle, so the headless child has none.
- HOSTADMIN: in a child, the system time zone is the value before the override (`Child::system_timezone()`).
- Windows: descriptor 3 was not run on Windows here (macOS only).
