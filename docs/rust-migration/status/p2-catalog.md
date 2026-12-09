# p2-catalog status: catalog (crate `catalog`, stream CAT)

Crate `crates/catalog` (lib `codebot_catalog`, bin `catalog-probe`) and adapter `src/main/rust-bridge/catalog.ts`
(flag `CODEBOT_RUST_CATALOG`, off by default). When the flag is off, only the TypeScript code runs. When it is on, the
switched TypeScript callers ask Rust first and use their own code when Rust cannot answer.

State (2026-12-09): the crate compiles and clippy is clean for it. `cargo test -p codebot-catalog`: behavior 17,
conformance 2 (256 fixtures), ports 9. Vitest: `catalog.test.ts` 3, `catalog-client.test.ts` 19. Every switched caller
returns the recorded TypeScript results through Rust with zero fallbacks (the flag-on replay in `catalog.test.ts`).

## Methods
- Sync (39, `codebot_catalog::dispatch::METHODS`, served on a blocking thread):
  - `catalog:skills.*`: `frontmatter`, `inspectMarkdown`, `inspectArchive`, `slugify`, `unsafePath`, `homeTagSlug`,
    `listHome`, `folderNames`, `userFolderNames`, `listFolder` (param `locale`), `listHomeFolder`, `readArchive`,
    `providers`.
  - `catalog:plugins.*`: `appConfig`, `slugFor`, `servers`, `validate`.
  - `catalog:agents.*`: `snapshotProblem`, `imageMime`, `isSnapshot`, `secretFields`, `validTimezone`,
    `releasedSchedule`.
  - `catalog:memory.*`: `normalizeSite`, `sitesForHost`, `promptLine`.
  - `catalog:password.*`: `websiteMatches`, `signInPage`, `opVersionSupported`, `opAccountLabel`, `protonFailure`,
    `protonAccessKey`, `protonEnv`, `opFind` (params `pathEnv`, `extraDirs?`, `managed?`), `protonVaultNames`,
    `protonShareIds`, `protonCreatedKey`, `protonItemActive`, `protonLoginDetails`, `protonLoginPassword`.
- Async (2, `codebot_catalog::endpoints::ASYNC_METHODS`):
  - `catalog:password.opRun` `{executable, args, env?, timeoutMs?}` gives `{stdout}` or
    `{failure: {kind: "appUnreachable", stderr} | {kind: "cli", detail, forbidden}}`. Cancel stops the process.
  - `catalog:password.protonRun` `{executable, args, env, parentEnv?, timeoutMs, stream?}` gives
    `{code, stdout, stderr}`. With `stream`, it sends `catalog:password.output` events `{stream, kind, text}` before
    the reply.
- `codebot_catalog::endpoints::register(&mut Registry)` registers all 41 methods. `catalog-probe` runs
  `sidecar::run` with `Registry::with_builtin()` and these methods, so it speaks the normal bridge protocol.

## Done
- Skills: SKILL.md frontmatter, package inspection with limits and unsafe paths, slugify, home skill ids, home and
  workspace folder scans, archive reading. The unzip port follows fflate: Latin-1 names without the UTF-8 flag,
  executable bits from Unix and macOS entries, the `__proto__` entry that a plain object drops, duplicate names, and the
  JS object key order (array-index keys first). `listFolder` sorts with ICU collation in the locale of the caller
  (`icu_collator`; the TS caller sends `new Intl.Collator().resolvedOptions().locale`). `listHome` builds its paths
  with the Node `path.join` rules.
- Plugins: catalog servers, plugin slug, MCP app config, catalog validation.
- Agent templates: snapshot problems including released routine schedules (`codebot-workflows`), `isSnapshot`, the
  secret field list, image types, and the time zones that `Intl.DateTimeFormat` accepts (IANA names in any letter
  case through `chrono-tz`, the ICU-only ids, and offsets such as `+05:30`, `-0800`, `+05`, `−01:00`).
- Memory text: site rules, prompt line (JS white space, closing tag in any ASCII letter case).
- Password helpers: website rules with the public suffix list, sign-in page check, 1Password `op` runner (Node
  `execFile` behavior: identity variables removed, max buffer per stream, the "Command failed" text, code `null` for a
  killed process, the Node spawn error texts), the app-unreachable retry, `op` search in PATH with the Node
  `path.join` rules (POSIX and win32, also the Node 24 reserved-name and drive rules) and `access(X_OK)`, version check
  with JS `Number()`, account label with the `??` rules, Proton `pass-cli` runner (clean environment, 8 MB total cap,
  output continues after the time limit, streamed output), failure classes, access key, vault names, share ids, created
  key, item state, login details and password.
- JS helpers in `lib.rs` and `nodepath.rs`: the JS white space set and `trim`, `Number()` (exact rounding of hex, octal
  and binary), object key order, Node 24 `path.posix` and `path.win32` `join` and `normalize`.
- TypeScript adapter `catalog.ts` and `catalog-sync.ts`: flag, shared connection (`useRustCatalog`), own
  `catalog-probe` connection, sync helper for sync callers (worker and `Atomics.wait`), fallback rules, fallback report
  (`onCatalogFallback`, and a `rust-catalog` warning once for each method and reason, without parameters), `rustOpRun`
  (AbortError like Node), `rustProtonRun` (only the events of its own stream).
- Switched callers (flag-guarded, the TS code stays): `src/backend/skill-frontmatter.ts`, `src/backend/home-skills.ts`,
  `src/main/skill-folder-discovery.ts`, `src/main/skill-package.ts`, `src/main/analytics-plugin-catalog.ts`,
  `src/backend/memory-store.ts`, `src/backend/password-vault.ts`,
  `src/main/password-managers/password-managers-service.ts`, `src/main/agent-marketplace-service.ts` (time zone,
  image type, `releasedRoutineSchedule`), `src/main/agent-template-service.ts` (snapshot checks,
  `agentTemplateSecretFields`, routine list), `src/main/password-managers/proton-pass-driver.ts` (runner and all
  parsers), `src/main/onepassword-connector-service.ts` (runner, version, account label, PATH search).

## Flag routing
- `CODEBOT_RUST_CATALOG=1|true|on`. Off: no helper starts, and no call goes to Rust.
- Connection order: the shared connection from `useRustCatalog(...)`, then an own `catalog-probe` process
  (`CODEBOT_CATALOG_PROBE_BIN`, `<resources>/bin`, `$CARGO_TARGET_DIR/{release,debug}`, `./target/{release,debug}`).
- The TS code answers when the helper is missing, stopped or busy, or when the reply is -32601 or -32602. For reads it
  also answers after a crash, a time-out or -32603. A -32000 error becomes `new Error(message)` with the same English
  source text as the TS code. `opRun` and `protonRun` fall back only when nothing ran. An aborted call gives an
  AbortError (op) or the fixed Proton failure text (Proton), like the TS runners.
- The sync helper is not used again after 3 lost helpers. A missing binary is checked again after 30 s.

## Tests and fixtures
- `tests/conformance/fixtures/catalog-*.json`: 001-121 (earlier) and 201-335 (this round). They are recorded from the
  TS code, except 21 "sample" fixtures for private TS functions. Data trees: `tests/conformance/catalog-data/`
  (`plugin-catalog`, `home`, `workspace`; `home` and `workspace` are byte-exact, see `.gitattributes` there).
- `src/main/rust-bridge/catalog.test.ts` replays the recorded fixtures through the TS code. It replays them again with
  the flag on, through the switched callers and the real probe, and expects zero fallbacks.
  `crates/catalog/tests/conformance.rs` compares results, error codes and error texts (not the JSON engine texts of
  the Proton parsers).
- `crates/catalog/tests/ports.rs` with `tests/data/node-recorded.json` (Node 24.24.0, ICU 78.3): 73 `Number()` cases,
  618 `path.join` and 27 `path.normalize` cases for POSIX and win32, collation of 82 words in 18 locales, time zones,
  Proton parsers.
- `src/main/rust-bridge/catalog-client.test.ts`: flag, routing, fallback, aborts, Proton streaming, the real probe
  through `RustBridgeClient` and through the sync helper, real `op` and `pass-cli` scripts (not on Windows).

## Known differences
- Interval `anchorAt`: TS uses `Date.parse`, which also reads legacy forms ("Jan 1 2026", "2026/01/01"). Rust reads it
  with `codebot_workflows::schedule::parse_js_date` (ISO forms only). The app writes ISO times, so only edited data can
  differ. A fix is requested from the workflows owner (see integration-health).
- The JSON parse error texts of the Proton parsers differ (serde and V8). Every TS caller replaces them with fixed
  texts.
- `op` time limit: Rust stops the process with SIGKILL. Node `execFile` sends SIGTERM and waits for the exit.
- Windows: Rust removes the `op` identity variables in any letter case (TS compares exact names).
- Time zone data: `chrono-tz` 0.10 (tzdata 2025b) and Node ICU 78.3 (tzdata 2026e). All 597 `chrono-tz` names are
  valid in Node. Rust refuses ids that only newer data has.
- Collation: `icu_collator` 2.4 compiled data and ICU 78.3. The 18 recorded locales give the same order.
- Strings with lone surrogates fail serde decoding (-32602), so the TS code answers those calls.
- Not switched: `createPluginAppConfig` (renderer), `validate_catalog` (build script), and contract validators of
  other domains (`isReleasedRoutineSchedule` in the team-api routes and in `channel-management.ts`; the Rust team and
  workflows crates check schedules themselves).

## Not ported (other owners or open decisions)
- Password manager state (connect flows, login index cache, extra-password pipe, encrypted record store), `op` JSON
  (zod) parsing and the `@1password/sdk` item reads: these need the 1Password SDK decision and the safe storage port.
- Memory writes (event log in the db crate), marketplace network services and skill library writers (services crate).

## Requests (also in integration-health.md)
- CORE2: in `codebot-core`, replace the old `CATALOG_METHODS` and `register_catalog` with
  `codebot_catalog::endpoints::register(&mut registry)` (41 methods, 2 of them async with cancel and events). Stage
  `catalog-probe` in `scripts/stage-rust-binaries.ts`. Call `useRustCatalog(() => <core client>)` where the core
  client starts, and `stopRustCatalog()` at exit.
- Lock owner: keep the new `codebot-catalog` dependency edges (`chrono-tz` with `case-insensitive`, `icu_collator`,
  `icu_locale_core`, `rustix` on Unix, `codebot-bridge`, `codebot-workflows`). All crates were already locked.

## Run tests
```
. ~/.cargo/env
~/Developer/heavy-lock.sh cargo test -p codebot-catalog --offline
~/Developer/heavy-lock.sh cargo build -p codebot-catalog --bin catalog-probe --offline
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts src/main/rust-bridge/catalog-client.test.ts
# Record the fixtures again from the TS code. This also writes 001-121: restore them with `git show :<path>`,
# then run `biome format --write` on 2xx and 3xx.
CATALOG_WRITE_FIXTURES=1 ~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts
# Record crates/catalog/tests/data/node-recorded.json again:
CATALOG_WRITE_NODE_DATA=1 ~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/catalog.test.ts
```
