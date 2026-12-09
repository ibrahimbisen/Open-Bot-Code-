# RT-NET status: network tools in the Rust tool router (crates/runtime)

All code is in `crates/runtime/src/tools/net/`. It is a library only. Nothing calls it yet: no rpc endpoint and no TS call site use it. So nothing changes while every `CODEBOT_RUST_*` flag is off. No new dependencies.

**How conformance is checked.** `tools/record-net-tools.ts` (run with bun) drives the real `CodeBotToolRouter.handle`. Its fakes are strict Proxies that throw on any member they do not define, and every side effect is logged. The recorder also runs the real `messaging-tools.ts` parsers and the `contracts/feedback.ts` helpers. Its output is `tests/fixtures/net-tools.json`, about 3.7 MB. `tests/net_tools.rs` replays it in three ways:
- Every router scenario runs through `NetRouter` on fakes built from the same state.
- The JSON answer or error must be equal to the recording.
- The ordered effect log must be equal too: approvals with their options, cards, service calls, saves and the MCP gateway calls.

## Done

| Area | Rust | Tools |
|---|---|---|
| Async router for network tools. Like `#handleCodeBotTool`, it handles an unknown sender, separates correctable (worded) failures from escaping errors, remembers failures for reports, and races cancellation for `web_search`, `read_video` and user MCP tools. The MCP server tools take the direct route. | `net/mod.rs` (`NetRouter`, `NetHandler`, `NetRouterHost`, `NetOutcome`, `Approval`, `Decision`) | n/a |
| Web | `net/web.rs` (`WebTools`, `WebHost`, `SideSearch`) | `web_search`, `read_video` |
| Feedback. Contracts port: parse, preview, form URLs, provider facts, recent errors, similar issues, approval (with the phone variant), card, withdraw. | `net/feedback.rs` (`FeedbackTools`, `FeedbackHost`, `AgentFeedback`) | `send_feedback`, `withdraw_feedback` |
| Account service client. Ports `feedbackSender` and the `AuthApiError` / `Retry-After` decoding. | `net/feedback_http.rs` (`FeedbackSender` over the `AuthTransport` port) | n/a |
| Messaging (external chats). Ports the zod schemas exactly, with their messages, issue order and key order. Also: the outbound tools (places, history, post with files and embeds), pings, link memory and link history, the 15 s timeout, and the 24000-character history budget. | `net/messaging.rs` (`MessagingTools`, `MessagingHost`) | `messaging_*` (every name with the prefix) |
| MCP. Server tools; the user MCP tool call (approval, relay, redaction, sign-in cards); deferred-search sign-in states; marketplace app status. | `net/mcp.rs` (`McpTools`, `McpHost`) | `list_mcp_servers`, `save_mcp_server`, `test_mcp_server`, `set_mcp_server_enabled`, `remove_mcp_server`, and `tool_call` to a user MCP tool (entry point `McpTools::user_mcp_tool`) |
| Texts | `src/data/net-text.json` (37 texts, written by `tools/gen-net-text.ts` from the i18n source) | n/a |

**Tests.** `tests/net_tools.rs` has 4 replays:
- 144 router scenarios, one of them a multi-call scenario in which earlier failures reach a later report;
- 1000 messaging argument cases;
- 40 history cases;
- the feedback contract cases: 700 parses, previews, 200 forms and provider facts.

`tests/feedback_http.rs` checks `FeedbackSender` against a local mock HTTP server on `std::net`. It covers the request path, body and headers, success, 204, 429 with and without daily limits, every withdraw code, bodies that do not decode, signed-out calls and a closed port. The unit tests are in `feedback_http.rs` and `messaging.rs`.

## What stays in TypeScript, and why

**Network-backed, but behind a port or owned by another stream:**
- **The `codebot_browser.*` tools and the browser vault and takeover tools** (`list_tabs`, `screenshot`, `request_takeover`, `submit_secret`, `request_vault_item`, `upload_files`, `list_logins`, `*_vault_item`). TS `BrowserHost` is about 6100 lines over the Electron webviews. The browser crate belongs to p4-browser and p4-core. These tools need the Rust browser bridge first.
- **The video reader internals** (Electron offscreen window, yt-dlp), **the provider side search session** (behind `SideSearch`), **the MCP gateway** (probe, OAuth sign-in, stdio relay; behind `McpHost`), **the messaging service and adapters** (Slack and others, behind `MessagingHost`) and **the account session** (bearer token, TLS, refresh; behind `AuthTransport`). The tools are ported. These services are ports that the host provides.
- **`suggest_marketplace_app`.** It needs the marketplace catalog and cards. Only its MCP part, `McpTools::marketplace_app_status`, is ported.

**Not network tools, so out of scope** (each still gets `NotHandled` from both routers):
- agents and profile: `list_agents`, `list_models`, `read_agent`, `create_agent`, `update_profile`, `update_agents`, `delete_agent`, `interrupt_agent`, `start_new_chat`
- channels: `CHANNEL_AGENT_TOOL_NAMES`, `list_channels`, `send_to_channel`, `send_message`
- workflows, routines and CRM: `WORKFLOW_*`, `CRM_TOOL_NAMES`, routine tools
- HTML and the library: `html_preview`, `html_render`, `set_backdrop`, `read_image`, `attach_files_to_response`, `list_library_folders`, `organize_library`
- API keys and settings: `list_api_keys`, `save_api_key`, `remove_api_key`, `show_setting`, `set_browser_profile`, `set_commit_co_author`
- user interaction: `ask_user`, `ask_ui`, `acknowledge_request`, `capture_screen`, `list_capture_sources`, `request_location`
- history and messages: `history_search`, `history_read`, `pin_message`, `react_to_user_message`
- the tool catalog: `tool_search`, `tool_describe`, `tool_call` for codebot tools (`tool_catalog.rs` already has the helpers)

## Wiring needs (RT-WIRE: service.rs, rpc.rs, lib.rs)

1. In `runtime:tools.call`, try `NetRouter::call` first, then the sync `Router`, then TypeScript. `NetOutcome::Cancelled` means that no answer is sent.
2. Implement the host traits on the conversation runtime: `NetRouterHost`, `WebHost`, `FeedbackHost` (plus `FeedbackSender` over the real account session), `MessagingHost` and `McpHost`.
3. Pass the turn's `CancellationToken`.
4. The caller maps a subagent to its parent agent, as TS does before `handle`.
5. `tool_call` on an antigravity agent goes to `McpTools::user_mcp_tool`. Deferred `tool_search` asks `McpTools::search_sign_ins`.
6. Put the new behavior behind a `CODEBOT_RUST_*` flag that is off by default.

## Notes for the manager

- **Shared file.** `src/tools/mod.rs` (a wave-1 file) got one line: `pub mod net;`.
- **Unknown sender differs between the routers.** For correctable tools, TS answers an unknown sender with a worded failure (`success: false`). The wave-1 sync `Router` returns an error instead. `NetRouter` follows TS. RT-D may want to align `Router`.
- **Redaction.** `mask_identifiers` (TS `maskIdentifiers`) is not ported in Rust. `FeedbackHost::mask_identifiers` is a port for the host.

## How to test

```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline --test net_tools --test feedback_http
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
# re-record from the TypeScript (needs bun, node 24 and node_modules):
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-net-tools.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/gen-net-text.ts
```
