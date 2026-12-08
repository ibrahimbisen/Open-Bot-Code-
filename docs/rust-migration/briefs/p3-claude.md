# Brief p3-claude (resume)
Read docs/rust-migration/status/wp4.md, claude-control-protocol.md, status/p2-integration.md, status/p3-core.md.
A first run was stopped by a session restart; its partial work is committed as 52b8633bb2 (crates/claude changes, golden/recorder/elicit-server.mjs). Continue from there.
Package: finish the Rust Claude client (crates/claude) and make it usable by the app.
1. Live-verify the control messages never run live: compaction, elicitation, set_model, set_permission_mode (haiku only, tiny prompts, few runs) and add goldens.
2. Port the sandbox/lock settings (src/backend/lock/ or wherever; see .claude/codebase/providers.md "Locked mode") and the env the app passes to Claude (provider-drivers.ts claudeAgentEnvironment: prompt cache TTL, compact window, CLAUDE_CODE_SUBAGENT_MODEL/EFFORT defaults, etc.) so a Rust-launched session gets the same CLI flags/env/settings as TS; add a test that diffs TS vs Rust spawn command+env for 5 agent configurations.
3. In-process MCP over the control channel (like createSdkMcpServer), generic so TS registers tool handlers that Rust forwards back to TS for execution.
4. Replace the probe-only adapter src/main/rust-bridge/claude.ts with a real client implementing the interface the TS ClaudeClient exposes to the agent runtime, behind CODEBOT_RUST_CLAUDE (off). Do NOT edit src/main/index.ts or src/main/rust-bridge/index.ts; write any needed wiring patch into your status file.
