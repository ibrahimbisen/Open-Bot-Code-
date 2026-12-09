# p5-services status: S5 leaf services, part 3 (crate `services`)

Crate `crates/services` (lib `codebot_services`, bin `services-probe`), adapter `src/main/rust-bridge/services.ts`
(flag `CODEBOT_RUST_SERVICES`, off by default). Plan: `docs/rust-migration/services-plan.md`.
This file is refreshed at each milestone. The test commands and counts are at the bottom.

## Current state (2026-12-09, worker SVC)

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
  (`model_servers.rs`), connectors (`connectors.rs`). These have conformance fixtures and scenario methods. See
  "Not ported / remaining".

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
- The probe client is shared test support: `src/main/rust-bridge/test-support/services-probe.ts`.

Results of the last run (after the last code change): `cargo test -p codebot-services`: 20 unit, 7 behaviour,
2 conformance (652 fixtures), 4 model_server_http and 4 real_paths tests pass. vitest: 5 files, 18 tests pass, none
skipped. tsc: no errors in these files (the 2 errors of the run are in `catalog-client.test.ts`, another stream).

Commands (each through `~/Developer/heavy-lock.sh`, one command per call):
- `cargo test -p codebot-services --offline`
- `cargo clippy -p codebot-services --all-targets --offline`: no warnings in codebot-services. The 17 warnings of
  codebot-db come from another stream.
- `node node_modules/typescript/bin/tsc --noEmit -p tsconfig.rust-bridge.json`
- `node node_modules/vitest/vitest.mjs run src/main/rust-bridge/services-models.test.ts
  src/main/rust-bridge/services-skills.test.ts src/main/rust-bridge/services.test.ts
  src/main/rust-bridge/services-client.test.ts src/main/local-skill-tools.test.ts`. The probe tests need
  `cargo build -p codebot-services --bin services-probe`. They find the binary in `$CARGO_TARGET_DIR/debug`.
- `biome check` on the changed TS files: no errors. The only warnings are for the `${ROOT}` fixture token, as in
  `services.test.ts`.

## Known differences from TypeScript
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
- Custom agents, Bitwarden `bw` and connectors: ported with fixtures and scenario methods only. There are no
  real-path methods and no TS callers. They need host parts first: the connector and custom agent stores seal secrets
  with Electron `safeStorage` (a `Cipher` that the core does not have yet), and the `bw` session must stay in one
  process with its idle timer. Not ported: the Bitwarden idle timer, the Windows `.cmd` wrapper, the CLI installer,
  the login-shell lookup.
- The TS app has no `pass` (unix password store) driver. `op` and Proton `pass-cli` are in `crates/catalog`.

## Core and Cargo.lock
- No core change is necessary. Core registers every name of `dispatch::METHODS`, which now has the 18 skill
  real-path methods and `services:models.measureServer`. That method can block for about three times its `timeoutMs`.
- New dependency: `ureq` 3.6 in `codebot-services`. It was already in Cargo.lock through other crates; the lock gained
  only the dependency edge. Cargo.lock is CORE2's; this is noted in `integration-health.md`.

## Decisions needed
- None open.
