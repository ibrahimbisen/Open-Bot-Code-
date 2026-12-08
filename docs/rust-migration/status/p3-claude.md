# p3-claude status

Branch `rust-rewrite`. Everything is behind `CODEBOT_RUST_CLAUDE` (off). Nothing in `src/main/index.ts` or `rust-bridge/index.ts` was changed.

## Done
1. **Live control messages** (haiku, tiny prompts, CLI 2.1.336): `compaction`, `elicitation` (real MCP stdio server), `set_model`, `set_permission_mode` recorded with the TS SDK as goldens and re-run with the Rust client (`claude-probe run <name>` then `compare`: all four `match`). They also replay in `cargo test` (13 replay scenarios). Doc: `claude-control-protocol.md`.
2. **Same flags/env/settings as TS.**
   - `spawn_plan.rs` (port of the SDK `Options` to command line, env, `initialize`), `agent_env.rs` (`claudeAgentEnvironment`: prompt cache 1h, compact window, `CLAUDE_CODE_SUBAGENT_MODEL/EFFORT` defaults; plus the `#startThread` env: client labels, `MCP_TIMEOUT`, `MCP_CONNECTION_NONBLOCKING`, `CLAUDE_CODE_TERMINAL_MCP_TOOLS`, ...), `lock.rs` (sandbox JSON: `claudeWorkspaceSandbox`, `claudeLockSandbox`, personal/strict folders, temp paths).
   - Diff tests (vitest, node 24): `claude-spawn.test.ts` runs the real SDK with a fake process for 5 configurations (plain, resume + workspace sandbox + hooks + plugins, folder lock sandbox, profile generation with json schema, in-process MCP + settings) and compares command, args, cwd, env and the `initialize` body with `claude:plan`; also compares the lock sandbox with `claudeLockSandbox`. `claude-env.test.ts` builds the real Claude driver with a stub client and compares `claudeAgentEnvironment` for 5 cases. All 10 pass.
3. **In-process MCP over the control channel**, generic: the host forwards every `mcp_message` of a listed server (`mcpForward`) to the app (event `claude:callback`, kind `mcp_message`); the app answers with the MCP SDK `McpServer` it already has (`InProcessMcpPeer`, same as `createSdkMcpServer`). Second form: `mcpServers` with tool lists, host answers `initialize`/`tools/list` and forwards `tools/call` (kind `mcp_tool`). Tested with a real `createSdkMcpServer` (`claude-host.test.ts`).
4. **Real client**: `src/main/rust-bridge/claude.ts` keeps the probe runner and adds `createRustClaudeQueryFactory` / `rustClaudeQueryFactory` (drop-in `createQuery`: implements the `ClaudeQuery` the agent runtime uses: iterator, interrupt, setModel, setPermissionMode, applyFlagSettings, getContextUsage, initializationResult, supportedModels/Commands, mcpServerStatus, usage, close; canUseTool, hooks, onElicitation, MCP; host crash ends iterators with an error so the app restarts the query). New binary `claude-host` (sidecar on the bridge protocol, `bridge::sidecar::run`). Live check: one haiku turn through the host works (`CLAUDE_LIVE=1`).

## Wiring patch (not applied: files are not mine)
```diff
--- a/src/backend/provider-drivers.ts   (interface ProviderClientContext)
+  readonly claudeQuery?: ConstructorParameters<typeof ClaudeAgentClient>[1];
--- a/src/backend/provider-drivers.ts   (claude driver createClient)
-        cli,
-        undefined,
+        cli,
+        context.claudeQuery,
--- a/src/backend/claude-client.ts      (the createQuery call in #startThread, options object)
+          hostSpawnable: !lockContainer && !this.#launchProcess,
--- a/src/main/index.ts                 (where the ProviderClientContext is built)
+import { rustClaudeQueryFactory } from "./rust-bridge/claude";
+import { query } from "@anthropic-ai/claude-agent-sdk";
+  claudeQuery: rustClaudeQueryFactory(process.env, { fallback: query }),   // undefined when the flag is off
```
`hostSpawnable: false` (container or launcher) and Windows make the factory call the SDK `query` instead. Also add `claude-host` to the sidecar packaging next to `codebot-core`, and set `CODEBOT_CLAUDE_HOST_BIN` in dev.

5. **Slash commands, sessions, context categories** (`crates/claude/src/slash.rs`): `decodeClaudeSlashCommands`, `claudeSlashCommandNames`, the session fold (`foldClaudeInitialization/CommandList/InitMessage`, `claudeSessionReport` with its dedupe signature), `readClaudeCustomCommands` (skills + commands, YAML front matter via `serde_yaml_ng`), `claudeContextCategories`, and the folder session reader `readSessionFolder` (what `listClaudeSessions` does when the config dir is not the SDK one). Golden: `crates/claude/tests/fixtures/slash.json` recorded from the TS code by `src/main/rust-bridge/claude-slash.test.ts` (`RECORD_CLAUDE_SLASH=1` rewrites it; otherwise the test fails if TS drifts). Rust side: `cargo test -p codebot-claude --test slash` (5 tests).
6. **History, pure part** (`history.rs`): `historyFragments` (messages to turn fragments, both `items: full` and `none`), message text/thinking/tool helpers, `claudeTaskTurnId` (SHA-256), `isClaudeNoResponsePlaceholder`, the transcript predicates (interrupt marker, compaction summary, local command, task notification, turn-context block). Golden `tests/fixtures/history.json` from `claude-history.test.ts` (`RECORD_CLAUDE_HISTORY=1`). `cargo test --test history` (2 tests).
7. **Windows spawn**: the host starts the CLI with `CREATE_NO_WINDOW` and kills the tree with `taskkill /T /F` (`client.rs`). Written for Windows but only compiled on macOS here (no Windows target installed): untested. `.cmd` shims go through std's batch-file handling.
8. **Real-client options diff** (old item 4): no source change was needed. `ClaudeAgentClient` already takes the query factory as its 2nd constructor argument, so `claude-spawn.test.ts` case 6 builds the real client with a recording factory, runs `thread/start` for 3 configurations (plain, workspace-only with excluded folder, profile generation) and diffs the captured options (SDK command line/env/initialize vs `claude:plan`). Passes.
9. Lint: the style-plugin errors in `claude.ts` and the claude tests are suppressed with reasons; biome is clean on my files.
10. Wiring (flag in `provider-drivers.ts`, `hostSpawnable`, `rustClaudeQuery` in `rust-bridge/index.ts`) was applied by p4-core (commit 5776b18cde).

## Not done / next (in order)
1. **Transcript scan** (`claudeHistoryReader`, `scanClaudeHistory`, `emitTurnFragments`, `selectConversation`, `populateTurnMetadata`, `resume` points): the SQLite-indexed incremental reader of `<config>/projects/*/<id>.jsonl` (about 800 lines of claude-history.ts, needs `rusqlite`/db crate access and the tool-call item shapes). Only the pure message->fragment conversion is ported. The TS keeps working; port it when the DB crate exposes a plain SQLite handle for temp index files.
2. Container spawn (`spawnClaudeInContainer`) and launcher spawn (`spawnClaudeThroughLauncher`): TS fallback via `hostSpawnable: false`.
3. `claudeAccountEnvironment` (account stores), `claudeFlagSettings`, `writeClaudeFlagSettings`, MCP config file writing stay in TS; they feed the options the adapter serializes. Port when the account stores move to Rust. The folder-lock PreToolUse hooks (`claudeLockHooks`) stay in TS on purpose (forwarded as `hook_callback`).
4. Not ported (small, app state): `ClaudeSessionAliases` (aliases file), `claude-command-plugins.ts` (plugin symlink dirs), `claude-command-probe.ts` (probe options), `claude-stored-sign-in.ts`, `claude-session-resume.ts` (needs the thread DB). The SDK `listSessions` path of `listClaudeSessions` is covered by `sessions.rs` only approximately (no golden against the SDK).
5. Custom-command folder order uses an approximate `localeCompare` (case-insensitive, punctuation < digits < letters); differs from ICU only for unusual names. Paths over 200 chars (CLI hashes the folder name) not handled in `project_dir_name`.
6. SDK version drift: `spawn_plan.rs` is a port of SDK 0.3.309; rerun `claude-spawn.test.ts` when the SDK is bumped.
7. Windows code path untested (see Done 7).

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
