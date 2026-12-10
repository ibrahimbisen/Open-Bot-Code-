# p5-services status: S5 leaf services, part 3 (crate `services`)

Crate `crates/services` (lib `codebot_services`, bin `services-probe`), adapter `src/main/rust-bridge/services.ts`
(flag `CODEBOT_RUST_SERVICES`, off by default). Plan: `docs/rust-migration/services-plan.md`.
This file is refreshed at each milestone. The test commands and counts are at the bottom.

## Current state (2026-12-09, workers SVC and SVC2)

### What the app runs in Rust when the flag is on
`codebot-core` registers every name of `codebot_services::dispatch::METHODS` (on a blocking thread). The TypeScript
call sites ask Rust first. They run their own code when the flag is off, when the sidecar is not ready or is busy, or
when it does not know the method (`RustServicesNotRun`: unavailable, busy, or JSON-RPC -32601). Other Rust failures
surface with the same English text as the TypeScript code.

- Skills, real folders (`dispatch::REAL_PATH_METHODS`, 18 methods, absolute paths in the params):
  - `services:skills.listInstalled`, `listForChatTags`, `lockedIds`, `versionIds`, `installedRevision`, `packFolders`.
  - `services:skills.install` (the detail of the resolved skill plus the bundle as base64), `uninstall` (returns
    whether an entry was removed), `setEnabled` (returns `{ skill, changed }`).
  - `services:skills.library.list`, `get`, `revisions`, `bundle`, `createFromBundle`, `reviseFromBundle`,
    `createFromSource`, `reviseFromSource`, `withdraw`.
  - Call sites: `src/main/skill-marketplace-service.ts` (listInstalled, lockedSkillIds, installedRevision,
    listInstalledForChatTags, install, uninstall, enable and disable) and `src/main/local-skill-library.ts` (all
    library reads and writes). The catalog download, the install receipt POST and the refresh stay in TypeScript.
    The receipt goes out only after Rust wrote the files. The refresh runs only when something changed.
- Local model servers (`dispatch::HOST_METHODS`): `services:models.measureServer` reads a model server and its GPU
  status over HTTP (`model_server_http::HttpServerReader`, ureq: GET, no redirects, no proxy, one time-out for the
  whole read, `Content-Length` and byte limits, the same failure kinds as the Node error codes). The kind probes and
  the GPU read run at the same time, like `Effect.all`. Call site: `measureServer` in
  `src/main/local-model-servers/server-measure.ts` (the monitor uses it to test, scan and poll). If the Rust call
  fails, the failure is logged and the TypeScript reader runs, because a reading has no failure of its own.

- Secret stores (SVC2, `dispatch::SECRET_STORE_METHODS`, 10 methods; each takes `storage`, the facts of the app's
  secret storage, see below):
  - `services:secretStorage.prepare` (gets Electron's key once per storage; the macOS Keychain prompt for the Rust
    binary shows here), `canPersist`, `encrypt`, `decrypt`.
  - `services:agents.load`, `save`, `remove`: the `custom-agents.json` store. `save` and `remove` work on the
    `state` the TypeScript store holds (like the TypeScript store, which works on memory, not on the file).
  - `services:connectors.load`, `write`, `clear`: the GitHub, 1Password and Bitwarden connector record files.
  - Call sites: `CustomAgentStore` (`rust` option), `GitHubConnectorStore`, `OnePasswordConnectorStore`,
    `BitwardenConnectorStore` (`loadConnectorInRust`, `ranInRust`); `secret-storage-cipher.ts` gives each cipher its
    Rust twin (`cipher.rust`: the storage facts and the `keyFileMade` warning). When Rust cannot get Electron's key
    (a denied Keychain prompt), `prepare` says false once and the stores keep their TypeScript code. A value with a
    lone surrogate stays in TypeScript (Rust strings cannot hold one).
- Bitwarden host (SVC2, `bw_host::METHODS`, 8 methods, and 3 events): `services:bw.host.load`, `status`,
  `connect`, `connectWithApiKey`, `disconnect`, `dispose`, `loginsFor`, `secretFor`. The whole
  `BitwardenConnectorService` runs in Rust: the session key and the stored API key stay in the Rust process. Call
  site: `BitwardenConnectorService` with the `host.rust` option (`application-services.ts`). It goes to Rust at
  `load()` when the connection gives events, Rust has the cipher key and `services:bw.host.load` answers; else it
  runs in TypeScript as before. The core registers these methods with their events (CORE3,
  `register_bitwarden` in `crates/core/src/domain_endpoints.rs`: each call on a blocking thread, the events of a call
  before its reply), so with the flag on the app runs the service in Rust. `services-probe` serves the same methods
  for the tests.

### The secret cipher (SVC2, `crates/os/src/safe_storage*`, `crates/services/src/secret_cipher.rs`)
- `codebot_os::safe_storage` is Electron 45's sync `safeStorage` byte for byte: macOS "v10" (Keychain password,
  PBKDF2-SHA1 1003 rounds, AES-128-CBC), Linux "v10"/"v11" (fixed key or libsecret/KWallet password, the backend
  choice of Chromium, the empty-key retry), Windows "v10" (`Local State` key under DPAPI, AES-256-GCM), with
  Electron's error texts. `secret_storage` is the app's own layer (`createSecretStorage`): the `secret-storage.key`
  file ("obk1", AES-256-GCM, made through a hard link so that two writers keep the first key) and the macOS, Linux
  and Windows rules for when it is made and read.
- Hosted mode: the app passes `ready` and what `safeStorage.isEncryptionAvailable()` says; Rust then never makes a
  Keychain item, `Local State` key or keyring password. When it cannot read the same key, calls fail with `NOT_RUN`
  (-32010) before anything changes, and the TypeScript code runs.
- Proof against real Electron: `crates/os/tests/fixtures/safe_storage/electron-macos.json` was recorded with
  Electron 45.3 on this Mac (mock Keychain, a throwaway app name; `record-electron-macos.mjs`). The Rust cipher and
  the TS test fake (`test-support/fake-safe-storage.ts`) both give and read those bytes and texts. Linux and Windows
  follow the same Chromium sources and have unit tests with fixed keys (no real keyring or DPAPI in tests).
- `services-probe` and the unit tests never read a real Keychain item or keyring: keys come from
  `CODEBOT_SAFE_STORAGE_TEST_PASSWORD` (`KeySource::Test`), and without it there is no key at all.

### Bitwarden host (SVC2, `bw_host.rs`, `bw_cli.rs`)
- `BwHost` keeps the order of `bitwarden-connector-service.ts` step by step: the session, `#attempt`, the
  connect and unlock aborts, one CLI call at a time (`#queue`), one stored-record unlock at a time (`#unlocking`),
  the running-call count that `disconnect` waits for, the 8-hour idle timer (a thread per host), the API key connect
  on a thread of its own, the store's own write queue, `hostError` and the `KeyIdBackfillError` retry.
- Each status change is a `services:bw.changed` event `{storePath, instance, seq, status}`; each result is
  `{instance, seq, status, value, keyFileMade}`. The app keeps a status unless a newer `seq` of the same host came
  first; a new `instance` (a host made after a restart of the Rust process) always counts. Log lines go to the app
  as `services:bw.log` events (the same messages and logger names as TypeScript); a key file made in the background
  is a `services:bw.keyFileMade` event.
- After a core restart the app asks `status` (the new process reads the record file again; a session from a
  session key is gone, as after an app restart) and shows the new status. When the core fails for good, the
  service goes on in TypeScript with the same record file and CLI data.
- `runBitwardenCli`: the same environment allow-list, 30 s, 8 MiB per stream, `KeyIdBackfillError` on stderr,
  SIGTERM on a stop (no wait for pipes that a grandchild holds, like Node); Windows `.cmd` through `ComSpec /d /s /c`
  with the same quoting and `taskkill /T /F` (once more when it fails, then a warning), `CREATE_NO_WINDOW`.
- `findCli`: PATH, `/opt/homebrew/bin`, `/usr/local/bin` (realpath and `X_OK`); Windows registry PATH (`reg.exe`,
  `%VAR%` expansion, 5-minute cache) and the WinGet links; the login shell PATH (`setsid`, 5 s, 64 KiB, 60 s cache).
- `managedBitwardenCli`: version 2026.9.1 with the same SHA-256 table, download (redirects, 5 min, 64 MiB, mode
  0600), staging folder and rename, and the `extractZipFiles` port (central directory checks, the same texts, only
  the named files, CRC and size checks).

### Lock writing (new, `skill_lock.rs`)
- Install (`writeResolvedEffect`): bundle and metadata checks, the agent skill limit, own-skill and managed-slug
  refusals, adoption of identical copies, pack children, held-folder fallbacks, staging and backup folders with
  rollback. A reinstall keeps the receipt id and the disabled state.
- Uninstall, disable and enable (`removeInstalledEffect`, `changeEnabledEffect`): the modified and needs-repair rules,
  the disabled folder in `.codebot/skills-disabled`, rollback when a move fails.
- The lock file is written like `JSON.stringify(lock, null, 2) + "\n"`: JavaScript key order (array-index keys first),
  number text and escapes. Other keys and unknown fields stay. Mode 0600 in a 0700 folder, atomic write.
- Writes to one workspace, and to one library folder, run one at a time (a lock per folder, removed when free).
- Deliberate difference: a lock entry whose slug or folder is not one plain folder name is refused (LOCK_INVALID)
  before any change. TypeScript would act on paths outside the skill folders.

### Earlier parts (unchanged)
- Skills file state (`skill_state.rs`), lock reading and installed state (`skill_install.rs`), create and revise
  from a workspace folder (`skill_source.rs`).
- Custom agents (`custom_agents.rs`), Bitwarden `bw` (`bitwarden.rs`), model server parsing and the measure flow
  (`model_servers.rs`), connectors (`connectors.rs`). These have conformance fixtures and scenario methods; the
  stores and the Bitwarden host above use them.

## Tests
- Fixtures: 590 `svc-*` (all services) and 62 `svcw-*` (lock writes). `src/main/rust-bridge/services-skills.test.ts`
  records the `svcw-*` fixtures from the real TS code (method `services:skills.installState`;
  `SERVICES_WRITE_FIXTURES=1` records them again). Rust replays all of them in `crates/services/tests/conformance.rs`.
- `crates/services/tests/real_paths.rs` (4): every real-path method on real folders, param checks and the order of
  revision errors, 8 parallel installs into one workspace, 6 parallel revisions of one local skill.
- `crates/services/tests/model_server_http.rs` (4), with a small HTTP server on 127.0.0.1:
  - an Ollama server with a key and a GPU status on another origin (the key goes only to its own origin);
  - the TypeScript failure texts: refused, redirect, 401, 403, 500, no model list, time-out, declared and streamed
    bodies over the limit, a body of exactly the limit, GPU failure;
  - parallel kind probes; bad params.
- Unit tests in the crate (20): JavaScript key order and number text, GitHub skill ids, folder writes with a fake
  file system (held folders, rollback), lock text byte for byte, the folder lock, failure kinds of the HTTP reader.
- vitest (Node 24):
  - `services-skills.test.ts`: the fixtures match the TS code now. Call-site tests with a fake source: flag off,
    fallback, Rust failure text, install params and receipt. With the `services-probe` binary, every lock-write case
    and the library cases run through the TS call sites, once with Rust and once with TypeScript. The results, files,
    modes and receipts must be the same.
  - `services-models.test.ts`: call-site tests (flag off, Rust reading used, fallback and logged failure). With the
    probe, the TS reader and Rust read 22 server cases (Ollama, LM Studio, vLLM, generic, failures, limits, GPU
    formats and failures). The readings, the texts and the requests (paths, key, saved headers, Accept) must be the
    same.
  - `services.test.ts`, `services-client.test.ts`, `local-skill-tools.test.ts`.
- The probe client is shared test support: `src/main/rust-bridge/test-support/services-probe.ts` (also the events
  of the probe, `onEvent`).
- Secret stores and the Bitwarden host (SVC2):
  - `crates/os`: the unit tests of `safe_storage` (OSCrypt formats for the three systems, Keychain names, the Linux
    backend choice, `Local State`, the key file rules) and `tests/safe_storage_electron.rs` (the bytes and texts of
    real Electron 45, both ways).
  - `crates/services/tests/secret_stores.rs`: the store methods on real files (agents with `state`, connector
    records, `NOT_RUN` when there is no key, the parameter checks).
  - Unit tests of `bw_cli.rs` (cmd quoting, registry answers, login shell rules, the runner with a script: the
    environment, a failure, `KeyIdBackfillError`, a stop, the 8 MiB limit; `extractZipFiles`; the managed CLI
    against a local HTTP server) and `bw_host.rs` (a scripted CLI: session key, connect failures, the API key
    connect in the background, a failed step, a stop by `disconnect`, one unlock for two reads, the idle timer, a
    failed read of the stored record, the parameter checks and host names).
  - vitest `services-secrets.test.ts`: the fake safeStorage against the Electron fixture; each cipher call, the
    custom agent store and the three connector stores on macOS, Linux and Windows, once in TypeScript and once
    through Rust: results, errors, files (byte for byte where the cipher is deterministic), key files and warnings.
  - vitest `services-bitwarden.test.ts`: a fake `bw` (shell script) on PATH for each twin; the TypeScript service
    and the same service in Rust side by side: session key reads, the shared folder rules, the API key connect and
    its failures (sign-in, unlock, status, key id backfill, a second connect), a restart of the app on the same
    files, each twin reading the other's record file, a stop by `disconnect` and by `dispose`. Results, statuses,
    status events, log lines, CLI runs (arguments, secrets, environment names), record files and CLI data must be
    the same. Also on Rust alone: the idle time, a core restart (new host, new status) and a core failure (the
    service goes on in TypeScript with the record file and CLI data that Rust made), and no key (TypeScript).
    One case runs the Rust twin in the real `codebot-core` sidecar through `RustBridgeClient` (the app's
    connection) with Electron's key off: API key connect, reads, a failed read and the unlock after it, disconnect.
    Both twins seal the record with the app's key file (`obk1`), so the core reads no Keychain item; the key file
    warning (`secret-storage` logger) must also be the same.
  - vitest `services-client.test.ts`: the key question is asked again only after a call that did not reach Rust.

Results of the last run (2026-12-09, 20:40 to 22:20, after the last code change):
- `cargo test -p codebot-services --offline --no-fail-fast`: 40 unit, 7 behaviour, 2 conformance (652 fixtures),
  4 model_server_http, 2 qa_skill_paths, 4 real_paths and 6 secret_stores tests pass.
- `cargo test -p codebot-os --offline --lib safe_storage`: 39 pass; `--test safe_storage_electron`: 7 pass.
- `cargo clippy -p codebot-services --all-targets --offline`: no warnings in codebot-services.
- Windows, compiled only (nothing ran on Windows or Linux): `cargo check --target x86_64-pc-windows-msvc -p codebot-os
  --all-targets --offline` is clean. The services crate cannot be cross-checked on this Mac (`aws-lc-sys` of
  ureq/rustls needs a Windows C toolchain), so the `#[cfg(windows)]` and `#[cfg(not(unix))]` code of `bw_cli.rs` was
  copied by `sed` into a scratch crate and checked for `x86_64-pc-windows-msvc` with `deny(warnings)`: clean.
- vitest (Node 24, with `services-probe` and `codebot-core` built): 9 files, 91 tests pass, none skipped
  (`services-bitwarden`, `services-secrets`, `services-client`, `qa-services-skill-paths`, `services`,
  `services-skills`, `services-models`, `local-skill-tools`, `app-wiring`).
- tsc: `-p tsconfig.rust-bridge.json` has no errors. `-p tsconfig.node.json` has no errors in the SVC2 files
  (`services.ts`, `bitwarden-connector-service.ts`, the stores and the tests); its 23 errors are all in
  `src/backend/agent/turn-start-order.test.ts`, a new file of another stream.

Commands (each through `~/Developer/heavy-lock.sh`, one command per call):
- `cargo test -p codebot-services --offline --no-fail-fast`
- `cargo test -p codebot-os --offline --lib safe_storage` and `cargo test -p codebot-os --offline --test
  safe_storage_electron`
- `cargo clippy -p codebot-services --all-targets --offline`
- `node node_modules/typescript/bin/tsc --noEmit -p tsconfig.rust-bridge.json` and `-p tsconfig.node.json`
- `cargo build -p codebot-services --bin services-probe --offline` and `cargo build -p codebot-core --bin codebot-core
  --offline`: the vitest files find both in `$CARGO_TARGET_DIR/debug` (the probe also in
  `CODEBOT_SERVICES_PROBE_BIN`); without them the probe and core cases are skipped.
- `node node_modules/vitest/vitest.mjs run` with the nine files above.
- `biome check` on the changed TS files: no errors.

## Known differences from TypeScript
- Secret stores and the Bitwarden host (SVC2):
  - The first Rust call that needs Electron's key reads the Keychain item from the Rust binary, so macOS can show
    one more Keychain prompt (for the core). A denied prompt keeps the stores and the Bitwarden service in
    TypeScript.
  - A text with a lone surrogate: the stores keep it in TypeScript. The Bitwarden host gets U+FFFD in its place
    (what Node gives the CLI too); only the record file then differs from TypeScript, which seals the WTF-8 bytes.
  - A CLI run that ignores SIGTERM gets SIGKILL after 5 seconds (Node waits). The CLI gets no stdin (Node opens a
    pipe and never writes to it).
  - `dispose` waits at most 10 seconds for a connect in the background (a CLI download can take minutes; after the
    stop it can change nothing).
  - OS error texts differ (for example a failed removal of the CLI data folder).
  - Log lines from Rust carry the cause text; the stack of the cause is the stack in the app, not in Rust.
- A lock file that is not JSON fails with the serde parser text, not the V8 text (no fixture).
- OS error texts differ (the fixtures compare them as `<os>`).
- Revisions are sorted by number.
- YAML frontmatter uses serde_yaml_ng (YAML 1.2), so exotic frontmatter can read differently. Zip bytes differ from
  fflate (the files are equal).
- A strict ISO 8601 reader replaces `Date.parse` for `expires_at`.
- HTTP: ureq sends `Accept-Encoding: gzip` and its own User-Agent. Node fetch sends other values. TLS uses the webpki
  roots, like the roots that Node bundles.
- When the monitor interrupts a measurement, the Rust reads do not stop at once (the TypeScript reader aborts its
  fetch). They stop at their time-out, and the result is not used.
- Fixed in this round: names sort with the ICU root collation (`codebot_catalog::collate`, like `localeCompare`).
  Lock entries are read in JavaScript object order: array-index ids first, and a repeated key keeps its first place
  and takes the last value.

## Not ported / remaining
- Skills that stay in TypeScript: the catalog and GitHub network reads, the receipt POST, `readPackFolders` (the free
  function), `listPublishable`, `listTemplateSkills`, and the managed skill sync call site. The Rust functions of the
  managed skill sync exist with fixtures, but there is no real-path method and no TS caller yet.
- Local model servers: `recognizeServerKind` still reads in TypeScript. The host scan measures each target through
  `measureServer`, so its reads go to Rust when the flag is on. Monitor timers, watches and the saved server settings
  store stay in TypeScript.
- Bitwarden host: the core registration (CORE3 request, see above). Until then the app runs the TypeScript service.
- The 1Password connector service (`op` CLI session) and the GitHub connector OAuth flow stay in TypeScript; only
  their record files go through Rust.
- The TS app has no `pass` (unix password store) driver. `op` and Proton `pass-cli` are in `crates/catalog`.

## Core and Cargo.lock
- No core change is necessary. Core registers every name of `dispatch::METHODS`, which now has the 18 skill
  real-path methods and `services:models.measureServer`. That method can block for about three times its `timeoutMs`.
- New dependency: `ureq` 3.6 in `codebot-services`. It was already in Cargo.lock through other crates; the lock gained
  only the dependency edge. Cargo.lock is CORE2's; this is noted in `integration-health.md`.

## Decisions needed
- None open.
