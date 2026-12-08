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

## Not done / next (in order)
1. Windows spawn for the host (`.cmd` shims, tree kill) and the container/launcher spawn (`spawnClaudeInContainer`, `spawnClaudeThroughLauncher`): TS fallback covers them today.
2. `claudeAccountEnvironment` (account stores) and `claudeFlagSettings`, `writeClaudeFlagSettings`, MCP config file writing stay in TS; they feed the options the adapter serializes. Port them when the account stores move to Rust.
3. The folder-lock PreToolUse hooks (`claudeLockHooks`) stay in TS on purpose (forwarded as `hook_callback`).
4. Run the 5-configuration diff against the real `ClaudeAgentClient` options (needs a test seam in `#startThread`); today the options are built by hand with the same exported helpers.
5. Lint: 2 style plugin errors in `claude.ts`, 4 in the tests (`unknown` return types); the pre-commit hook needs `biome` on PATH.
6. SDK version drift: `spawn_plan.rs` is a port of SDK 0.3.309; rerun `claude-spawn.test.ts` when the SDK is bumped.

## Problems
- `node:sqlite` missing in node 20: run vitest with node 24 (`~/.nvm/versions/node/v24.22.2/bin`).
- `serde_json` sorts object keys, so the options go to the host as a JSON string (`optionsJson`) to keep the key order that shows in the command line.
- Process-group kill uses the `kill` command (no `unsafe` allowed in the workspace).

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p3-claude CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
L=/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh
$L cargo test -p codebot-claude && $L cargo build -p codebot-claude --bins
export PATH=$HOME/.nvm/versions/node/v24.22.2/bin:$PATH
$L node node_modules/vitest/vitest.mjs run src/main/rust-bridge/claude          # needs the binaries above
CLAUDE_LIVE=1 CLAUDE_BIN=$HOME/.local/bin/claude $L node node_modules/vitest/vitest.mjs run src/main/rust-bridge/claude-host.test.ts   # tiny haiku turn
```
