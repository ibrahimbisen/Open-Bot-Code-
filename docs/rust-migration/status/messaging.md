# messaging status: S9 messaging apps (crate `messaging`)

Crate `crates/messaging` (lib `codebot_messaging`), adapter `src/main/rust-bridge/messaging.ts` (flag `CODEBOT_RUST_MESSAGING`, off by default). WhatsApp is NOT ported (decision D4 is open, see the bottom).
Source: `src/backend/messaging/` (Slack, Discord, Telegram, shared chunks, mentions, stores). The messaging part of the relay ingress (`src/main/signal-ingress.ts`, the websocket to the CodeBot signal service) is ported too (`relay/`, wave 2 MSG3 Task 2, behind the flag with the service loop). With the flag on, the Rust relay ingress is this host's only socket: it carries the messaging, webhook and GitHub routes. The account (tickets, queue key, proxy rules) and the webhook and GitHub handlers stay in TypeScript.

## Commit state
- The one-socket work and `is_current` are in the manager's WIP checkpoints on `rust-rewrite` (the 23:18 set, latest `432d64fdb`). This worker commits nothing itself (`git commit` is denied). Not committed yet, all tracked files (no new file): the QA-MSG fixes in `crates/messaging` (`src/direct/{mod,driver}.rs`, `src/discord/rest.rs`, `src/slack/{socket_mode,web_api}.rs`, a comment in `src/host.rs`; tests `direct_mock.rs`, `discord_mock.rs`, `slack_mock.rs`, the five `qa_*` un-ignores), `packages/contracts/src/ipc-messaging.ts` (`MESSAGING_DIRECT_LIMITS.places`, and `isDirectFailure` takes `unknown` for biome), `src/main/ipc/messaging-direct-results.test.ts`, `src/main/rust-bridge/messaging-ingress.test.ts`, this file and `qa-messaging.md`.

## Design
- The TS code talks to the platforms through three seams. The Rust crate keeps them as traits, so the same adapter and transport code runs against the relay or against a direct client:
  - `MessagingAdapter` (post, edit, react, history, upload, ...) and `MessagingTransport` (start, stop, `deliver`) in `types.rs`.
  - `Ingress` in `ingress.rs`: `acquire`, `state`, routes, `telegram()` (a `TelegramGateway`) and `discord()` (a `DiscordApi`). `LocalIngress` is the no-relay ingress and the test double.
  - Slack's adapter already talks to the Slack Web API directly with the bot token (`slack/web_api.rs`); only its events come through the ingress.
- "Direct mode" (new, not in the TS app): the bot tokens are on this computer and no relay is used. Clients feed the transports exactly like the relay's deliveries do:
  - Telegram: `telegram/bot_api.rs` (`BotApiGateway` maps the relay-style calls onto Bot API requests; `TelegramPoller` long-polls `getUpdates`).
  - Discord: `discord/rest.rs` (`DiscordRest` maps `DiscordApiRequest` onto REST calls, and refuses a channel that is not in the connection's guild), `discord/gateway.rs` (`DiscordGateway`: HELLO, IDENTIFY or RESUME, heartbeats, reconnects; delivers mentions, replies to the bot, button clicks and the removal of the bot).
  - Slack: `slack/socket_mode.rs` (`SlackSocketMode`, needs the app-level `xapp-` token; acknowledges every envelope and delivers events and clicks).
  - The user decided that direct mode IS a product feature (wave 2, stream MSG2). See "Direct mode" below.
- Runtime pattern (D7): the clients start no task. `run(cancel)` is one future the caller owns, with a `CancellationToken`. Blocking HTTP (`ureq`) runs in `spawn_blocking`. The name caches own their lookup tasks in a `JoinSet`. No bare spawns in `src`.
- JS fidelity: lengths are UTF-16 units, `\s` and `trim` use the JS white-space set, `\w` is ASCII, lookbehind regexes use `fancy-regex` (`rx.rs`).
- Cross-platform: pure Rust, no OS calls. `wss://` is done with `tokio-rustls` (ring) and the webpki roots (`ws.rs`), so there is no OpenSSL or native TLS.

## Done
- Shared: `js.rs`, `chunks.rs` (`messaging-chunks.ts`), `mentions.rs` (mention names, name cache), `types.rs`, `ingress.rs`, `http.rs`, `ws.rs`, `rx.rs`.
- Stores: `store.rs` (`MessagingStore` trait plus `MemoryMessagingStore`), `history.rs` (`MessagingHistoryStore` plus `MemoryHistoryStore`, `matches_history_filter`).
  - `db_store.rs` (feature `db`, off by default): `DbMessagingStore` and `DbHistoryStore` over `codebot_db::messaging::call` (the statement catalogue DB-B committed). Same ordering and conflict rules as the in-memory stores.
- Telegram: `render.rs`, `updates.rs`, `chats.rs`, `adapter.rs`, `transport.rs`, `gateway.rs`, `bot_api.rs`, `TelegramDriver` in `mod.rs`.
- Discord: `api.rs` (the relay contract: requests, normalized answers, decoders), `events.rs`, `normalize.rs`, `adapter.rs`, `transport.rs`, `rest.rs`, `gateway.rs`, `DiscordDriver` in `mod.rs`.
- Slack: `render.rs`, `events.rs`, `web_api.rs`, `adapter.rs`, `transport.rs`, `socket_mode.rs`, `SlackDriver` in `mod.rs`.
- `dispatch.rs`: 18 `messaging:*` request methods for the pure functions (chunks, Slack/Telegram renderers, mention and plain-text readers, inbound event readers).
- `src/main/rust-bridge/messaging.ts`: flag `rustMessagingEnabled`, typed wrappers `messagingApi(client)`; `messaging.test.ts`.

## Tests
- Goldens recorded from the REAL TS by `tools/record-render.ts` and `tools/record-events.ts` (run with `~/.bun/bin/bun`, through heavy-lock). Fixtures in `tests/fixtures/` (render.json: 618 inputs x 18 functions, about 1.4 MB; events.json: 500 Slack events, 200 Slack clicks, 300 Discord messages, 10 clicks, 250 Telegram update runs). Replayed by `tests/render_golden.rs` and `tests/events_golden.rs`. All match.
- Mock-server tests (local sockets only, no platform is called): `tests/telegram_mock.rs` (Bot API: post, edit, HTML to plain fallback, reactions, file in and out, 429 wait with paused time, poller), `tests/discord_mock.rs` (REST ops, guild check, 429 retry, chunked answers, places and roles, history chain, private reply, multipart upload, gateway identify/heartbeat/deliver/ack, the relay's checks of ids, reactions, pages and file names and the encoded paths), `tests/slack_mock.rs` (Web API, 429, auth error to `invalid_token`, history and names, upload flow, trusted-host download, events transport dedup/404/400, Socket Mode acks and refused token, ping and pong). `tests/db_store.rs` needs `--features db`.
- Relay (local mock of the signal service only): `tests/relay_mock.rs` (25: holds and route tickets, a new platform, Slack, Telegram and Discord deliveries, the Discord API with the session, Telegram calls and files, kept deliveries in route order with acks, the ready deadline, ping and pong, signed out and no host, refused tickets, broken and unknown frames, a close from the service, a missing Telegram ticket, proxy then direct, snapshots, holds taken together, dispose, webhook and GitHub routes on the one socket with their readiness, the GitHub catch-up time handed over, webhook and GitHub deliveries without a handler answered 503; shared mock in `tests/relay_support/`), `tests/relay_routes.rs` (10: replays `tests/fixtures/relay-routes.json`, 9 scenarios recorded from the REAL TS `SignalIngress` by `tools/record-relay-routes.ts` (bun, a local `ws` server): webhook deliveries, GitHub deliveries and the catch-up time, each new route opening the one socket again, a missing webhook or GitHub ticket left out and asked for again, a lone missing ticket as a failed open, ordering and waiting apart, broken frames closing with 1002, letting go of GitHub forgetting the time, a reconnect taking the readiness away; hello frames compared as text, so the key order too), `tests/relay_host.rs` (4: a loop Telegram connection end to end through `MessagingHost` and the bridge ports, the app's `ingress*` methods, replacing the relay ingress, and one socket carrying the loop's messaging route with the app's webhook and GitHub routes: statuses 202, 401 and 503, socket order, the catch-up time). vitest: `messaging-ingress.test.ts`, the relay cases of `messaging-service.test.ts` and `messaging-service-loop.test.ts` (park, attach, unpark, the fallbacks), `signal-ingress-relay.test.ts` (the account, the delivery entry points, the parked and attached modes on a real local socket), and `src/main/rust-bridge/messaging-one-socket.test.ts`: the real `MessagingService` and `SignalIngress` with the Rust host (test binary `messaging-probe` of this crate: the host's `messaging:*` methods over stdin and stdout; skipped when it is not built) against a local signal service that counts the sockets and tells the `ws` client from the Rust one. Flag on: only Rust sockets, never two open at once, carrying the webhook and GitHub routes and their deliveries; a refused loop: the TS socket; flag off: the TS socket as before.
- `tests/direct_mock.rs`: Slack, Discord, Telegram direct mode end to end through `MessagingHost` against local mock servers (probe errors, vault, open/start, messages, posts, adapter errors, reconnect after a drop, refused token stops retries, Telegram: two chats share one poll, 502, 429 with `retryAt`, 401 on both chats, no probe `getUpdates` of a polled bot; the Discord server pages). `tests/service_golden.rs`: the recorded service parts.
- Last run, wave 2 MSG3 after the QA-MSG fixes (`cargo test -p codebot-messaging --features db,keyring --offline`, three full runs in a row, all pass): 74 unit, db_store 4, direct_mock 6, discord_mock 8, events_golden 4, the QA suites `qa_*` 23 (none ignored; `qa_slack_direct` takes about 40 s for the Socket Mode ping timings), relay_host 4, relay_mock 25, relay_routes 10, render_golden 1, service_golden 4, service_loop 20, slack_mock 8, telegram_mock 4. clippy `--features db,keyring --all-targets`: no warnings. vitest (`src/backend/messaging`, `src/main/rust-bridge/messaging{,-direct,-service,-ingress,-one-socket}.test.ts` with `CODEBOT_MESSAGING_PROBE_BIN` set to the `messaging-probe` binary, `qa-messaging-error-contract.test.ts`, `src/main/signal-ingress-relay.test.ts`, `src/main/ipc/messaging-direct-results.test.ts`, `messaging-direct-connect.test.tsx`, `src/main/ipc-channel-coverage.test.ts`): 19 files, 362 tests, all pass (one check of `messaging-ingress.test.ts` waited for a state that the pending hold already showed, so it passed or failed by microtask timing; it now waits for the answer). tsc (`tsconfig.node.json`, `tsconfig.web.json`): no errors. biome: clean on the TS files of this stream. Re-recording (`bun crates/messaging/tools/record-service.ts`, which runs the loop recorder too) with the TS service of the relay work gave byte-identical fixtures (`service.json`, `service-loop.json`: 23 scenarios, 347 entries).
- Commands (from the clone, through `~/Developer/heavy-lock.sh`, one per call):
  - `cargo test -p codebot-messaging --offline`
  - `cargo test -p codebot-messaging --features db --offline --test db_store`
  - `cargo clippy -p codebot-messaging --all-targets --offline`
  - `node node_modules/vitest/vitest.mjs run src/main/rust-bridge/messaging.test.ts` (node 24 first on PATH)
  - Re-record goldens: `~/.bun/bin/bun crates/messaging/tools/record-render.ts` and `record-events.ts`.

## Direct mode (wave 2, MSG2): done
- What it is: the user's own Telegram, Discord or Slack bot (Slack: `xoxb-` bot token plus `xapp-` app token for Socket Mode). No relay, no CodeBot service account. WhatsApp has its own module (worker WA).
- Rust (`crates/messaging`):
  - `direct/mod.rs`: `check_tokens` (format checks, no network), `probe` (Slack `auth.test` plus `apps.connections.open`; Discord `/users/@me`, `/oauth2/applications/@me`, the guild list page by page, `not_in_place`; Telegram `getMe`, `getWebhookInfo`, a `getUpdates` peek that lists chats (none while a connection of this process polls the bot: the chats its poll saw), `getChat`). `DirectErrorCode`: `invalid_format`, `missing_app_token`, `invalid_token`, `socket_mode_unavailable`, `not_in_place`, `rate_limited`, `unreachable`, `platform_error`, `unsupported`, `secret_storage_unavailable`.
  - `direct/vault.rs`: `TokenVault`; `KeyringVault` (feature `keyring`, `codebot_os::secrets`, service "CodeBot Messaging", account = connection id, value = the tokens as JSON); `MemoryVault` for tests. Tokens never cross the bridge after `save`, and never go into the TS token file.
  - `direct/driver.rs`: `DirectDriver` (one per platform). Slack and Discord: per connection a `LocalIngress`, the normal adapter and transport, plus the Socket Mode or gateway client in an owned `JoinSet` with a cancel token. Telegram: ONE `getUpdates` poll per bot token (`TelegramHub`), shared by every chat of that bot and routed by chat id (Telegram allows one reader per bot).
  - `backoff.rs`: doubling delay with 20% jitter up to a cap (60 s), reset after a working connection. Used by Discord gateway, Slack Socket Mode and the Telegram poller. All three now return `ClientEnd::{Cancelled, Refused}`; a refused token stops the retries and shows `invalid_token`.
  - States to TS/UI: `connected`, `reconnecting` (network or 5xx), `invalid_token` (401, Discord close 4004, Slack `invalid_auth`, revoked app token), `error` (Telegram 409: another program reads this bot), `rateLimited` events with `retryAt` (Telegram 429).
  - `host.rs`: `MessagingHost` with request methods `METHODS` = `messaging:direct.check|probe|save|forget|state` and `messaging:conn.open|identify|call|start|reconnect|stop|close`; events on `messaging:conn` (`{handle, connectionId, type: state|message|action|renamed|placeCreated|rateLimited}`). Errors: `-32010` ADAPTER_FAILED (`data.kind` telegram/discord/slack/connection/other plus the code), `-32011` DIRECT_FAILED (`data.code`), `-32012` UNKNOWN_HANDLE. History filters (`filteredRecent`) run in Rust.
  - Fixes found on the way: Discord gateway retried an unreachable resume URL forever (now falls back to the main URL and a new identify); Telegram `mention` wrote private marks where TS writes plain `@id` (now like TS, and the status-post link regex matches `@id` like `#statusHtml`).
- TS:
  - `src/main/rust-bridge/messaging-direct.ts`: proxy drivers. `withRustDirect(driver, connections)` wraps each TS driver: a relay credential goes to the TS driver unchanged; a direct credential (`{mode:"direct", connectionId, ...}`) gets a Rust-backed adapter and transport. Reopens a handle after a sidecar restart (`UNKNOWN_HANDLE`, or status `ready` after `restarting`). `lazyBridge` waits up to 20 s for the bridge (it starts after the services). `rustMessagingDirectForApp` needs `CODEBOT_RUST_MESSAGING` and `CODEBOT_RUST_CORE`.
  - `messaging-service.ts`: `probeDirect(platform, tokens, place?)`, `connectDirect(platform, tokens, placeId?)`; reconnect, disconnect and the fatal-state unlink skip the relay for direct records (disconnect forgets the keyring entry instead). Off (no `direct` port) the service fails with a message that names the flag; nothing else changes.
  - `messaging-types.ts`: `MessagingConnectionError` also takes `invalid_token | error | secret_storage_unavailable`.
  - `src/main/application-services.ts` (shared file, small flag-guarded edit): wraps the drivers with `rustDirect?.wrap(driver)`, passes `direct: rustDirect.port`, disposes after `messaging.stop()`.

## Service loop (wave 2, MSG3): done, behind CODEBOT_RUST_MESSAGING
- What runs where. The Rust loop runs the connections that have a Rust driver: the direct-mode Slack, Discord and Telegram connections (`DirectDriver`), and with the relay (below) the relay connections of the same platforms; the WhatsApp driver (worker WA) joins through `MessagingHost::register_driver`. The TypeScript `MessagingService` keeps the connect flows, the overview and every other connection, and it answers what the loop asks of the threads, agents, credentials and store (`codebot.db` has one owner: the TS side, plan.md). Flag off, or the loop fails to open or start: nothing changes, every connection runs in TS as before.
- Rust (`crates/messaging/src/service/`):
  - `engine/mod.rs`: `MessagingService` (`start`, `start_connection` with identify and the 30 s identify retry, `stop_connection`, `restart`, `reconnect_all`, transport states and the fatal ones: `invalid_token` unlinks the relay link, `removed` keeps `lastErrorCode`, rate limit until `retryAt` then the reported state comes back, queued deliveries wait 60 s for a starting connection, status-post file load and save). D7: one `JoinSet` and `CancellationToken`, per-conversation serial chains registered at call time, a busy counter with `idle()` for tests, no std lock across an await.
  - `engine/receive.rs` (inbound messages to agents: allowed roles, pings, orchestrator, workflow mentions, stop buttons, files to the downloads folder), `engine/activity.rs` (status posts, progress, answers, the final post with 5 tries and the failure text, the 60 s settle retry, approvals and their answers on the platform), `engine/outbound.rs` (the agents' messaging tools: places, history, post, platform sends, prompt context, recent messages).
  - `DriverOptions.is_current` (TS `isCurrent`): true while the service's live entry for the connection is the one made with that adapter; a new start, a stop or the end of the service makes it false for good (`an_adapter_is_current_while_the_service_runs_its_connection_with_it`). A direct-mode handle of `MessagingHost` is current until it closes. The WhatsApp adapter (`crates/whatsapp`, `WhatsAppAdapter::current_while`) opens its connection on first use only while it is current and fails with `not_connected` otherwise, as `LazyWhatsAppAdapter` (`crates/whatsapp/tests/driver_current.rs`).
  - `ports.rs`: `ServicePorts` (threads, agents, credentials, unlink, redaction) and `LoopStore` (the 7 store calls; any `MessagingStore` is one). `drivers.rs`: `DriverRegistry` (normal and direct drivers per platform, with `ConnectionHooks`). `texts.rs`: the English texts, checked against the TS source by a test.
  - `bridge.rs`: `BridgePorts`, the ports over the core bridge (below). `host.rs`: `messaging:service.*` methods, `open_service`, `register_driver`, `drivers()`, `SERVICE_FAILED` (-32013, `data.kind` port or failed).
- Bridge protocol (core forwards every host event and registers every `host::METHODS` name, so CORE2 needs no change):
  - Requests: `messaging:service.open {downloadsRoot, statusPath?, importPath?}` (answers `{platforms, directPlatforms}`), `start {connectionIds}`, `connectionsStarted`, `startConnection {record}`, `stopConnection`, `restart`, `reconnectAll`, `live`, `activity`, `approval {approval, executionThreadId}`, `approvalResolved`, `places`, `history`, `post`, `send`, `promptContext`, `recentMessages`, `adapter {connectionId, op, args}` (same ops and error data as `messaging:conn.call`), `stop`, `reply`, `deliver {connectionId, delivery}` (a relay delivery the app routed to a loop connection; answers `{status, contentType?, body?}`), and the relay ingress methods (below).
  - Events `messaging:service`: `{type:"call", callId, port, args}`, answered with `messaging:service.reply {callId, value | error}` (no answer in 5 min: "The app did not answer {port} in time."; a stopped service fails the waiting calls at once). Ports: receive, stopLink, mention, received, isPending, runningOrigin, teammateRequest, awaitsTeammate, agents, respondToApproval, credentials, setCredentials, unlink, noteUndelivered, redactPostTexts, redactText, and the store: connection, updateConnection (`ConnectionChanges::to_patch`), allowedRoles, linkByKey, linkForThread, pings, savePings.
  - `{type:"live", connectionId, version, live | null}`; `startConnection`, `stopConnection` and `restart` answer the same numbered update. Versions are taken under one lock with the state they number, so the newest version is always the newest state (a stop that races a new start sends the new start's state).
- TypeScript:
  - `src/backend/messaging/messaging-loop.ts`: the `MessagingLoop` interface the service uses.
  - `src/main/rust-bridge/messaging-service.ts`: `rustMessagingLoop(bridge)`. Answers the port calls (Effects run to their own failure text), keeps the numbered live states, sends activities, approvals and their answers one after another (the core runs requests in parallel), proxy adapter over `messaging:service.adapter`. While the core restarts its connections show `reconnecting`; when it is ready again the loop opens again and the service starts its connections again.
  - `src/main/rust-bridge/messaging-proxy.ts`: what direct mode and the loop share (bridge type, error codes, `adapterCause`, `proxyAdapter`). `messaging-direct.ts` re-exports the old names; `rustMessagingDirectForApp().port.loop` carries the loop, so `application-services.ts` needs no change.
  - `messaging-service.ts`: with `direct.loop` it opens the loop at `start` (files: `codebot-messaging-loop-status-v1.json` next to the TS status file, import from the TS file), runs `loop.runs(platform, direct)` connections there (a `LoopConnection` in the live map reads the loop's state and identity, its adapter is the loop's, stopping it stops the loop's connection), and routes by connection id: activities, approvals (found like `#approval` does), approval answers (both), the outbound tools, the prompt context and history sources. `resume` reconnects the loop, `stop` stops it.
  - Status posts hand-over: the loop takes the TS file's posts of its connections at start (those its own file does not have), and the TS service then saves its file without them, so the next start does not hand them over again. With the loop off, the TS service takes the posts of its connections back from the loop's file (`MessagingStatusPosts.adopt`) and removes them there.
- Deviations from TS (all deliberate): the transport sink's `rate_limited` state with `retryAt` is handled like the adapter's rate-limit callback; the unlink of a relay link goes through TS (the connect flows are TS); the proxy adapter's `identify` gives the loop's identity (nothing in TS calls it for a loop connection).
- Recorded behavior: `tools/record-service-loop.ts` (bun; `record-service.ts` now runs it at its end) drives the REAL TS `MessagingService` with fakes through 23 scenarios (347 log entries: adapter calls, thread and agent calls, store changes, outbound answers, connection states) into `tests/fixtures/service-loop.json`. `tests/service_loop.rs` replays them against the engine and again through `MessagingHost` with JSON ports (both match), plus timer tests on paused time (identify retry, `reconnect_all`, rate limit end, 5 final tries, waiting while away, refused token, the vault cases, live order and numbering) and the bridge tests (port errors, closed bridge, 5 min timeout, events, registry).

## Relay ingress (wave 2, MSG3 Task 2): done, behind CODEBOT_RUST_MESSAGING
- What runs where. With the flag on and an app `SignalIngress`, the service loop opens with `relay: true` (`MessagingService` passes `relayAccount()`; no change in `application-services.ts`). The host then registers the relay `SlackDriver`, `DiscordDriver` and `TelegramDriver` over a Rust `RelayIngress`, so every Slack, Discord and Telegram connection runs in Rust.
- One socket per host. The Rust `RelayIngress` also carries the app's webhook and GitHub routes, and the TS socket is not opened at all:
  - `MessagingService` made with the loop parks the app's `SignalIngress` (`park`: it opens no socket, its holds wait). When the loop opened with the relay it `attach`es it to the loop's relay ingress (`loop.ingress()`): every hold of the app, taken before or after, is taken on the core's socket; the app's ingress shows the core's state, linked routes, Discord guilds and webhook and GitHub readiness; reconnects and Telegram and Discord calls go there. `stop` parks it again.
  - Fallback: when the loop does not open or start, or the core has no relay ingress, `unpark` gives the app's ingress its own socket back (the TS path as before, for this run of the service).
  - Flag off: nothing parks it; the TS socket, unchanged.
  - Webhook and GitHub deliveries: Rust ingress, ports `ingressWebhook`, `ingressGithub`, `ingressGithubOffline`, `SignalIngress.relayAccount().deliverWebhook | deliverGitHub | githubOffline`, the app's handlers (the signature checks of `HostEventsService` and the dropping of repeats stay there, unchanged); their status goes back as the route result. No handler, or a failed one: 503, as the TS socket answers.
  - The time GitHub was without its route (`offline(from, to)`, for the catch-up) survives a core restart and a switch between the two sockets: the proxy notes when the held route went down and sends it as `lostAt` with the next GitHub hold, `RelayIngress::github_lost_since` keeps the earliest time, and `SignalIngress` hands its own time to the core on attach and takes the core's back when it lets go. Letting go of the last GitHub hold forgets it, as in TS.
- Rust (`crates/messaging/src/relay/`):
  - `protocol.rs`: the frames and their decoders (as `packages/contracts/src/signal-protocol/decode.ts`: ids, lengths, base64 bodies, a broken frame closes the socket with 1002, an unknown type is ignored), hello with route tickets and the queue key, route results, the Discord API URL and the HTTP origin of the signal URL, Chromium proxy rules.
  - `ingress.rs`: `RelayIngress` (`Ingress`): holds per platform; the first hold opens the socket, a new platform opens it again with its ticket, the last release closes it (1000). Each open asks the account for the host, a ticket and the route tickets of the held platforms, connects through the Chromium proxy (once directly after a failed proxy), sends `hello`, waits 15 s for `ready`; ping 30 s, pong 10 s; backoff 2 s doubling to 5 min with jitter; a missing Telegram ticket opens again on its own backoff. Slack deliveries are answered with a route result; Discord and Telegram deliveries go to the handler; kept (queued) deliveries are opened with the queue key and handled in their route's order, then acknowledged. Linked Slack and Telegram routes, Discord guilds, the Discord session (calls wait 15 s for it), numbered changes (`state`, `ready`, `discordRoutes`) and a snapshot. Webhook and GitHub routes as `SignalIngress` (`acquire_webhooks`, `acquire_github`): route tickets in the hello (key order as TS: `type, version, peer, token, slackRoute, discordRoute, webhookRoute, telegramRoute, githubRoute, queueKey, webhookFormats`), a missing webhook or GitHub ticket leaves that route out and is asked for again (webhook, then GitHub, then Telegram), and alone it is a failed open; `webhook-ready` and `github-ready` set the readiness (a new socket clears it); deliveries go to the webhook and GitHub handlers as their frames come, in order, and are answered with their status; a webhook or GitHub delivery without a handler is answered 503, as `#dispatch` answers it.
  - `gateways.rs`: the Telegram Bot API calls over the socket (capability `telegram`, 10 s ready wait, 20 s call timeout), the Telegram files over HTTP, the Discord API proxy with the session token (multipart upload).
  - `account.rs`: `RelayAccount` (host, tickets, queue key, opening kept deliveries, proxy rules); `service::bridge::BridgePorts` implements it with the ports `relayHost`, `relayTicket`, `relaySlackRoute`, `relayDiscordRoute`, `relayTelegramRoute`, `relayQueueKey`, `relayOpenQueued`, `relayProxy`, `relayWebhookRoute`, `relayGithubRoute`, answered by the app's `SignalIngress.relayAccount()`. The private queue key never leaves TS.
  - `host.rs`: `RelaySlot` (the ingress, the app's holds, numbered `ingress` events); the relay drivers come and go with it; a new open or `stop` disposes it. When it comes online the loop's queued deliveries wait their full 60 s again (`MessagingService::ingress_online`).
- Bridge: requests `messaging:service.ingress` (`{version, snapshot}`; the snapshot has `webhookReady` and `githubReady`), `ingressAcquire {platform}` or `{route: "webhooks" | "github", lostAt?}` (`{holdId, version, snapshot}`: the state after the hold), `ingressRelease {holdId}`, `ingressReconnect` (`{version, snapshot}`: the state after it), `ingressTelegram {botId, method, params}`, `ingressTelegramDownload`, `ingressTelegramUpload`, `ingressDiscord {request, file?}`; events `messaging:service` `{type: "ingress", change, version, snapshot}`; port `ingressDeliver {workspaceId, delivery}`. Deliveries as JSON: Slack `{platform, kind, retryNum, bodyBase64, queued}`, Discord `{platform, delivery, queued}`, Telegram `{platform, botId, bodyBase64, linked, queued}`; ports `ingressWebhook {delivery: {routeId, deliveryId, timestamp, signature, bodyBase64, format?}}` and `ingressGithub {delivery: {event, deliveryId, bodyBase64}}` (answer `{status}`), `ingressGithubOffline {from, to}`. The delivery ports go out in the order their frames came (`BridgePorts::call_in_order`; the core runs requests side by side), so the app's handlers see them in socket order, as with the TS socket.
- Delivery path: Rust ingress, port `ingressDeliver`, the TS `MessagingService.deliver` (its routing and the Telegram link flows, unchanged), the loop connection's transport, `messaging:service.deliver`, the Rust relay transport; the answer goes back the same way.
- TS:
  - `src/main/rust-bridge/messaging-ingress.ts`: `rustRelayIngress`, a `MessagingIngress` and `SharedRelayIngress` over the core: numbered snapshots (an older event or read is dropped), holds of platforms, webhooks and GitHub (taken again after a core restart), readiness shown only on a socket that no hold or reconnect on its way closes, the GitHub `lostAt` time, Telegram and Discord calls with the same errors as the TS ingress.
  - `src/main/rust-bridge/messaging-service.ts`: answers the relay ports, `ingressDeliver`, `ingressWebhook`, `ingressGithub` and `ingressGithubOffline`; `loop.ingress()`. A reconnect of the app's ingress (a sign-in, new repositories, a wake) goes to the core's ingress through `attach`.
  - `src/backend/messaging/messaging-service.ts`: `#relayIngress()` (the loop's ingress when it runs the relay) for the link flows, Telegram and reconnects; loop transports `deliver` to the loop; `park` at construction with the loop, `attach` or `unpark` when the loop opened or did not, `park` at `stop`.
  - `src/main/signal-ingress.ts`: `relayAccount()` (with the webhook and GitHub route tickets and the delivery entry points), `park`, `attach`, `unpark` (tests: `signal-ingress-relay.test.ts`).
  - `src/backend/messaging/messaging-types.ts`: `SharedRelayIngress` (what `attach` needs of the core's ingress) and the relay account's webhook and GitHub members.
- Deviations from TS (deliberate): (1) a hold through the proxy is a request: until the core answers, an online state reads `connecting`, `telegram.available()` is false and later calls wait for it (the TS `acquire` reconnects at once); (2) a closing socket waits 5 s for the server's close frame (`ws`: 30 s); (3) the pong check counts pongs (same result at the TS timings; a late check cannot see the next ping's reset); (4) an open takes its generation when it is asked for, as the TS does; done later, an open asked for first could finish after a close and leave a socket that nothing closes (found by `holds_taken_together_open_one_socket`); (5) the server's close frame is answered before the socket ends, as `ws` does; (6) with the flag on, the webhook and GitHub routes are down while the core restarts, like the messaging routes (the TS socket does not take over; the GitHub catch-up time covers the gap); (7) the TS socket stays the fallback when the loop or the core's relay ingress is not there when the service starts.

## Direct-mode UI (wave 2, MSG3 Task 3): done
- `packages/ui/src/features/settings/DirectConnectForm.tsx` (token entry, check, place picker, connect, errors per `DirectErrorCode`, `place_required`, `unavailable`), used by `SlackIntegrationPanel.tsx` (the panel of Slack and Discord) and `TelegramIntegrationPanel.tsx`, styles in `slack-integration.css`, texts in `packages/i18n/src/messages/en/{connector,app}.ts`.
- IPC: `packages/contracts/src/ipc-endpoints.ts` (`getDirectMode`, `probeDirect`, `connectDirect`), `src/preload/index.ts`, `src/main/ipc/messaging-handlers.ts`, `src/main/ipc/messaging-direct-results.ts` (errors to results). Renderer: `src/renderer/src/features/connectors/messaging-connector.ts`, `src/renderer/src/preview/mock-messaging.ts`. Tests: `messaging-direct-connect.test.tsx`, `messaging-direct-results.test.ts`.
- `packages/ui/package.json` exports `./features/settings/DirectConnectForm` (shared file, one line).

## QA-MSG bugs (MSG3): fixed
The five bugs of `qa-messaging.md`; each QA test runs again (no `#[ignore]`), plus the extra cases named here.
- #3 (high) A Telegram probe of a bot that a connection of this process polls sends no `getUpdates`: Telegram allows one reader, so it ended the running long poll with 409 and the connection showed `error`. `direct/driver.rs` keeps the Telegram hubs of the process by Bot API origin and bot token (`telegram_polled_chats`); while one of them polls, `probe_telegram` lists the chats that poll saw. Another bot, and the same bot once nothing polls it, is probed with `getUpdates` as before; `getMe`, `getWebhookInfo` and `getChat` do not disturb a poll. Test: `direct_mock.rs` `a_telegram_probe_reads_no_updates_of_a_bot_that_a_connection_here_polls`.
- #2 (medium, security) `DiscordRest` checks each request as the relay's `discordApiRequestSchema` does, before any call: ids are snowflakes (1 to 20 ASCII digits), a reaction has 1 to 64 UTF-16 units and is no dot segment (`.`, `..`), a page has 1 to 100 messages, a file name 1 to 200 characters without `/`, `\` or a control character; else `invalid_request` (where the relay answers 400). Every value in a path (ids, the reaction, interaction tokens) is percent-encoded; the interaction acknowledge and reply check the interaction id, the application id and the token too. Test: `discord_mock.rs` `values_that_could_change_the_route_are_refused_before_any_request`.
- #1 (medium) An unreachable Slack (refused connection, DNS, proxy, timeout) is `unreachable`, with the texts of Telegram and Discord (`web_api::transport_failure` reads the transport error back). Also: an HTTP error page from Slack (a 5xx, a proxy) no longer says the bot token was refused (`platform_error`, "Slack did not answer the check"), and a Socket Mode check without an answer of Slack's API is `platform_error`, not `socket_mode_unavailable`. Unit test: `web_api.rs` `transport_failures_are_told_apart_from_answers_of_slack`.
- #5 (medium) Socket Mode pings each connection as the app's relay socket does (`signal-ingress.ts`: a ping every 30 s, 10 s for its pong); no pong in time ends the connection and a new one opens with the backoff (`SocketModeOptions.ping_interval`, `pong_timeout`). The Discord gateway already had its heartbeat ACK check and the Telegram poll its request timeout. Tests: `slack_mock.rs` `socket_mode_replaces_a_connection_whose_pong_does_not_come` (short timings: a server that answers is kept, a silent one replaced) and QA's test with the default timings (about 40 s).
- #4 (low) The Discord probe reads the servers of the bot page by page (`after=<highest id>`, at most 50 pages of 200), waits out a short 429 of a page (10 s at most, 3 times per page; a longer wait is `rate_limited`), and stops at the page with the server asked for, or at a page that does not move on. A server id that is no snowflake is `not_in_place` without reading a page. `MESSAGING_DIRECT_LIMITS.places` (IPC) is now 10 000, so the place picker can show every server the probe lists (a bot that Discord has not verified is in 100 at most). Tests: `direct_mock.rs` `the_discord_probe_reads_the_servers_page_by_page`, `the_discord_probe_stops_on_a_page_that_does_not_move_on_and_on_a_long_rate_limit`.

## Service parts ported (recorded from TS)
- `service/outcome.rs`: `final_post` (`finalPost`), `is_quiet_answer`, `role_name`, `refusal`, `too_large`, `PendingFinal`. `final_post` takes the redaction function; the caller passes `codebot_runtime` `Redactor::redact_post_text` (this crate does not depend on the runtime).
- `service/status_posts.rs`: `StatusPosts` (`messaging-status-posts.ts`): load filtered by connection, all-or-nothing decode, insertion order kept, atomic write (0600 file, 0700 directory, Windows retries then write in place).
- `service/orchestrators.rs`: Slack, Discord, Telegram orchestrator profiles and memories (English source texts).
- Recorder `tools/record-service.ts` (bun) writes `tests/fixtures/service.json` (2832 finalPost cases, quiet answers, role names, 16 refusals, tooLarge, 7 status-post files, the three orchestrators); `tests/service_golden.rs` replays it. The recorder needs `finalPost`, `isQuietAnswer`, `roleName`, `refusal`, `tooLarge` exported from `messaging-service.ts` (done, comment says why).

## Not done / next steps
- Relay, still in TS for the Electron app: the account (tickets, queue key, proxy rules), the webhook and GitHub handlers, and the routing of deliveries to connections (`MessagingService.deliver`). The Tauri app has them in Rust (`crates/messaging-app`: `relay.rs`, `queue_key.rs`, `github.rs`, `flows.rs` `deliver`; see "Messaging IPC in Rust"). Tested against a local mock signal service only, never the real one: check one relay Slack, Discord and Telegram connection against the real service with the flag on before relying on it.
- Not ported: `messaging-threads` (the agent side; the loop calls it over the bridge), slack/discord relay connect flows (`slack-connect.ts` needs the auth service), WhatsApp (worker WA).
- Linux: when no Secret Service is running, `codebot_os::secrets` falls back to the kernel keyring, which forgets direct-mode tokens at reboot (the connection then shows `secret_storage_unavailable` or `invalid_token` and needs the tokens again).
- The Discord direct REST/gateway and Slack Socket Mode clients were written from the platform docs. They are tested against mocks only, never against the real services (not allowed here). Check against a real test bot before relying on them: the interaction acknowledge (type 6) plus ephemeral follow-up, the intents (`GUILDS | GUILD_MESSAGES`, no privileged intent, so the text of a message is present only when it mentions the bot), Slack's `apps.connections.open` flow and its answer to the client's pings (Slack's servers answer WebSocket pings; if one did not, a connection would be replaced every 40 s), the rate limit of Discord's server list for a bot in many servers.
- The TS `messaging.ts` wrappers are for the pure functions only; nothing switches the app to them yet.

## Needs another owner
- Manager: `packages/ui/package.json` has a one-line export for `DirectConnectForm` (Task 3). `src/main/ipc-channel-coverage.test.ts` fails on the `velm` endpoints in `src/main/rust-bridge/index.ts` (another worker's), not on the messaging ones.
- CORE2 (MSG3 check): nothing more needed. `crates/core/src/messaging_endpoints.rs` registers every `host::METHODS` name (so the new `messaging:service.*` methods too) and forwards every host event (so `messaging:service` too).
- CORE2: register every name of `codebot_messaging::dispatch::METHODS` in the core and call `codebot_messaging::dispatch::call(method, &params)` on a blocking thread (like `codebot_services::dispatch`). `MessagingError` now has `data: Option<Value>`: map it into the RPC error's `data`.
- CORE2: depend on `codebot-messaging` with features `["db", "keyring"]`. Build one `MessagingHost::new(events_tx, Arc::new(KeyringVault::new()), Some(history))` (history = `DbHistoryStore`) like `register_os`; register every name of `codebot_messaging::host::METHODS` and route them to `host.call(method, params).await` (async, not a blocking thread). Forward each `HostEvent { name: "messaging:conn", payload }` to the event sink of the last caller. Call `host.shutdown().await` at exit.
- Renderer / contracts: done by MSG3 (see "Direct-mode UI").
- Manager: `src/main/application-services.ts` has my small flag-guarded edit (listed above); please keep it when merging. Cargo.lock changed locally; not committed by me.
- Owner of `src/main/signal-ingress.ts` (MSG3, the one-socket port; ownership of the file was not clear, please check): `relayAccount()` (the account half for the Rust relay, with the webhook and GitHub tickets and delivery entry points) and the parked and attached modes (`park`, `attach`, `unpark`, `#detach`, the shared holds). The old `onReconnect` is gone. With nothing parking it (flag off) the file behaves as before.
- DB-B: nothing needed. `db_store.rs` uses `codebot_db::messaging::call` as DB-B documented.

## New deps
`ureq` 3.6, `tokio-tungstenite` 0.30, `tokio-rustls` 0.26 (ring, tls12), `webpki-roots` 1, `fancy-regex` 0.14, `regex`, `url`, `base64`, `uuid`, `tokio`, `tokio-util`, `futures-util`, `async-trait`, `thiserror`, `tracing`, `serde`, `serde_json`; optional `codebot-db` (feature `db`). Dev: `tempfile`, `tokio` (test-util).

## Decision D4: WhatsApp (user decides)
- Keep: ship the 66k-line TS connector as an optional Node helper that is downloaded on demand. Lowest effort and risk, but it keeps a Node runtime and a download for people who use WhatsApp.
- Drop (or rewrite on `whatsapp-rust`, which is immature and a very large effort). Dropping removes the Node dependency for messaging; a rewrite is not recommended now.

## Direct mode decision
- Decided by the user: direct mode is a product feature (done in wave 2, see above).

## Messaging IPC in Rust (Tauri, M4: the 65 `messaging:*` channels)

### Handoff (MSG3, 2026-12-10 new Mac)
State: the whole `messaging` group (65 channels) is served by the core and TAURI in the coverage table.
`codebot-messaging-app` has no feature gate now.

Done:
- Replay `src/ipc_tests.rs` of `tests/fixtures/messaging-ipc.json` (27 scenarios, 270 steps) passes. Fixes: the
  Telegram link waited for no state event when the ingress stopped reporting (it now waits for the time limit, as
  TS); the test seeds the direct-mode key store (the recorder's direct drivers took the credential values); the
  recorder now copies `setup.sidebar` (it wrote the layout as the steps left it into the setup; the re-recorded steps
  are byte-identical).
- Core: `crates/core/src/channels/messaging.rs` (`GROUP` 65 requests, 25 remote; test that `GROUP` equals
  `renderer_methods()` / `remote_methods()`), one shared `MessagingApp` (`channels::messaging::app(context)`),
  started at register, stop at 85, relay socket closed at 86, the GitHub relay stopped at 85.5. Dependency line in
  `crates/core/Cargo.toml` (and `codebot-messaging-app` in the `codebot-core` deps of Cargo.lock): in the work tree,
  NOT committed by me (both files carry other streams' uncommitted lines; CORE3 or the next committer of those files
  takes it). Core `cargo test --lib channels::`: `the_channels_are_those_of_the_messaging_app_crate` passes (the one
  failure is `channels::app` fonts). NOT RUN yet: `the_launch_calls_answer_over_the_app_database` (the overviews and
  `get-direct-mode` through the registry over the real `codebot.db`); at 05:05 the core tests did not build because of
  another stream's `channels/computer_use.rs:361` (mid-edit). Run: `heavy.sh cargo test -p codebot-core --offline --lib
  channels::messaging`.
- `RoutineOutbound` blocks on the runtime: safe, `routine-results:*` and the sweep run on `spawn_blocking` threads.
- `codebot-messaging --features db,keyring`: 195 tests pass. `codebot-messaging-app`: 46 pass, clippy clean.
- Relay account: the routes, unlinks and Telegram link call the `CentralAuth` methods
  `issue_{webhook,github,slack,discord,telegram}_route`, `unlink_{slack_workspace,discord_guild,telegram_chat}`,
  `create_telegram_link` (AUTH serves them since `0d9939403`).
- GitHub relay (`src/github.rs`, `github-relay.ts`): `GitHubRelay` (`set_repositories`, `connected`, `routed`,
  `handle`, `stop`, `issue_route` with the GitHub connector token, set by the core from `vault::connectors`),
  `receive_github_delivery` (400 / 202 / 404) and `WorkflowsGitHubHandler` over a `GitHubWorkflows` trait.
- Webhook part of the relay for the host events: `channels::messaging::webhook_ingress(context)` (a
  `codebot_host::events::ports::WebhookIngress`). The signature checks stay in the host events (SRV2).
- Routine results: `RoutineOutbound` (core module) gives `routine_results` the running loop's places and posts.
- Clippy clean (`-p codebot-messaging-app -p codebot-app-services --all-targets -D warnings`); dead code removed.

Tests: `heavy.sh cargo test -p codebot-messaging-app --offline --lib` (45 pass, about 3 s; WhatsApp included).
Re-record: `heavy.sh bun --preload ./crates/messaging-app/tools/record-whatsapp-stub.ts
crates/messaging-app/tools/record-messaging-ipc.ts`, then `heavy.sh ./node_modules/.bin/biome format --write
crates/messaging-app/tests/fixtures/messaging-ipc.json`.

Next steps, in order:
1. `cargo test -p codebot-core --offline --lib channels::messaging` once `channels/storage.rs` (another stream,
   mid-edit at 10:20) compiles again; core's `cargo check --tests` showed no error in my files.
2. A relay test against the local mock signal service (`crates/messaging` `tests/relay_*`) through the app's
   account (`AppRelayAccount` over a fake `CentralAuth`).
3. GitHub: when WF-PORT has `receiveGitHub` / `githubOffline`, bind `WorkflowsGitHubHandler` and `watch` (see requests).
4. `cargo test -p codebot-messaging --features db,keyring --offline` and the messaging vitest (not rerun this session).

Open requests (posted in `integration-health.md`, MSG3 2026-12-10):
- SRV2: in `channels/events.rs`, `ingress: super::messaging::webhook_ingress(context)` instead of `NoIngress`.
- WF-PORT, CONN: `WorkflowGitHub::watch` = `channels::messaging::app(context).github_relay().set_repositories(..)`
  (start list `Workflows::watched_repositories`); the handler: `github_relay().handle(Some(Arc::new(
  WorkflowsGitHubHandler(Arc<dyn GitHubWorkflows>))))` when the workflows receive GitHub deliveries.
- AGENT-TASKS (lanes, `MessagingThreads`): read and post through `channels::messaging::app(context).engine()`;
  `keys_unreadable`, `posts_as_owner` are on `MessagingApp`. The routine results outbound is in my core module
  (`RoutineOutbound`); move it to the lanes when they land if you prefer.
- AgentService owners (RT-WIRE3, REV-THREADS), still open: `ensureDeletable`, `sidebarChatIds`,
  `respondToApproval`, `approvalExecutionThreadId`, the sidebar store, the messaging threads calls.
- CORE3: `messaging:app.completeInstall` is registered; the deep links `slack-workspace` / `discord-guild` can call it.

Crate `crates/messaging-app` (`codebot-messaging-app`). Two workers; split agreed 2026-12-10 between MSG3 and MSG-B.
- MSG3 (33 channels): Slack, Discord, Telegram and direct mode (the 24 local channels), the 9 `messaging:host-*`
  channels that are not WhatsApp, the service core (`app.rs` `MessagingApp`), credentials, grants, installs, relayed
  installs, overviews, bindings, inputs, errors, texts. Files: every file of `crates/messaging-app` except the ones of
  MSG-B, and `crates/messaging`.
- MSG-B (32 channels): WhatsApp. The 16 local `messaging:*-whatsapp-*` channels (`get-whatsapp-overview`,
  `start-whatsapp-link`, `get-whatsapp-link-state`, `cancel-whatsapp-link`, `disconnect-whatsapp-number`,
  `reconnect-whatsapp-number`, `set-whatsapp-enabled`, `add-whatsapp-orchestrator`, `list-whatsapp-groups`,
  `add-whatsapp-sender`, `remove-whatsapp-sender`, `answer-whatsapp-request`, `set-whatsapp-own-number`,
  `set-whatsapp-working-message`, `set-whatsapp-status-reactions`, `set-whatsapp-sender-read-only`) and the 16
  `messaging:host-*-whatsapp-*` channels (local and remote halves). Files: `crates/messaging-app/src/whatsapp/**`,
  `crates/messaging-app/tests/whatsapp*.rs`, `tests/fixtures/whatsapp*`, `tools/record-whatsapp*.ts`.
- Seam: MSG-B's `whatsapp::WhatsAppPart` (made by `MessagingApp::new` when the config has a WhatsApp runtime:
  `WhatsAppConnect` with the app's prepare and finish, the `WhatsAppDriver` and its hooks), `whatsapp::METHODS` and
  `whatsapp::register(registry, &Arc<MessagingApp>)`, which MSG3 calls from `lib.rs`. MSG-B calls the core's
  `pub(crate)` methods of `MessagingApp` directly (no trait).

### MSG-B handoff (WhatsApp, 2026-12-10, paused)
- Done: all 32 WhatsApp channels in `crates/messaging-app/src/whatsapp/` (`mod.rs`: `WhatsAppPart`, `METHODS`,
  `register`; `channels.rs`: the handlers and the scope routing; `service.rs`: the local service, including
  `disconnect` and `ConnectPorts`, which holds prepare and finish; `remote.rs`: the remote halves, with `all` as
  `Promise.all`; `contracts.rs`: the routes, decoders and merges; `inputs.rs`: the decoders). The TS fixture
  `tests/fixtures/whatsapp-ipc.json` comes from `tools/record-whatsapp-ipc.ts` (recorded from the real Electron
  handlers and service). `cargo test -p codebot-messaging-app --lib whatsapp` passes all 13 tests (186 local steps,
  65 remote cases). `cargo check --tests` is green.
- Not finished: `cargo clippy -p codebot-messaging-app --lib --tests -- -D warnings` was stopped before it ended.
  Earlier lib-only clippy runs showed no lint in `whatsapp/`; the lints they showed are MSG3's (dead code in
  app.rs/flows.rs, needless borrows in grant.rs).
- Next, in order: (1) run clippy with tests and fix any `whatsapp/` lint; (2) MSG3 adds the 32 names to the core
  group (`GROUP.remote` for the 16 host-* channels) and runs `bun crates/tauri-shell/tools/ipc-coverage.ts --write`;
  (3) run QA-E2E; (4) `git add` the new MSG-B files (no commit).
- Open with MSG3: none. They agreed the stop order (`cancel_link` after `end_telegram_lease`, `stop` after
  `engine.stop`), and `texts::CONNECTORS_UNSUPPORTED` is in.

## Main-db area 8 MESSAGING (MSG-DB, 2026-12-10)

Taken from P4-DB's plan (`p4-db.md`, "Phase 7 part 2", area 8). State:
- Already DONE by DB-B (`p4-db-b.md`): `messaging-store.ts` and `messaging-history-store.ts` run on `db:messaging.*`
  (`crates/db/src/messaging.rs`) behind `CODEBOT_RUST_DB_MESSAGING` (off), guard `messagingGoToRust`, routing test
  `db-messaging-routing.test.ts` (on = TS copy, inside a save step falls back, off).
- No SQL on `codebot.db` in `messaging-threads.ts` (reads the conversation through `CodeBotDatabase`, threads area),
  `messaging-service.ts`, `messaging-tools.ts`, `whatsapp/*.ts` (their `.connection` is a messaging connection record
  or a Baileys event field; WhatsApp keys live in their own file, `crates/whatsapp/src/store.rs`). Checked with grep
  of `.prepare(`/`.connection`/`projection_messaging_` over `src` (non-test).
- One SQL source: `codebot-messaging --features db` (`db_store.rs`) has no SQL; it calls the `codebot_db::messaging`
  catalogue and composites, so Rust app and TS bridge share `crates/db/src/messaging.rs`.
- NEW: TS-recorded parity. `src/main/rust-bridge/db-messaging-parity.test.ts` records every catalogue statement of
  both stores as `db:messaging.q {op, args}` with the raw TS result, the composites with the exact parameters the
  store sends to Rust (capture pass, nothing written, same ids and clock) and `historyRecent` pages with the rows of
  the store's own TS query; `crates/db/tests/slices_msg.rs` replays them (results and table dumps). Event rows are
  compared without `occurred_at`. Fixture `crates/db/tests/slices_msg/fixtures.json` (stable over two writes).
- Migrations: none added. Every shipped messaging schema is covered by the schema parity cases
  (`crates/db/tests/parity`: releases at schema 44 and 69, built at 32/46/63 with messaging rows; 63 has sender rows
  before `0069-messaging-sender-mode`).
- Not mine, open: `memory-store.ts` (generic `MemoryStore`, also `projection_messaging_memories` through
  `MessagingMemoryStore`) uses `.connection` with no route (area 5, DB-A/P4-DB). CRM stays out (own route exists).

### Agent delete hook (for AGENT-STORE)
`crates/messaging-app/src/agent_removal.rs`: `MessagingApp::agent_thread_ids`, `delete_agent` (Err stops the removal,
like the TS throw; `MessagingStore::delete_for_agent` now returns `Result`), `restore_orchestrator`. Order and scope in
the module doc (history and WhatsApp state are per connection and stay, as in TS). Test
`an_agent_removal_removes_its_conversations_and_gives_the_role_back_on_failure` over the real `codebot.db`; the SQL
is the recorded `deleteForAgent` of `slices_msg`. Wiring: AGENT-STORE adds an agent-host port (proposed
`AgentMessaging` + `AgentHost::set_messaging`) in place of `seam("messaging.deleteForAgent")` in
`lifecycle/removal.rs`; MSG-DB then sets it in `crates/core/src/channels/messaging.rs`.
