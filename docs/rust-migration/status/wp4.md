# WP4 status: Claude stream-json client (crate `claude`)

Stopped at the time limit. Code is in `crates/claude`; compiles; 15 tests pass (5 guard, 9 golden replay, 1 live gated); clippy has 6 style warnings (collapsible if), no errors. One live run of all 10 scenarios (haiku, CLI 2.1.336): 9 wire traces match the goldens by milestones, session_list returns the same fields as the SDK. Nothing is left in the old repo.

## Done
- `protocol.rs`: framing, known-subtype lists, unknown control request guard, CLI version list.
- `client.rs`: `ClaudeSession` (spawn, initialize with hooks and SDK MCP manifests, user turns, request/response table, can_use_tool, hook_callback, mcp_message, elicitation, cancel, interrupt, set_model, set_permission_mode, get_context_usage, apply_flag_settings, strict mode, stderr tail, wire trace sink).
- `mcp.rs`: in-process MCP server over `mcp_message` (initialize, tools/list, tools/call).
- `sessions.rs`: session listing from jsonl. `normalize.rs`: trace to milestones. `replay.rs`: fake CLI replaying golden traces.
- `scenarios.rs` + bin `claude-probe`: the 10 scenarios (`run`, `compare`).
- Golden traces from the TS SDK on CLI 2.1.336 (`golden/traces`, recorder in `golden/recorder`).
- `src/main/rust-bridge/claude.ts` (flag `CODEBOT_RUST_CLAUDE`, off; probe runner). Doc: `claude-control-protocol.md`.

## Next (ordered)
1. Fix the 6 clippy warnings; compare session_list output field by field with `listSessions` on a bigger project dir.
2. Sandbox and lock port (`src/backend/lock/*`, `claude-workspace-sandbox.ts`): settings builder (`sandbox` JSON for `--settings`), PreToolUse lock hook, container spawn. NOT started.
3. `rmcp` loopback server (stdio/HTTP) for `--mcp-config`; not started (the in-process route covers the golden scenario).
4. Port the rest of `claude-client.ts` behaviour: plan mode/ExitPlanMode, AskUserQuestion, elicitation live test, compaction (`/compact`, `compact_boundary`), usage accounting, restart on crash, stall limits, process-group kill, launcher/container spawn, env building, `claude-history.ts` parsing.
5. Session list: compare with SDK output on a larger real project dir; long-path hash suffix.
6. Windows spawn (`.cmd` shims, process tree kill) as in WP3 `process.rs`.

## Open problems
- Model output is nondeterministic, so comparison is by milestones (tool names, permission decisions, hook decisions, result subtype), not full text.
- Compaction, elicitation, set_model/permission_mode were not exercised live.
- The recorded SDK (0.3.309) is older than the CLI (2.1.336), which is the combination the app ships today.

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/wp4
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-claude
CLAUDE_LIVE=1 /Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-claude --test live   # costs tokens (haiku)
CODEBOT_ROOT=<old repo with node_modules> node crates/claude/golden/recorder/record.mjs all /tmp/out   # re-record with the TS SDK
```
