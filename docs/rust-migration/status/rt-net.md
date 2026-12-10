# RT-NET status: network tools in the Rust tool router (crates/runtime)

All code is in `crates/runtime/src/tools/net/`. It is a library only. Nothing calls it yet: no rpc endpoint and no TS call site use it. So nothing changes while every `CODEBOT_RUST_*` flag is off. New dependencies:
- RT-NET2 added one path dependency to the runtime crate: `codebot-workflows`, for its `jsdate` port of V8's `Date.parse` (QA-RT bug #8).
- RT-NET2 also added `jiff` to `codebot-workflows` (see the time zone section).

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
| Account service client. Ports `feedbackSender` and the `AuthApiError` / `Retry-After` decoding. A `Retry-After` date is read with `codebot_workflows::jsdate`, the port of V8's `Date.parse`: every form V8 reads (IMF-fixdate, RFC 850, asctime, ISO 8601, other zones, any letter case), with local time in this computer's zone for a text that names no zone (QA-RT bug #8, RT-NET2). | `net/feedback_http.rs` (`FeedbackSender` over the `AuthTransport` port, `parse_retry_after_seconds`, `parse_retry_after_seconds_in`) | n/a |
| Messaging (external chats). Ports the zod schemas exactly, with their messages, issue order and key order. Also: the outbound tools (places, history, post with files and embeds), pings, link memory and link history, the 15 s timeout, and the 24000-character history budget. | `net/messaging.rs` (`MessagingTools`, `MessagingHost`) | `messaging_*` (every name with the prefix) |
| MCP. Server tools; the user MCP tool call (approval, relay, redaction, sign-in cards); deferred-search sign-in states; marketplace app status. | `net/mcp.rs` (`McpTools`, `McpHost`) | `list_mcp_servers`, `save_mcp_server`, `test_mcp_server`, `set_mcp_server_enabled`, `remove_mcp_server`, and `tool_call` to a user MCP tool (entry point `McpTools::user_mcp_tool`) |
| Marketplace suggestion (RT-NET2). The app ids are the slugs of the bundled plugin catalog (`resources/plugin-catalog/catalog.json`, compiled in like the TS `import pluginCatalog`), then `CONNECTOR_IDS`. Connected checks (GitHub, password managers, messaging connections with the no-agent and unreadable-keys cards), the installed app status through `McpTools::marketplace_app_status`, the teammate-request rule, and the suggestion card. | `net/marketplace.rs` (`MarketplaceTools`, `MarketplaceHost`, `marketplace_app_ids`) | `suggest_marketplace_app` |
| Browser, Vault and takeover tools (RT-NET2). The whole `codebot_browser` branch of `handle`: the browser gate, the unknown agent, the channel browser rule, the argument repair, the person's own Chrome (team `clientBrowser`, `chrome:` tab ids, member keys, failure texts), the Vault reload, `request_takeover` and `submit_secret` (not raced, answered after an abort), `request_vault_item`, the takeover block, user control, uploads, the Vault tools, `list_tabs` with the shared Chrome tabs, the screenshot file (Node `Buffer` base64 and `path.join`, folder 0700, file 0600, `screenshot-<ISO time>-<8 hex>.png|jpg`), the race with the abort (`endControl` when the operation is interrupted) and the browser tools primer once per thread. | `net/browser/router.rs` (`BrowserRouter`, `BrowserToolsHost`, `BrowserHostPort`, `BrowserAttention`, `CardVault`, `BrowserPrimer`), `client.rs` (`ClientBrowser`), `screenshot.rs`, `attention.rs` (`RegistryAttention` over the RT-A2 registry), `schema.rs` and `repair.rs` (the zod schemas and the input repair), `js.rs` (JS values with `undefined`) | every `codebot_browser.*` tool, with `list_tabs`, `screenshot`, `request_takeover`, `submit_secret`, `request_vault_item`, `upload_files`, `list_logins`, `list_vault_items`, `save_vault_item`, `delete_vault_item` |
| Texts | `src/data/net-text.json` (40 texts, written by `tools/gen-net-text.ts` from the i18n source; RT-NET2 added `error.advanced.browserOff`, `error.agent.unknown` and `status.agent.marketplaceSuggested`) | n/a |

**Tests.** `tests/net_tools.rs` has 4 replays:
- 144 router scenarios, one of them a multi-call scenario in which earlier failures reach a later report;
- 1000 messaging argument cases;
- 40 history cases;
- the feedback contract cases: 700 parses, previews, 200 forms and provider facts.

RT-NET2 tests:
- `tests/browser_tools.rs` replays `tests/fixtures/browser-tools.json` (164 scenarios, recorded by `tools/record-browser-tools.ts` from the real `CodeBotToolRouter.handle` with strict logging fakes): 128 browser scenarios through `BrowserRouter` and 36 `suggest_marketplace_app` scenarios through `NetRouter`. The answers, the ordered effect log (with the aborts and `attention.cancelRequest`), and the saved screenshot files (name shape, bytes, modes) must equal the recording. A mutation check (one response, one effect, one file changed) fails the three scenarios.
- `tests/browser_schema.rs` replays `tests/fixtures/browser-schema.json` (the zod parse of every browser tool, the issue texts and the input repair).
- `tests/browser_attention.rs` runs `RegistryAttention` over the real RT-A2 `AttentionRegistry`: a takeover that waits and is answered later, a dropped takeover wait (`interrupt_takeover_call` ends the takeover), the Vault list, and card fill approvals that wait for the owner (accepted, with the TS order of the decision step, and declined).
- `tests/browser_card_fill.rs` replays `tests/fixtures/browser-card-fill.json` (SCENARIOS scenarios, STEPS steps, recorded by `tools/record-card-fill-race.ts` from the real `CodeBotToolRouter.handle` over the real `AttentionRegistry`): a held card fill approval against accept, decline, abort, turn end, client stop, a Vault failure, a page crash, a second answer and another client's approval with the same request id, alone and in one tick. See "Card fill approvals" below.
- `tests/browser_tools_chrome.rs` runs the router on a real local page with the Rust browser host binary and Chrome for Testing: `screenshot` with `save:true` (a PNG file in the workspace, mode 0600, same bytes as the image), `snapshot` and `list_tabs` with a shared Chrome tab. It says SKIP without `CB_BROWSER_ROOT` and `CB_BROWSER_HOST`.
- Unit tests in `browser/*.rs` and `marketplace.rs`.
- `tests/retry_after.rs` replays `tests/fixtures/retry-after.json`: 409 `Retry-After` texts in 4 time zones (1636 cases), recorded by `tools/record-retry-after.mjs` under Node 24 from the real `parseRetryAfterSeconds` (the recorder takes the function from `central-auth-manager.ts`). The wait and the `Date.parse` value must both be equal. QA's `qa_bug_8_retry_after_other_date_forms` is no longer ignored.

`tests/feedback_http.rs` checks `FeedbackSender` against a local mock HTTP server on `std::net`. It covers the request path, body and headers, success, 204, 429 with and without daily limits, every withdraw code, bodies that do not decode, signed-out calls and a closed port. The unit tests are in `feedback_http.rs` and `messaging.rs`.

## What stays in TypeScript, and why

**Network-backed, but behind a port or owned by another stream:**
- **The browser itself, behind `BrowserHostPort`:** TS `BrowserHost.handleDynamicTool` (about 6100 lines; it runs pages on the Rust browser host when `CODEBOT_RUST_BROWSER_PAGES` is on), `userControlTabFor`, `awaitUserControlRelease`, `endControl` and `BrowserUploads.upload`. **The person's Chrome** (team protocol `clientBrowser.tabs` and `call`) is `ClientBrowser`. **The Vault store** (`vaultItems.reload`, `cardSecret`, `cardFillApproved`) is `BrowserToolsHost::reload_vault` and `VaultCards`. The router logic around them is ported.
- **The video reader internals** (Electron offscreen window, yt-dlp), **the provider side search session** (behind `SideSearch`), **the MCP gateway** (probe, OAuth sign-in, stdio relay; behind `McpHost`), **the messaging service and adapters** (Slack and others, behind `MessagingHost`) and **the account session** (bearer token, TLS, refresh; behind `AuthTransport`). The tools are ported. These services are ports that the host provides.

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

## Wiring needs for RT-NET2 (RT-WIRE2: the browser, Vault, takeover and marketplace tools)

**Sub-flag.** Add the part `browsertools` to `CODEBOT_RUST_RUNTIME` (`RUNTIME_PARTS` in `src/main/rust-bridge/runtime.ts`), off by default. It needs the `runtime:tools.call` route of RT-WIRE item 3 (call that part `tools`): `tools` sends `codebot` tools to `NetRouter` (with `MarketplaceTools`), and `browsertools` also sends `codebot_browser` tools to `BrowserRouter`. With `browsertools` off, the TS router keeps the `codebot_browser` branch exactly as today.

**Route order** for `item/tool/call`, as in `CodeBotToolRouter.handle`:
1. An aborted request gets nothing. For every other request, its abort is `RegistryAttention::abort_request(client, &id, &cancel, reason == PROVIDER_STOPPED_WAITING)`: one registry step that cancels the request's token `cancel`, then runs `cancel_request` (the TS listener that `handle` registers first; the recorded scenarios log it after `abort`). Do not cancel the token anywhere else: a held card fill approval must see the abort in the step that cancels it, and the router reads the end of that approval after the step.
2. Check `isDynamicToolCall`, then map a subagent to its parent (`#asSubagentParent`). When the thread changed, set `subagent: true` on the request that goes to the routers.
3. Namespace `codebot`:
   - `tool_search` and `tool_describe` use `tool_catalog::discover_tools`. When `tool_catalog::gives_browser_schemas(result)`, call `BrowserPrimer::mark(threadId)` on the primer of the `BrowserRouter`: `router.primer()`, or a clone of the `BrowserPrimer` given to `BrowserRouter::new`. Then the browser primer is not added to the first browser answer.
   - `tool_call` uses `tool_catalog::resolve_deferred_tool`. Its result can have the namespace `codebot_browser`: continue with the resolved params (the TS `params = resolved`).
   - Then `toolHiddenByAdvancedFeature` and the history tools, as before.
4. Namespace `codebot_browser`: `BrowserRouter::call(client, &request, &cancel)`. `request` is the provider request with the mapped (or resolved) `params`.
5. Namespace `codebot`: `NetRouter::call`, then the sync `Router`, then TS. Add `MarketplaceTools::new(host, Some(mcp_tools))` to the `NetRouter` handlers (`None` when the app has no MCP gateway), next to `VelmTools`.

**Outcomes of `BrowserRouter::call`:**
- `Answer(v)`: `client.respond(id, v)` when the client still runs. Do not check the abort again. The router already returns `Cancelled` wherever the TS checks the abort. The answers of `request_takeover`, `submit_secret` and `request_vault_item` are sent after an abort too, as in the TS (scenario "takeover answered after abort").
- `Error(message)`: `respondError(id, {code: -32603, message})` when the client runs, then `emitError("server_request_failed", ...)` (the TS `reportFailure`).
- `Cancelled`: send nothing. For `request_vault_item` this means that a card asks the user, and the registry answers the request later.
- `NotHandled`: the namespace is not `codebot_browser`.

The `NetRouter` outcomes (with `suggest_marketplace_app`) stay as in item 1 of the RT-WIRE list above.

**Ports to implement:**
- `BrowserToolsHost`: plain reads from the conversation, mailbox, channels, tasks and messaging, and the Vault reload. Each method names its TS source in its doc comment.
- `BrowserHostPort`: the TS `BrowserHost` and `BrowserUploads` over `runtime:host.call`.
  - `handle_dynamic_tool` gets `DynamicToolHooks`. The TS host calls back into them while it handles the tool: `onUserControl(tabId)` is `UserControl::run`, and `cardVault.secret`, `approved` and `approve` are `CardVault`. So the host call needs a callback route from TS to Rust for the hooks of a running call, for example `runtime:browser.hook {hookId, kind, args}`.
  - Serve the host's `cardVault.approve` with `CardVault::approve_then`, not `approve`. Its callback runs where the TS fill goes on: inside the registry step that refuses the fill (a decline, a cancel, a Vault failure), and after the step for an accepted fill. Write the answer to the TS host from that callback (no registry calls there), on the same ordered connection as the registry's events, and let the TS side resume the host at once when it reads the answer (for example `Deferred.doneUnsafe` on the waiting fiber). Then a refused fill fails (and its browser control session goes to "waiting") before the TS reads the rest of the step's events, as in the TS. Keep the `approve_then` future while the host call runs, and drop it when the call ends or is interrupted (that forgets a held approval).
  - `end_control` is called when an operation is interrupted, after the operation was dropped.
- `BrowserAttention`: use `RegistryAttention::new(cell, vault_cards, fills)`.
  - `AttentionCell` is the wiring's lock around the RT-A2 `AttentionRegistry` and its `AttentionPorts`.
  - `VaultCards` is `vaultItems.cardSecret` and `cardFillApproved`. Pass `None` when the app has no Vault.
  - `fills` is a `CardFills` that the ports keep a clone of. In `ApprovalPorts::tool_decided(decision)`, run `fills.clone().decided(self, decision)`: the TS resumes a held card fill there, so an accepted fill records its approval (`vault_approve_card_fill`) inside the decision, before the registry emits the input-resolved event and the snapshot. In `ApprovalPorts::emit(event)`, run `fills.emitted(event)`: an approval held with the request id of a held card fill replaces it, as `#approvals.set` does, and no decision reaches the replaced fill.
  - Some code drives the registry outside these calls: the answers (`respond_to_browser_takeover`, `respond_to_browser_secret`, `respond_to_approval`), the timers (`advance_to`), and every clear, release and expiry step (`clear_*`, `release_for_user_message`, `close_detached_for_user_message`, `expire_detached`, `cancel_takeovers_for_missing_tabs`). After each of these steps, hand `registry.take_takeover_results()` to `RegistryAttention::deliver_takeover_results` (`abort_request` hands over its own). `registry.take_decisions()` goes to the other approval waiters only (`McpHost::await_tool_approval` and `FeedbackHost::await_tool_approval`): card fills get their decisions from `tool_decided`.
- RT-A2 `AttentionPorts::parse_browser_tool_call` and `repair_browser_tool_input`: use `browser::schema::parse_browser_tool_call_json` and `repair_browser_tool_input_json`.
- `ClientBrowser`: the team protocol (`clientBrowser.tabs(memberId)` and `call(memberId, chrome, agent, command)`). Failure codes go to `ClientFailureCode::parse`. Pass `None` when the app has no team client.
- `MarketplaceHost`:
  - `marketplace_app_server(appId)` comes from `codebot_catalog::plugins::load_catalog_plugin_servers` plus `catalog_plugin_slug` (or the bridge methods `catalog:plugins.servers` and `catalog:plugins.slugFor`). It is the one catalog server of the slug, together with the saved MCP server that matches it.
  - `post_system_card` is the same as for `McpHost`.
  - The other methods are reads: GitHub, password managers, messaging connections, agent ids, the counts of the turn, and the channel.
- Threads: the host traits are synchronous reads inside async routers, as for `NetRouter` (RT-WIRE item 3). The futures (`BoxFuture`) wait for host calls.

## Workflows time zone (RT-NET2 task 3)

`codebot-workflows::events::routine_local_time` now uses `local_time::routine_local_time`. RT-NET2 wrote it as a port of the runtime's `delivery/local_time.rs` (RT-A2), with jiff and the system tz database, the same as V8 and JSC. On Windows, jiff uses a bundled copy.
- chrono-tz 0.10.4 has stale rules. For example, it gives Casablanca +01:00 after 2026, where JS and tzdata 2026f give +00:00.
- REV-WT then moved `local_time.rs` and `schedule.rs` (QA bug #1) onto the shared `zone::Zone` of the crate, which also uses jiff. chrono-tz is now only a dev-dependency, used by QA's `qa_schedule.rs`.
- Tests: `crates/workflows/tests/local_time.rs`. They replay the runtime turn-context cases and the Casablanca cases (2026-10-25, 2038, the +01:00 summer of 2026, a zone name in mixed case, and `workflow_schedule_output`), and check that bad zones are rejected. They pass on the current code: `cargo test -p codebot-workflows --offline`, all targets.

## Notes for the manager

- **Shared file.** `src/tools/mod.rs` (a wave-1 file) got one line: `pub mod net;`.
- **Unknown sender differs between the routers.** For correctable tools, TS answers an unknown sender with a worded failure (`success: false`). The wave-1 sync `Router` returns an error instead. `NetRouter` follows TS. RT-D may want to align `Router`.
- **Redaction.** `mask_identifiers` (TS `maskIdentifiers`) is not ported in Rust. `FeedbackHost::mask_identifiers` is a port for the host.
- **RT-NET2 shared-file edits:**
  - `crates/runtime/Cargo.toml`: `codebot-workflows` (path), for `jsdate` and `zone` (QA-RT bug #8). Cargo added one line to `Cargo.lock`. The workflows crate depends on no codebot crate, so there is no cycle. codebot-db, team, catalog and core already depend on it.
  - `src/tools/net/mod.rs`: `pub mod browser;`, `pub mod marketplace;` and two rows of the module table.
  - `tools/gen-net-text.ts` and `src/data/net-text.json`: three keys.
  - `crates/workflows`: `Cargo.toml` (`jiff = "1.1"`, already in the lock file), `lib.rs` (`pub mod local_time;`) and `events.rs` (`routine_local_time` delegates). REV-WT has since changed these files further (`zone.rs`).
- **Card fill order (RT-NET2).** In the TS, a held card fill approval resumes inside the decision (`tool_decided`). Here `vaultItems.approveCardFill` runs when the decision is delivered, after the answer step. The approval is still recorded before the fill goes on.
- **Not covered by the recordings:** the real `BrowserHost.handleDynamicTool` (it stays in TS) and the team Chrome protocol. The Chrome test drives a thin `BrowserHostPort` over the Rust browser host (`screenshot`, `snapshot`, `tabs`) to check the router, the file save and the shared tabs on a real page.

## How to test

```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline --test net_tools --test feedback_http
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test browser_tools --test browser_schema --test browser_attention
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test retry_after --test qa_net_tools
~/Developer/heavy-lock.sh cargo test -p codebot-workflows --offline --test local_time
# the real Chrome page (Chrome for Testing in $CB_BROWSER_ROOT/chrome):
~/Developer/heavy-lock.sh cargo build -p codebot-browser --bin codebot-browser-host --offline
CB_BROWSER_ROOT=$HOME/Developer/browser-test-root CB_BROWSER_HOST=$HOME/Developer/.cargo-target-obc/debug/codebot-browser-host \
  ~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline --test browser_tools_chrome -- --nocapture
# re-record from the TypeScript (needs bun, node 24 first on PATH, and node_modules):
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-net-tools.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/gen-net-text.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-browser-tools.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tools/record-browser-schema.ts
# Node 24 (V8), not bun:
~/Developer/heavy-lock.sh node crates/runtime/tools/record-retry-after.mjs
```
