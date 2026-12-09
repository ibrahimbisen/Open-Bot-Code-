# Claude CLI stream-json control protocol (as used by codebot-claude)

Verified on: Claude Code CLI **2.1.336** (installed at `~/.local/bin/claude`), model alias `haiku`, 2026-12-08.
Reference implementation: `@anthropic-ai/claude-agent-sdk` 0.3.309 (its `claudeCodeVersion` is 2.1.309; the app's bundled CLI may differ, so every CLI version must be re-verified, see "Version guard").
Source of truth for the wire: golden traces in `crates/claude/golden/traces/*.jsonl`, recorded by `crates/claude/golden/recorder/record.mjs` (TS SDK driving the real CLI, both directions teed). Typings: `node_modules/@anthropic-ai/claude-agent-sdk/sdk.d.ts` (`SDKControl*Request`).

## Transport
`claude --output-format stream-json --verbose --input-format stream-json [flags]`. One JSON object per line on stdin (host to CLI) and stdout (CLI to host). stderr is diagnostics only.
Flags used (same order as the SDK): `--max-turns=N --model=M [--resume=ID] [--permission-prompt-tool=stdio] --tools=A,B (empty = none) --setting-sources=user,project --strict-mcp-config [--mcp-config=F] [--settings=F|JSON] --permission-mode=default --include-partial-messages [--session-id=ID] [--no-session-persistence]`.
`--permission-prompt-tool=stdio` is what makes the CLI send `can_use_tool` control requests; the SDK adds it only when a permission callback exists.

## Host to CLI messages
- User turn: `{"type":"user","message":{"role":"user","content":<string | blocks>},"parent_tool_use_id":null,"session_id":""}`. Image input: content blocks `{"type":"image","source":{"type":"base64","media_type":"image/png","data":...}}` plus text blocks.
- Control request: `{"request_id":"<id>","type":"control_request","request":{"subtype":...}}`; answered by exactly one `control_response` with the same id.
- Control response to a CLI request: `{"type":"control_response","response":{"subtype":"success","request_id":id,"response":{...}}}` or `{"subtype":"error","request_id":id,"error":"..."}`.
- Closing stdin ends the session after the current turn.

## Control requests host to CLI (verified = seen in golden traces or live)
| subtype | use | status |
|---|---|---|
| `initialize` | first message. Fields used: `hooks` (`{Event:[{matcher?,hookCallbackIds:[..]}]}`), `sdkMcpServers`, `sdkMcpServerManifests` (`{name:{initializeResult,toolsListResult}}`), `systemPrompt` (`[""]` when none), `appendSystemPrompt`. Response carries `commands, agents, models, account, claude_code_version, ...` | verified |
| `interrupt` | stop the running turn; response `{still_queued:[]}`; the CLI then emits a user text "[Request interrupted by user...]" and a `result` with `error_during_execution` | verified |
| `get_context_usage` | context breakdown (`categories, totalTokens, maxTokens, percentage`) | verified |
| `set_model` `{model}`, `set_permission_mode` `{mode}` | answers `{model}` / `{mode}`; the CLI then emits `system/status` with the new `permissionMode`. Golden traces `set_model`, `set_permission_mode` | verified live (haiku, 2026-12-08) |
| `apply_flag_settings` `{settings}` | implemented in the client | typed only |
| all others in `protocol::HOST_TO_CLI` (`mcp_status, list_models, get_usage, rewind_files, stop_task, ...`) | accepted by the guard list; no wrapper yet; send with `ClaudeSession::request(subtype, json)` | listed |

## Control requests CLI to host (all must be answered or the CLI waits)
| subtype | host answer | status |
|---|---|---|
| `can_use_tool` `{tool_name,input,tool_use_id,permission_suggestions,decision_reason?,mcp_server?...}` | allow: `{"behavior":"allow","updatedInput":<input>,"toolUseID":id}`; deny: `{"behavior":"deny","message":..,"toolUseID":id[,"interrupt":true]}` | verified allow + deny |
| `hook_callback` `{callback_id,input:{hook_event_name,tool_name,tool_input,...}}` | hook output, e.g. `{"decision":"block","reason":..}`; `{}` = no opinion. Block shows as a tool_result error "PreToolUse:Read hook error: ..." | verified (PreToolUse block) |
| `mcp_message` `{server_name,message:<JSON-RPC>}` | `{"mcp_response":<JSON-RPC reply>}`. With manifests in `initialize` the CLI only sends `tools/call`; without them it also sends `initialize`, `tools/list`, notifications (served by `mcp::SdkMcpServer::handle`) | verified (`tools/call`) |
| `elicitation` `{mcp_server_name,message,mode,requested_schema,...}` | `{"action":"accept"\|"decline"\|"cancel","content":{}}` | implemented, not seen live |
| `request_user_dialog` `{dialog_kind,payload}` | not declared in `supportedDialogKinds`, so the CLI should not send it; answered with an error if it does | guard only |
Plus `control_cancel_request {request_id}` (CLI withdraws a pending request, e.g. permission prompt after interrupt): the client aborts the handler. `keep_alive` lines are ignored.
Anything else from the CLI as `control_request` raises `ProtocolError::UnknownControlRequest`, gets an error response (so the CLI does not hang), emits `Event::ProtocolError`, and ends the session in strict mode.

## Conversation messages (CLI to host), as observed
`system/init` (tools, model, session_id, claude_code_version, ...), `system/session_state_changed` (`running`, `requires_action`, `idle`), `system/status`, `rate_limit_event`, `stream_event` (partial deltas, with `--include-partial-messages`), `assistant` (blocks incl. `tool_use`), `user` (`tool_result`, interrupt marker), `result` (`subtype`, `is_error`, `total_cost_usd`, `usage`, `stop_reason`, `duration_api_ms`). Usage report = the `result` message plus `get_context_usage`.
These pass through as `Event::Message(Value)` unmodelled on purpose: the app layer owns their meaning.

## Session files
`<config>/projects/<cwd with every non-alphanumeric char as '-'>/<session-id>.jsonl`. `sessions::list_sessions` reads: first non-meta `user` record (first prompt), `custom-title`/`ai-title` (title), first `cwd`/`gitBranch`/`timestamp`, file size/mtime. Matches the SDK `listSessions` fields. Not handled: cwd paths over 200 chars (CLI adds a hash suffix).

## Version guard
`protocol::VERIFIED_CLI_VERSIONS = ["2.1.336"]`. `initialize` response `claude_code_version` not in the list gives `Event::VersionUnverified` (error in strict mode). Test `tests/guard.rs` parses the SDK typings and fails when a control subtype exists that the crate does not know. Upgrade procedure: install the new CLI, rerun `record.mjs`, `sanitize.mjs`, diff traces, run `cargo test -p codebot-claude`, then add the version.

## Differences from the SDK client (accepted)
- This client waits for the `initialize` answer before the first user message; the SDK does not. The comparator treats both orders as equal.
- In-process MCP is routed over the control channel (`mcp_message`), like `createSdkMcpServer`. The plan's loopback `rmcp` server (stdio/HTTP with `--mcp-config`) is NOT built yet; it is only needed for tools that must be visible to other processes.

## Compaction (verified live, golden `compaction`)
User message `/compact` makes the CLI emit: `session_state_changed idle/running`, `system/status {status:"compacting"}`, `system/status {status:null, compact_result:"success"}`, a second `system/init`, then `system/compact_boundary {compact_metadata:{trigger:"manual", pre_tokens, ...}}`, and a `result`. No control request is involved.

## Host sidecar (`claude-host`, crate `codebot-claude`)
The app does not link the Node SDK path any more when `CODEBOT_RUST_CLAUDE=1`: `createRustClaudeQueryFactory` (src/main/rust-bridge/claude.ts) is a drop-in `createQuery` for `ClaudeAgentClient`. The adapter serializes the SDK `Options` (functions become markers: `canUseTool: true`, hooks get the ids `hook_0..`, in-process MCP servers are connected to a local peer), the host (`spawn_plan.rs`) turns them into the exact command line, environment and `initialize` request of the SDK (checked against the real SDK by `claude-spawn.test.ts`), spawns the CLI in its own process group and speaks the control protocol. Endpoints and events are listed below. Questions of the CLI to the app (`can_use_tool`, `hook_callback`, `elicitation`, MCP) are events `claude:callback` answered with `claude:callback.reply`; the SDK callback code (permission UI, lock hooks, MCP tool handlers) stays in TypeScript.

### Host endpoints

All params and results are JSON.

- `claude:plan` `{optionsJson, processEnv?}` (`optionsJson` is a string, to keep the key order) returns the spawn plan
  the Node SDK would build (command, args, env, initialize).
- `claude:agentEnvironment`, `claude:queryEnvironment`, `claude:lockSandbox`: the app environment and sandbox ports.
- `claude:launch` `{optionsJson, processEnv?, launch?, platform?, comspec?}` returns the process the host starts for a
  query: `cliSpawnTarget` (Windows `.cmd`/`.bat` through `cmd.exe`) or `containerExecTarget` (`launch.container`).
- `claude:query.start` `{queryId, optionsJson, processEnv?, mcpForward?, mcpServers?, launch?}` starts a session and
  answers with the `initialize` response. Then the host sends events:
  - `claude:message` `{queryId, message}`, one for each conversation message of the CLI (SDK message shapes).
  - `claude:callback` `{queryId, callbackId, kind, payload}` when the CLI asks the app something. `kind` is
    `can_use_tool`, `hook_callback`, `elicitation`, `mcp_message` or `mcp_tool`. The app answers with
    `claude:callback.reply`.
  - `claude:callback.cancel` `{callbackId}` when the CLI withdraws the question (abort the handler).
  - `claude:diagnostic` `{queryId, message}`, and `claude:exit` `{queryId, code, signal, stderr}` one time. `stderr` is
    the raw tail; the app redacts it.
- `claude:query.send` `{queryId, message}` writes one user message. `claude:query.control` `{queryId, request}` sends a
  control request (`{subtype, ...}`) and answers with the CLI response. Also `claude:query.endInput`,
  `claude:query.close` and `claude:callback.reply` `{callbackId, result?, error?}`.
- `claude:customListing` `{cwd, configDirectory, workspaceOnly?, userSetup?, plugins?, locale?}`: the custom slash
  commands and skills (`claudeCustomListing`). `locale` is the default locale of the app; it sets the order of the
  folder entries (`localeCompare`, ICU collation).
- `claude:sessions.list` `{cwd, configDirectory, limit?, sdk?: {configDir, home, projectDirName}}`:
  `listClaudeSessions`. When `configDirectory` is the folder of the SDK, this is the SDK `listSessions` (port in
  `crates/claude/src/sessions.rs`), else the folder reader. `sdk` holds `CLAUDE_CONFIG_DIR`, the home folder and
  `CLAUDE_CODE_PROJECT_DIR_NAME` of the app process (default: the values of the host).

In-process MCP over the control channel, form 1 (`mcpForward: [names]`): each JSON-RPC message that the CLI sends for
these servers goes to the app as a `mcp_message` callback `{server, message}`; the reply is the JSON-RPC answer. The
app serves it with the MCP SDK `McpServer` instance it has (like `createSdkMcpServer`). Form 2: the app lists its
servers in `mcpServers` (`[{name, version?, tools:[{name, description, inputSchema}]}]`). The host answers
`initialize` and `tools/list` itself and sends each `tools/call` to the app as a `mcp_tool` callback
(`{server, tool, arguments}`); the reply is the MCP `CallToolResult`. The tool code stays in TypeScript.
