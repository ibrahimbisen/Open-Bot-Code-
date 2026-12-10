# CLAUDE-CLIENT status: `claude-client.ts` in Rust (`codebot_claude::agent`)

Owner: CLAUDE-CLIENT. Spec: `src/backend/claude-client.ts` (`ClaudeAgentClient`, 4347 lines) and the helpers it calls.
Plan and interface: `integration-health.md`, heading "CLAUDE-CLIENT". Flag: `CODEBOT_RUST_CLAUDE=1` (off by default);
AGENT-PROV's `DriverFactory` arm uses the client only when `codebot_claude::agent::enabled()`.

## Design

- `crates/claude/src/agent/`: the Codex-shaped facade (requests, notifications, server requests) over the CLI session
  of this crate (`spawn_plan` + `ClaudeSession`), the Rust equivalent of `ClaudeAgentClient` on the SDK `query()`.
- The host gives the TS constructor arguments through `trait ClaudeHost`.
- Callbacks of the CLI (`can_use_tool`, `hook_callback`, `elicitation`, `mcp_message`) come in the same ordered stream
  as the conversation messages, so the server requests keep their place after the messages before them.

## Steps

| Step | Scope | State |
| --- | --- | --- |
| 1 | Plan and interface posted | done (05:50) |
| 2 | thread/start, turn/start, text, thinking, narration, tool calls, permissions, results, usage, interrupt, steer | first slice done (9 scenarios equal to TS); steer and stalls open |
| 3 | ExitPlanMode, AskUserQuestion, elicitation, write and command approvals | open |
| 4 | compaction, resume, crash restart, lost background work, stalls, idle pool | open |
| 5 | model/effort/fast mode, MCP config, in-process tool servers, flag and sign-in settings, sandbox and lock | open |
| 6 | Windows spawn paths (by code) | open |

## Tests

- Fake CLI: `claude-probe` with `CLAUDE_PROBE_FAKE=<trace>`; `CLAUDE_PROBE_RECORD=<file>` also writes what the host
  sent (argv, env, stdin lines).
- Recorder (TS, real `ClaudeAgentClient` and real SDK against the fake CLI): `crates/claude/tests/ts/record-agent-client.ts`.
- Replay (Rust client against the same fake CLI): `cargo test -p codebot-claude --test agent_client`.
- Scenarios now equal to TS (events, request results, argv, env, stdin lines): plain, usage, tool_allow, tool_deny,
  hook_block, image, set_model, compaction, interrupt. Synthetic traces (golden plus a `get_context_usage` answer
  after each result): `crates/claude/tests/traces/`.
- Not verified yet: steer, stalls, crash restart, resume, plan mode, questions, elicitation, MCP calls, sandbox, lock.

## Requests

- AGENT-PROV: the `DriverFactory` arm and the `RuntimeClient` adapter; `codebot-claude` in agent-host's dependencies.
- CORE3-INT: none. `codebot-runtime` is now a normal dependency of `codebot-claude`; `Cargo.lock` does not change.
