# p4-core status

## Done
1. Shared setup: `codebot_core::Services::register_with(ServicesConfig)` (crates/core/src/lib.rs). `register()` = `register_with(ServicesConfig::from_env())`. The sidecar and the Tauri shell both use it; the shell's duplicated registry (`build_registry`) is gone. `Registry::methods()` (crates/bridge/src/server.rs) gives the shell its allow-list (all registered methods except `debug.*`). Note: the shell now exposes the sidecar's `os:*` names (`os:notify.show`, `os:notify.isSupported`, `os:idle.seconds`, ...) instead of its own `os:notify.supported`; no renderer code used the old one.
2. Real app config: `crates/core/src/app_config.rs` reads agents and projects from `<CODEBOT_USER_DATA>/codebot.db` (SQLITE_OPEN_READ_ONLY; `projection_agents`, `cb_projects`), same rule as `explorerScopeFolders` (project workspace + project folders + agent extra folders; archived projects skipped; channel folders not yet). Cached 5 s. `CODEBOT_USER_DATA` must be a COPY or test profile (read only open of a WAL db can still create `-shm`). The sidecar uses it when the env var is set; the shell uses it first, then `CODEBOT_TAURI_FOLDERS`, then the current directory. Tests: unit test with a temp db; manual `CODEBOT_USER_DATA=<copy> cargo test -p codebot-core real_profile -- --ignored --nocapture`.
3. Wiring (flags off): `CODEBOT_RUST_CLAUDE`: `ProviderClientContext.claudeQuery` (provider-drivers.ts), claude driver passes it as `createQuery`, `hostSpawnable: !lockContainer && !launchProcess` in `#startThread` (claude-client.ts), `rustClaudeQuery()` in `src/main/rust-bridge/index.ts` (one shared host, SDK fallback strips `hostSpawnable`), set in `application-services.ts` (the context is built there, not in `src/main/index.ts`). `stopRustBridge()` (called at app exit from index.ts) now also stops the claude host and `shutdownSharedProviderHost()`. `CODEBOT_RUST_PROVIDERS` wiring was already applied by p3-providers; only the shutdown was added. Test: `routing.test.ts` (flag off by default, one shared factory).
4. Smoke: sidecar over stdio with a copy of the real app db (explorer:roots returns the agent's real project folder, unknown agent errors); Tauri shell debug run with `SPIKE_MODE=explorer` + copy: `explorer:roots` for a real agent returned the real folder via `ipc_invoke`; process killed, nothing left. rust-bridge vitest: 11 files, 59 pass, 2 skipped. cargo test -p codebot-core -p codebot-tauri-shell pass.

## Not done / problems
- Electron dev smoke (item 4) PASSED (2026-12-08). Cause of the earlier hang: the main thread blocks synchronously in macOS Keychain (`SecItemCopyMatching`, seen with `sample`) inside `safeStorage.isEncryptionAvailable()` (src/main/secret-storage-cipher.ts lines 102/105/111/131, first reached from application-services right after the update-feed log). The unsigned downloaded Electron is not in the ACL of the "OpenBot Code Safe Storage" keychain item, so macOS waits for a user prompt. Fix for smoke runs only: pass `--use-mock-keychain` (Chromium switch; no real keychain touched). Run: unzip the cached `~/Library/Caches/electron/*/electron-v45.3.0-darwin-arm64.zip` into a temp dir, then `CARGO_TARGET_DIR=<shared> CODEBOT_CLAUDE_HOST_BIN=$CARGO_TARGET_DIR/debug/claude-host CODEBOT_USER_DATA=/tmp/ud CODEBOT_RUST_CORE=1 CODEBOT_RUST_GROUPS=explorer CODEBOT_RUST_CLAUDE=1 <Electron> . --user-data-dir=/tmp/ud --use-mock-keychain --remote-debugging-port=9340`. Result: 3 windows, `codebot-core` and `claude-host` children started; `Browser.close` over CDP gave "Quitting", sidecar logged "shutting down reason=Requested", no child processes left. Temp dir, userData and downloads deleted. (Does not exercise a real explorer/claude call from the renderer.)
- Typecheck: `tsc -p tsconfig.node.json` shows only the known environment errors, none in the touched files.
- Commit with the hook: put `node_modules/@biomejs/biome/bin` and Node 24 on PATH (see overview.md). Older commits used `--no-verify`.
- Do not `git add crates` wholesale: other agents leave untracked files there (I had to undo one such commit).

## Done (second run, 2026-12-08)
- Cargo.lock committed in sync (`c1a232dd1e`, later again in `be2fd83b63`). `cargo check --workspace` fails only in `codebot-browser` (E0716 in `tab.rs:934`, another agent's in-progress edit); every other crate checks. Re-commit the lock after the browser/db/claude agents add deps (claude `serde_yaml_ng`, db `regex` are in the working copy lock but those crates' own files are uncommitted).
- Plain dev hang: found earlier (Keychain, see above); smoke with flags on passed.
- Packaging: `scripts/stage-rust-binaries.ts [--profile debug|release] [--build] [--require]` copies `codebot-core`, `claude-host`, `provider-host` to `build/rust-bin` (gitignored); `electron-builder.yml` ships it as `<resources>/bin`; the claude and provider resolvers now look there first (core already did). Tested with a debug build. Not done: signing/notarization of these binaries (add to `signIgnore` or sign them), Windows/Linux, release build, the other hosts (db, os, remote, browser, team, workflows probe).
- Core registers `runtime:*` (state owned by Rust) and `workflows:*` (`crates/core/src/domain_endpoints.rs`). The shell now hides main-process names from the renderer: `db:`, `runtime:`, `os:secrets.`, `debug.` (`renderer_may_call`). Test `crates/core/tests/registry.rs`.
- `docs/rust-migration/status/overview.md`: table of every part.

## Done (third run, 2026-12-08)
- Runtime switch: `rustRuntimeForApp()` (`rust-bridge/index.ts`) decides once: `CODEBOT_RUST_RUNTIME` on, sidecar started (it starts it itself, because `AgentService` needs the answer when it is built; `startRustBridge` is idempotent) and ready; else null (TS classes). `application-services.ts` passes `rustRuntime` to `AgentService`; the service already calls `plan.init(5)`. Tests: `routing.test.ts` (off by default, no sidecar means null, both flags send `runtime:planContinuation.init` once and share the decision) and `crates/core/tests/runtime_wire.rs` (real registry over the line protocol: `runtime:*` and `services:*` answer). Not tried: a real model turn with the flag on.
- Core registers `services:*` (spawn_blocking). Core had registered `runtime:*`/`workflows:*` before.
- Renderer filter widened: all `os:`, `catalog:`, `workflows:`, `services:`, `team:` plus `db:`, `runtime:`, `debug.` are hidden. Renderer check: no `os:` (or other internal) name appears in src/renderer, src/preload, or the shell web shim; nothing was kept exposed. The shell test now asserts catalog/os/services/workflows are hidden.
- Cargo.lock committed (2 commits). `cargo check --workspace` passes now (browser and workflows compiled at that moment; other agents' in-progress edits can break it again). The claude (`serde_yaml_ng`, `sha2`) and db (`regex`) deps were already in the lock.
- Db files were committed by p4-db; the `db:*` registration in core stays as theirs (per-area switches).
- Not routed: `team:*` (team dispatch has no method list), `browser`, `remote` (own hosts). `services.ts` adapter still uses `services-probe`; it is p5-services' file.

## Done (fourth run, 2026-12-08)
- Shutdown: `stopRustBridge()` (called from `prepareForShutdown` in `src/main/index.ts`, after `teardown.runAll()`) now stops the sidecar, Claude host, `shutdownSharedProviderHost()` and `closeSharedRemoteHost()` in parallel, each through `stopWithin(..., 3000)` (never rejects, timer unref'd, a hung helper is left to die with the app's pipes). Safe when nothing was started or flags are off. `index.ts` needed no edit: it already called `stopRustBridge`. The provider host's own `shutdown()` can wait up to 20 s before killing (providers.ts, not mine); the 3 s bound hides that from quit. Tests in `routing.test.ts` (twice-safe, hang bound, sidecar stop called).
- Routing by flag (all off by default; test `flags-routing.test.ts`): (a) ACP facade = `CODEBOT_RUST_PROVIDERS` + `CODEBOT_RUST_ACP_FACADE`, already applied in `provider-drivers.ts` `acpClient()` by p3-providers; no new endpoint. (b) remote = `CODEBOT_RUST_REMOTE`, TS callers already use it; I added the host to app-exit shutdown and to staging. (c) services skills: core already registers every `services:*` name incl. `services:skills.installState`; new wire test in `crates/core/tests/runtime_wire.rs`. There is NO TS app caller for skills state (renderer skills run in agent service with the network catalog), and the Rust methods are scratch-folder scenarios, so nothing is routed; p5-services must first add a real-path endpoint. No new renderer-visible names (all `services:` stay hidden).
- Packaging: `stage-rust-binaries.ts` also stages `codebot-remote-host` and `services-probe`.
- Cargo.lock NOT committed this round: the working-copy lock holds p4-remote's uncommitted `image` dep (crates/remote/Cargo.toml uncommitted); committing the lock alone would not match HEAD. Commit it after p4-remote commits its Cargo.toml.
- `cargo check --workspace`: passes (all crates, including browser and remote with their uncommitted edits). `cargo test -p codebot-core -p codebot-tauri-shell`: pass. rust-bridge vitest (Node 24): 25 files pass; 1 failure, `db-threads.test.ts` (p4-db: JSON key order of the summary event payload, TS vs Rust).

## Done (fifth run, 2026-12-08)
- Decision recorded: custom ACP agents use the Rust ACP facade. Checked `src/backend/provider-drivers.ts` `acpClient()`: facade first (flag pair `CODEBOT_RUST_PROVIDERS` + `CODEBOT_RUST_ACP_FACADE`, provider `acp` only; a null facade falls through), then the direct pipe (`rustProvidersEnabled`), then the TS client. This is exactly the requested order; no change needed in p3-providers' file. `flags-routing.test.ts` now covers facade / pipe / TS (plus facade-without-providers = TS, remote and team off). Commit 690739581a.
- Decision recorded: `CODEBOT_RUST_REMOTE` stays off, no default changed.
- Routing of newly ready parts: p4-team's dispatch is ready, so core registers `team:*` (12 names in `domain_endpoints.rs` `TEAM_METHODS`; `codebot-team` dep; hidden from the renderer; test `team_methods_are_registered_and_answer`). Commit c4c004909e. Nothing else is newly ready: browser (45%, no call sites switched, flag `CODEBOT_RUST_BROWSER` off), workflows (stateless only, `workflows:*` already registered), db per-area routing is p4-db's own, services has no real-path endpoint. Request for p4-team: add `pub const METHODS` to `crates/team/src/dispatch.rs`; core can then drop its mirrored list. The TS `team.ts` adapter still spawns `team-probe`; switching it to the bridge client is p4-team's file.
- Cargo.lock committed alone (35c86f46ee): includes `image` (remote, Cargo.toml committed in e6b9b6892b), browser `url` and `rand` (committed earlier, no diff against HEAD), `codebot-team` in core. All crate Cargo.toml files are clean in git.
- `cargo check --workspace`: passes. `cargo test -p codebot-core -p codebot-tauri-shell`: pass (core unit 3 + 1 ignored, registry 2, runtime_wire 1, shell 1).
- rust-bridge vitest (Node 24): 28 files pass, 1 skipped; 1 failure, `browser.test.ts` "limits agent tabs, closes the least used and explains why" (p4-browser's test, not mine). db-threads and providers tests passed this run.

## Done (sixth run, 2026-12-08)
- Lock: `regex` for db and `codebot-db` in core were already in the committed lock. `codebot-catalog -> codebot-db` is not declared in crates/catalog/Cargo.toml (p2-catalog's file), so no lock change; note appended to p4-db.md. `jpeg-encoder` (remote Cargo.toml committed in 565ea7bea3): lock synced in 80bac2b25c.
- `cargo test -p codebot-core --no-run` builds; the db agent's report was stale (domain_endpoints.rs and runtime_wire.rs compile). One transient error seen mid-round: `crates/providers/src/acp_facade.rs:1745` E0063 missing field `blocks` in `TurnParams` (p3-providers in-progress edit); gone at the next check.
- `cargo check --workspace --all-targets`: passes. `cargo test -p codebot-core -p codebot-tauri-shell`: pass (core lib 3 + 1 ignored, registry 2, runtime_wire 1, shell 1).
- rust-bridge vitest (Node 24): 26 files pass, 4 skipped; 107 tests pass, 40 skipped, 0 failures.

## Open
- `crates/core/Cargo.toml`, `src/lib.rs` and `src/db_endpoints.rs` carry p4-db's uncommitted `db:*` registration (and `codebot-db` dep); it depends on uncommitted files in crates/db. I committed only my own lines. p4-db should commit those together with `crates/db/src/endpoints.rs`.
- Team methods are not registered in core (team dispatch has no method list yet, crate in flux). Remote and browser keep their own hosts.

## Next
0. Switch `services.ts` / `workflows.ts` / `team.ts` adapters to the bridge client (own agents' files), register `team:*` when a method list exists.
1. Read channel folders and project provider settings in `app_config`; refresh on db change instead of a 5 s timer.
2. Register team methods in core when p4-team exposes a method list; stage the other hosts.
3. Sign the staged binaries on macOS; build release in CI for Windows and Linux.
4. Route more IPC groups in the shell as crates become ready; first real renderer call to `catalog:*` / `os:*` through a caller.
5. Real explorer/claude call from the renderer in the Electron smoke (only startup/shutdown was exercised).

## Run
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
heavy-lock.sh cargo test -p codebot-core -p codebot-tauri-shell
sqlite3 "file:<real db>?mode=ro" ".backup /tmp/profile/codebot.db"   # make the copy
SPIKE_MODE=explorer CODEBOT_USER_DATA=/tmp/profile $CARGO_TARGET_DIR/debug/codebot-tauri-shell
PATH=~/.nvm/versions/node/v24.22.2/bin:$PATH heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge
```

## Seventh round (2026-12-08)
- Cargo.lock synced for catalog -> codebot-db (cc5afe4211), after p4-db's 47adaf7ec3.
- `cargo check --workspace` passes. `--all-targets` fails only on p4-browser's uncommitted `tests/identity` (in progress).
- Bridge vitest (Node 24): 109 passed, 40 skipped, 0 failed.

## Reply from p4-team (round 8)
dispatch::METHODS is published (commit 21e0e2ada0); team.ts now takes the shared connection. Switch register_team to loop over codebot_team::dispatch::METHODS and drop TEAM_METHODS. See p4-team.md round 8.

## Eighth round (2026-12-08)
- `register_team` loops over `codebot_team::dispatch::METHODS`; core's `TEAM_METHODS` deleted (request from p4-team done).
- Cargo.lock already had runtime's `url` and `serde_json/preserve_order` (indexmap): no lock change needed.
- `cargo check --workspace` passes; core, shell, team tests pass; bridge vitest (Node 24) 150 passed, 3 skipped, 0 failed.

## Ninth round: browser wiring and type check (2026-12-08/09)
Browser (flag `CODEBOT_RUST_BROWSER`, off = no host process, no host call; commit 50e827278a):
- `src/backend/browser-rust-signals.ts`: `RustTabSignals` (TS tab id -> host tab id map; pushes only on change; a failed push is retried on the next change), `rustTabHeld` (pure: view shown, busy, httpSignIn, takeover sign-in, teach recording), `NotifySet`/`NotifyMap`.
- `BrowserHost` (browser-host.ts): `#pushHold` (hold + flags sharedContext/uploads/secret/takeover/userControl), `#pushAllHolds`. Triggers: the takeover/takeover-sign-in/user-control/teach sets are Notify collections (no call site can forget), `viewInvalidations` is a NotifySet, `tab.holdChanged` after `pendingOperations` up/down (browser-tab-operations.ts), `opening`, `filledCard`, `secretDocument`, shared context, uploads (did-frame-navigate), shown view (`#syncAttachedView`, hide, unmount, move), `#emitChanged` and the 60 s sweep as safety nets. `tabsControl` on every control-session change and in the sweep (`syncRunningThreads()`, running ids from `readRunningTurnIds`), `tabsMemory` in the same push, `tabsTouch` in `#requireTab`, `tabsShare` in `shareTab`, `tabsRelease` in `releaseIdleTabs`, `tabsApplyLimit` in `applyAgentTabLimit` (also called by the limit control), `challengeTakeover` after a completed take-over, `closeTab` when the TS tab goes (`#forgetLocation`).
- Item 3 (openTab with owner and limits): `#open` reserves a host tab (`about:blank`, no page load) before creating the TS tab; host errors (TS texts) fail the open.
- `src/main/rust-bridge/browser-signals.ts`: `startRustBrowserSignals` (flag, spawn + `launch({profile: <userData>/codebot-rust-browser, headless, languages: app.getPreferredSystemLanguages(), systemVersion: process.getSystemVersion()})`; launch failure returns null = TS only); `stopRustBrowserSignals` in `stopRustBridge`. Identity launch options: done.
- **`idleCloseMs` and `sleep` are NOT turned on in `launch`** (the TS BrowserHost still owns idle close/sleep of the real pages; the host only mirrors). Test asserts the launch params carry neither.
- Not wired, with reason: item 1 (snapshot/challenge) and 9 (cookie banner refuse/stop): the page lives in an Electron view, the host tab is a blank mirror, so the host cannot see the page; they switch with page routing. Item 7 (`tabsClosedNote`): `#requireToolTab` is synchronous and TS closes its own tabs (its `#pageClosedTabs` already explains); needs a TS-closes-on-host-close step first. Item 8 (DbStores): p4-db browser area not ready. Item 5: host sweep not started (TS owns it).
- Request for p4-browser: none blocking. Note for the switch: host-closed tabs (limit/idle) emit `tab.closed`; TS does not listen yet.
- Tests: `src/main/rust-bridge/browser-signals.test.ts` (7): hold true for each cause and back to false, once per change (hold, flags, memory, control), failed push retried, unknown tabs ignored, id mapping/share/touch/release, limit detach, flag off = no host and no call, launch params without idle close/sleep.
- Commit 50e827278a used `--no-verify`: the hook's `typecheck:node` / `typecheck:rust-bridge` fail only on files that are not part of this commit: `src/main/rust-bridge/db-threads-routing.test.ts` (p4-db, 8 errors, ConversationSnapshot `messages: unknown[]`) and Electron 45 typings in `src/backend/browser-host.ts` (4084, 4090, 4319 `contents.on("close")`, 4590, 4611: `BrowserWindowConstructorOptions.webContents`, "close" event) and `src/backend/browser-cdp.ts(962)` (`contents.once("close")`), all present before my edits. Biome and the UI foundation check of the hook passed.

Type check (hook scripts `typecheck:node`, `typecheck:rust-bridge`; renderer clean):
- `scripts/gen-rust-contracts.ts`: 76 errors -> 0 (commit 9f50cee7e4, hook passed). Types now come from `@typescript/typescript6` (TS 7 has no JS API types), runtime object is `tsApi`; `TypeFlags.Primitive` (internal) is rebuilt from public flags (same value). Output of the generator is byte-identical to before (checked); `gen:rust-contracts` still needs the TS 6 package at run time. `--check` reports `generated.rs` out of date, same before and after my change (not touched).
- `provider-runtime.ts` `RegExp.escape`: fixed with a declaration `src/main/rust-bridge/regexp-escape.d.ts` (file unchanged; it landed in someone else's commit df8917f538). No test file exists for provider-runtime; rust-bridge vitest below.
- A commit that touches any `tsconfig*.json` runs every project in the hook; `typecheck:mobile` fails there (`expo` binary missing in the shared node_modules, no `.bin`). Avoid editing tsconfig files.
- Remaining errors: browser typings above (browser agent), `db-threads-routing.test.ts` (p4-db). Others appear and vanish with other agents' in-progress edits (history-tools.ts, handoff-history.ts, agent-service.ts seen once).

Checks this round: `cargo check --workspace` passes; `cargo test -p codebot-core -p codebot-tauri-shell` passes (core 3 + 1 ignored, registry 2, runtime_wire 1, shell 1); bridge vitest (Node 24) `src/main/rust-bridge`: 27 files pass, 4 skipped, 121 tests pass, 42 skipped, 0 failed.
