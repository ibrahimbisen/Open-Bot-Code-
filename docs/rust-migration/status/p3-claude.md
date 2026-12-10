# p3-claude status

Branch `rust-rewrite`. Everything is behind `CODEBOT_RUST_CLAUDE` (off). Nothing in `src/main/index.ts` or `rust-bridge/index.ts` was changed.

## Done
1. **Live control messages** (haiku, tiny prompts, CLI 2.1.336): `compaction`, `elicitation` (real MCP stdio server), `set_model`, `set_permission_mode` recorded with the TS SDK as goldens and re-run with the Rust client (`claude-probe run <name>` then `compare`: all four `match`). They also replay in `cargo test` (13 replay scenarios). Doc: `claude-control-protocol.md`.
2. **Same flags/env/settings as TS.**
   - `spawn_plan.rs` (port of the SDK `Options` to command line, env, `initialize`), `agent_env.rs` (`claudeAgentEnvironment`: prompt cache 1h, compact window, `CLAUDE_CODE_SUBAGENT_MODEL/EFFORT` defaults; plus the `#startThread` env: client labels, `MCP_TIMEOUT`, `MCP_CONNECTION_NONBLOCKING`, `CLAUDE_CODE_TERMINAL_MCP_TOOLS`, ...), `lock.rs` (sandbox JSON: `claudeWorkspaceSandbox`, `claudeLockSandbox`, personal/strict folders, temp paths).
   - Diff tests (vitest, node 24): `claude-spawn.test.ts` runs the real SDK with a fake process for 5 configurations (plain, resume + workspace sandbox + hooks + plugins, folder lock sandbox, profile generation with json schema, in-process MCP + settings) and compares command, args, cwd, env and the `initialize` body with `claude:plan`; also compares the lock sandbox with `claudeLockSandbox`. `claude-env.test.ts` builds the real Claude driver with a stub client and compares `claudeAgentEnvironment` for 5 cases. All 10 pass.
3. **In-process MCP over the control channel**, generic: the host forwards every `mcp_message` of a listed server (`mcpForward`) to the app (event `claude:callback`, kind `mcp_message`); the app answers with the MCP SDK `McpServer` it already has (`InProcessMcpPeer`, same as `createSdkMcpServer`). Second form: `mcpServers` with tool lists, host answers `initialize`/`tools/list` and forwards `tools/call` (kind `mcp_tool`). Tested with a real `createSdkMcpServer` (`claude-host.test.ts`).
4. **Real client**: `src/main/rust-bridge/claude.ts` keeps the probe runner and adds `createRustClaudeQueryFactory` / `rustClaudeQueryFactory` (drop-in `createQuery`: implements the `ClaudeQuery` the agent runtime uses: iterator, interrupt, setModel, setPermissionMode, applyFlagSettings, getContextUsage, initializationResult, supportedModels/Commands, mcpServerStatus, usage, close; canUseTool, hooks, onElicitation, MCP; host crash ends iterators with an error so the app restarts the query). New binary `claude-host` (sidecar on the bridge protocol, `bridge::sidecar::run`). Live check: one haiku turn through the host works (`CLAUDE_LIVE=1`).

5. **Slash commands, sessions, context categories** (`crates/claude/src/slash.rs`): `decodeClaudeSlashCommands`, `claudeSlashCommandNames`, the session fold (`foldClaudeInitialization/CommandList/InitMessage`, `claudeSessionReport` with its dedupe signature), `readClaudeCustomCommands` (skills + commands, YAML front matter via `serde_yaml_ng`), `claudeContextCategories`, and the folder session reader `readSessionFolder` (what `listClaudeSessions` does when the config dir is not the SDK one). Golden: `crates/claude/tests/fixtures/slash.json` recorded from the TS code by `src/main/rust-bridge/claude-slash.test.ts` (`RECORD_CLAUDE_SLASH=1` rewrites it; otherwise the test fails if TS drifts). Rust side: `cargo test -p codebot-claude --test slash` (5 tests).
6. **History, pure part** (`history.rs`): `historyFragments` (messages to turn fragments, both `items: full` and `none`), message text/thinking/tool helpers, `claudeTaskTurnId` (SHA-256), `isClaudeNoResponsePlaceholder`, the transcript predicates (interrupt marker, compaction summary, local command, task notification, turn-context block). Golden `tests/fixtures/history.json` from `claude-history.test.ts` (`RECORD_CLAUDE_HISTORY=1`). `cargo test --test history` (2 tests).
7. **Windows spawn**: the host starts the CLI with `CREATE_NO_WINDOW` and kills the tree with `taskkill /T /F` (`client.rs`). Written for Windows but only compiled on macOS here (no Windows target installed): untested. `.cmd` shims go through std's batch-file handling.
8. **Real-client options diff** (old item 4): no source change was needed. `ClaudeAgentClient` already takes the query factory as its 2nd constructor argument, so `claude-spawn.test.ts` case 6 builds the real client with a recording factory, runs `thread/start` for 3 configurations (plain, workspace-only with excluded folder, profile generation) and diffs the captured options (SDK command line/env/initialize vs `claude:plan`). Passes.
9. Lint: the style-plugin errors in `claude.ts` and the claude tests are suppressed with reasons; biome is clean on my files.
10. Wiring (flag in `provider-drivers.ts`, `hostSpawnable`, `rustClaudeQuery` in `rust-bridge/index.ts`) was applied by p4-core (commit 5776b18cde).

## Not done / next (in order)
1. **Transcript scan**: ported (CLIENT, 957eb1d2e), `src/history_scan.rs` (`scan_claude_history`, same index file and
   schema as `claude-history.ts`). Test `tests/history_scan.rs`: 14 scenarios recorded from the real
   `claudeHistoryReader` (`tests/ts/record-history-scan.ts`). Not yet called by the host or the facade: the caller
   gives the bridged tool names (`codebot_runtime::tool_catalog::claude_bridged_tool_name`) and runs it on a blocking
   thread. Differences: byte offsets after a non-UTF-8 line; `dev`/`ino` are 0 on Windows.
2. `claudeAccountEnvironment` (account stores), `claudeFlagSettings`, `writeClaudeFlagSettings`, MCP config file writing stay in TS on purpose: they read app state (account stores, settings files) and feed the options that the adapter sends to the host. The host gets the result in `options.env`/`settings` and treats it like the SDK (checked, see the eighth run). The folder-lock PreToolUse hooks (`claudeLockHooks`) stay in TS on purpose (forwarded as `hook_callback`).
3. Not ported (small, app state): `ClaudeSessionAliases` (aliases file), `claude-command-plugins.ts` (plugin symlink dirs), `claude-command-probe.ts` (probe options), `claude-stored-sign-in.ts`, `claude-session-resume.ts` (needs the thread DB).
4. SDK `listSessions` parts that are not ported (see the eighth run): the ancestor walk for network shares reached through symbolic links, `Date.parse` of a date-time with no zone (local time; gives no `createdAt` here), lone UTF-16 surrogates in JSON strings (U+FFFD here).
5. SDK version drift: `spawn_plan.rs` and `sessions.rs` are ports of SDK 0.3.309; rerun `claude-spawn.test.ts` and `claude-sessions.test.ts` when the SDK is bumped.
6. Windows: the code compiles for `x86_64-pc-windows-msvc` (`cargo check`), but it did not run on Windows.

## Wiring patch
Nothing left to apply for the Claude client (see Done 10). To use the ported slash/history modules from the app later they need new host methods (`claude:slash*`, `claude:history*`) in `bin/claude-host.rs`, which no TS caller uses yet.

## New deps
`crates/claude/Cargo.toml` gained `serde_yaml_ng = "0.10"` and `sha2 = "0.10"` (both already in Cargo.lock for other crates; only the `codebot-claude` dependency list in the lock needs refreshing: p4-core). Note: `~/.cargo` had no cached `tempfile`/`rustix`, so I ran cargo without `--offline` once (downloads from the registry only).

## Problems
- `node:sqlite` missing in node 20: run vitest with node 24 (`~/.nvm/versions/node/v24.22.2/bin`).
- `serde_json` sorts object keys, so the options go to the host as a JSON string (`optionsJson`) to keep the key order that shows in the command line.
- Process-group kill uses the `kill` command (no `unsafe` allowed in the workspace).

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
L=/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh
$L cargo test -p codebot-claude && $L cargo build -p codebot-claude --bins
export CODEBOT_CLAUDE_HOST_BIN=$CARGO_TARGET_DIR/debug/claude-host
export PATH=$HOME/.nvm/versions/node/v24.22.2/bin:$PATH
$L node node_modules/vitest/vitest.mjs run src/main/rust-bridge/claude          # needs the binaries above (20 pass, 1 live skipped)
CLAUDE_LIVE=1 CLAUDE_BIN=$HOME/.local/bin/claude $L node node_modules/vitest/vitest.mjs run src/main/rust-bridge/claude-host.test.ts   # tiny haiku turn
```

## Eighth run (CLIENT stream): launch, slash listings, account env

Flag `CODEBOT_RUST_CLAUDE` stays off by default. The TS path is unchanged when it is off.

Done:
1. Launch: the host starts every query itself. `launch.rs` ports `cliSpawnTarget` (Windows `.cmd`/`.bat` through `cmd.exe`, quoting like Node) and `containerExecTarget` (lock containers, `hostLaunch.container`); endpoint `claude:launch`. `process.rs` starts the child (Windows: `CREATE_NO_WINDOW`, tree kill), keeps the stderr tail (split UTF-8 safe) and gives the SDK exit errors (code, signal). The adapter no longer sends container or launcher queries to the SDK (`hostSpawnable` is gone). Tests: `claude-spawn.test.ts` cases 7 and 8 (host process equals `cliSpawnTarget`/`containerExecTarget` for all platforms and ComSpec values), `tests/process.rs`, `claude-host.test.ts` crash parity (exit error text and fields equal the SDK).
2. Windows: `cargo check -p codebot-claude --target x86_64-pc-windows-msvc` is clean.
3. Slash listings, exact:
   - `sessions.rs` is a port of the SDK `listSessions` (SDK 0.3.309, `includeWorktrees: false`, files under `<config>/projects`): folder names (sanitized path per UTF-16 unit, more than 200 characters gets the CLI hash, `CLAUDE_CODE_PROJECT_DIR_NAME` when `CLAUDE_CONFIG_DIR` is set, other folders with the same 200-character prefix when a session in them ran in the project), sort and paging, head/tail reads of 64 KiB (no symbolic links), `continued-in` sessions, `custom-title.json`, title fields, first prompt rules (commands, bash input, pasted blocks, media), relocated and moved sessions, tags, dates.
   - Golden from the real SDK: `crates/claude/tests/fixtures/sdk-sessions.json` (51 files, 6 runs, recorded by `src/main/rust-bridge/claude-sessions.test.ts`, `RECORD_CLAUDE_SESSIONS=1` rewrites it). `cargo test --test sdk_sessions` replays it (SDK rows and the app rows of `listClaudeSessions`). The scratch path is padded to 150 bytes in both tests, so file sizes match on any machine.
   - Custom command order: ICU collation (`icu_collator`), the same as V8 `localeCompare`; the host gets the app's default locale. New golden case with punctuation, digits, accents and case in `slash.json`.
   - Host endpoints `claude:customListing` and `claude:sessions.list` (listed in `claude-control-protocol.md`).
   - TS call sites: `ClaudeAgentClient` asks the host for `SLASH_COMMANDS_CUSTOM_METHOD` and `CLAUDE_SESSIONS_LIST_METHOD` when its query factory is the Rust one (`claudeHostListings`/`withClaudeHostListings` in `claude.ts`). The SDK `listSessions` env (`CLAUDE_CONFIG_DIR`, home, `CLAUDE_CODE_PROJECT_DIR_NAME`) is read from the app process per request. Test: `claude-sessions.test.ts` compares host and TS answers through two real `ClaudeAgentClient`s.
4. Account env: `claude-spawn.test.ts` case 6 also builds options with an account environment (config folder, gateway URL and token, `NODE_OPTIONS`, subagent model); the CLI command, env and `initialize` through the host equal the SDK ones.
5. Docs: the host endpoint list moved from the top of `host.rs` to `claude-control-protocol.md` (the repo rule forbids new code comments; comments added in this stream were removed).

Requests (written in `integration-health.md`):
- CORE2: `rustClaudeQuery` in `rust-bridge/index.ts` still passes a `fallback` that never runs (no `shouldFallback`) and its doc text says that containers, launchers and Windows go to the SDK. Remove the `fallback` (and the text); then this stream removes `fallback`/`shouldFallback` from `RustClaudeFactoryOptions`.
  Served by CORE (see `integration-health.md` "Served"). Done in this stream after that: `RustClaudeFactoryOptions` has no `fallback`/`shouldFallback` now, and the factory always uses the host (`claude.ts`).
- CORE2: Cargo.lock: `codebot-claude` now depends on `regex`, `unicode-normalization`, `icu_collator`, `icu_locale_core` (all in the lock already).

Tests (this run):
```
export CARGO_TARGET_DIR=$HOME/Developer/.cargo-target-obc PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
L=~/Developer/heavy-lock.sh
$L cargo test -p codebot-claude --offline        # all test targets pass (lib 18 tests, sdk_sessions 2, slash 5)
$L cargo build -p codebot-claude --bins --offline
export CODEBOT_CLAUDE_HOST_BIN=$CARGO_TARGET_DIR/debug/claude-host CODEBOT_CLAUDE_PROBE_BIN=$CARGO_TARGET_DIR/debug/claude-probe
$L node node_modules/vitest/vitest.mjs run src/main/rust-bridge/claude-sessions.test.ts src/main/rust-bridge/claude-slash.test.ts src/main/rust-bridge/claude-spawn.test.ts src/main/rust-bridge/claude-host.test.ts
```


After the resume (same run):
- Clippy (Rust 1.97) found 7 warnings in this crate: `collapsible_if` with let chains (`history.rs`, `slash.rs`), `collapsible_match` (`slash.rs`), `filter_next` and `while_let_loop` (`sessions.rs`). They are fixed, and the behaviour does not change. `cargo clippy -p codebot-claude --offline --all-targets` now shows no warning in the crate.
- Other streams changed this crate in this run, and the tests pass with their changes. REV-RT reads CLI and transcript lines like `JSON.parse` (`protocol.rs`, `sessions.rs` `json_line`, `client.rs`, `slash.rs`). The sidecar stream added `tests/sidecar_signals.rs`.
- Tests: `cargo test -p codebot-claude --offline` = 58 passed (lib 20, guard 5, history 2, live 1, process 8, replay 13, sdk_sessions 2, sidecar_signals 2, slash 5). `cargo check -p codebot-claude --offline --target x86_64-pc-windows-msvc` is clean. The bridge vitest run is in `p3-providers.md` (eighth run).
