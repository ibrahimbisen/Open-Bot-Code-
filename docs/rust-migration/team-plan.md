# Team API host, protocol codec and WebRTC: plan (S8, brief p4-team)

Crate `crates/team` (lib `codebot_team`, bin `team-probe`), adapter `src/main/rust-bridge/team.ts` (flag `CODEBOT_RUST_TEAM`, off).
Status and how to run tests: `status/p4-team.md`.

## 1. What exists in TypeScript (sizes)

| Part | Where | Lines |
| --- | --- | --- |
| Protocol codec v1..v10 | `packages/contracts/src/team-protocol/` (342 files) | 28k (`v1.ts` 2.8k, `provider-aware-codec.ts` 3k, `current.ts` 1.1k, adapters `vN-adapter.ts`, `vN-webrtc-adapter.ts`, 150 per-feature `*-v1.ts` files) |
| Wire framing (all versions) | `team-protocol/webrtc-framing.ts`, copy in `packages/team-client/src/webrtc-framing.ts` | 390 |
| Team API host | `src/main/team-api-server.ts` (3.3k) + `src/main/team-api/*` (151 files, 11.4k in `route-*.ts`) + `team-store.ts` (1.8k) | ~17k |
| WebRTC host | `src/main/team-webrtc-{bridge,host-peer,host-gateway,file-transfer,client-transport}.ts` | 5k |
| Client | `packages/team-client/src` (remote-peer 2.5k, directory, recovery, upload/download) | 14.7k |
| Signal and TURN | `remote/api/src/signal-service.ts` (1.8k), `remote/coturn` | separate service, not part of the app |

## 2. Protocol versions to keep

Keep **all of v1..v10** (decision D9): old phones and old desktops still connect, and the host answers every peer with the version both sides name.

- v1: HTTP(S)/WebSocket (`codebot-team-v1`), 9 legacy capabilities. Still the fallback when a request has no `CodeBot-Protocol-Version` header.
- v2: the data channel framing (`rpc`, `events`, `files`; JSON frames with `version: 2`; binary file chunks). **Every later version reuses these frames unchanged.** The negotiated version changes only which operations and capabilities ride on them.
- v3..v9: new fields and routes by adapter (`vN-adapter.ts` translates the current shape to the old one). Capability limit per list: 64 (v1..v6), 128 (v7, v8), 256 (v9, v10).
- v10: capability lists as "baseline minus absent" (`CodeBot-Capabilities` + `CodeBot-Absent-Capabilities`).
- WebRTC peers speak v3..v9 (`TEAM_WEBRTC_CLIENT_PROTOCOL`), the web client v3..v10.

Not decided by this crate: when to drop a version. That is a product decision (D9). The Rust code carries all of them.

## 3. What is ported now (pieces that are pure functions, fixtures recorded from TS)

| Module | TS source | Fixtures |
| --- | --- | --- |
| `framing.rs` | `webrtc-framing.ts` | 316 decode cases (4 frame families, text and value, rejects), 122 encode cases (42 byte-identical outputs, the rest rejects), chunks, transcripts |
| `support.rs` | `v1.ts`, `provider-aware-codec.ts` (support decoder), `v9.ts`, `v10.ts`, `current.ts` | 50 compatibility bodies decoded by 6 decoders; 121 negotiation pairs; 27 host reads; 580 request header sets |
| `capabilities.rs` + `data/capability-registry.json` | `current.ts` registry (329 capabilities with `since` and `bootstrap`), `capability-limits.ts`, `v1..v9` constant lists | all protocols 0..100, headers, v10 split/expand |
| `routes.rs` | `current.ts` `is*Route` helpers (WHATWG URL parsing like TS) | 57 method/path pairs |
| `auth.rs` | `bearerToken`, `requireAdmin/Owner/AgentLevel`, `hashToken`, `agentAccessLevel`, `authenticateSession`, `#checkRate`, `ServerAuditStore` | bearer, hash, 120 access cases; the rest by unit tests (no TS recording: they use time and state) |
| `audit.rs`, `api.rs` | `server-audit-v1.ts` + `admin-wire.ts`, `route-server-audit.ts` | 28 codec cases; axum tests (in process and loopback socket) |

Fixture recorder: `crates/team/tests/ts/record-team.ts` (bun). It also writes `data/capability-registry.json`.
Numbers print like JavaScript (`1e+21`, `1e-7`, integer-like keys first) in `js.rs`.

### Per-route body codecs (`wire.rs`): 589 of 594 routes done (incl. audit)

The optional routes (`optional-routes.ts`: 594 routes in 150 `*-v1.ts` feature files, one wire for every protocol version that announces the capability) are decoder trees built from `admin-wire.ts` combinators. `crates/team/tests/ts/record-wire.ts` loads a temporary copy of `packages/contracts/src` in which the combinators and the leaf closures keep their arguments (`wire-patch.ts` rewrites the recognised closure shapes in the copy only), writes every tree to `data/wire-schemas.json`, and records request and response results (value, error text, key order) of the REAL decoder (`optionalRouteCodec`) for generated valid and mutated inputs into `tests/fixtures/wire-<group>.json` (about 51k cases, every route has accepted and rejected cases). `wire.rs` is one interpreter for those trees; `tests/wire.rs` replays every case and compares the output bytes with the text TypeScript's `JSON.stringify` produced (recorded as `text`).

Groups (same order as section 5): host-info (20 routes), members-access (4), agent-settings (72), conversation (39), providers-models (113), channels-connectors-vault-browser (110), workflows-routines-projects-crm (79), host-admin-misc (76).

**Route codecs: all 594 done** (593 table driven + audit by hand). The last 5 (agent-tasks/read, agent-threads/read-older, message-pins/read-thread, messages/search-threads, routines-once/update) use hand-ported natives of `src/conversation.rs` (`agentTaskConversation`, `threadSearchPage`, `releasedSchedule`): the conversation snapshot projection (`v1_http::project_conversation`, provider-aware, same code as v1) plus the plan, sender and exchange-mark re-attachments, with 6.4k deep-mutation cases (`tests/ts/record-conversation.ts`, `tests/fixtures/adapter-conversation.json`) on top of the table recorder cases.
- `/v1/admin/host/audit` is ported by hand in `src/audit.rs` (own fixtures), so the table recorder skips it.
- The 9 formerly hand-written codecs are done through the table form (their responses reuse the tree of another route: `RESPONSE_FROM` in `record-wire.ts`; new ops `truncList`, `blankText`, `withField`, `fieldEquals`).
- Done in the third round (64 routes): new ops `textPattern`, `kindSwitch`, `okSwitch`, `check.dateParse` and `native` (hand-ported closures in `src/wire_native.rs`, named in `tests/ts/wire-leaves.ts` `bySource`, with hand-listed sample inputs); `Date.parse` (V8 ISO and legacy parser) in `src/jsdate.rs`, checked against 18k JS-recorded texts (`tests/jsdate.rs`, `tests/ts/record-date.ts`). Texts without a time zone are read as UTC (JS: local time): differs only at the +-8.64e15 ms edge.
- The version adapters of the core routes (about 12k lines). Done: v1 HTTP shapes (`v1_http.rs`: route table, projections, validators of 65 routes, error envelope) and the v1 current adapter (`v1_adapter.rs`: agent keys, chat tag expansion, request/response encode/decode), 16k TS-recorded cases (`tests/ts/record-v1.ts`, `tests/fixtures/adapter-v1.json`, replayed by `tests/adapter.rs`). Also done: provider-aware base codecs v4..v8 (profiles), v2 WebRTC HTTP adapter. Also done: v4..v8 feature adapters (`v4_adapter.rs`, `ipc.rs`, `marks.rs`, `tz.rs`). Also done: v3 adapter (`V3` in `v4_adapter.rs`, `adapter-v3.json`). Also done: WebRTC HTTP chain v3..v10, http-codecs, v9/v10 HTTP (`webrtc_adapter.rs`). Also done: side-routes (`side.rs`). Also done (round 6): the 33 optional event codecs + `optionalTeamEventToCurrent` (`events.rs`), the v1/provider-aware event codec for all profiles (`v1_events.rs`, `decode_event`/`encode_event`) and the current event encoders of the base adapters v4..v8 (`event_adapter.rs`). Also done (round 7): `isAgentEvent` / `isTeamRealtimeEvent` with all nested validators and the emoji reaction check (`agent_events.rs`), the current event decode direction, `createTeamProtocolV2/V4..V8Event` and `decodeTeamProtocolV2/V4..V8CurrentEvent` (`event_adapter.rs`), and `isConversationSnapshot` inside the `agent-task-conversation` event. **The protocol codec is complete.** Known gaps: client events (websocket only), integer-like object keys, lone surrogates, `new URL` edge cases (see `status/p4-team.md`, round 7).

## 4. Auth model (as implemented in TS, kept as is)

1. **Public routes** (before the token check): `GET /v1/compatibility`, `/v1/identity`, join, invitation preview, `POST /v1/auth/login|account`. Sign-in is rate limited: 5 tries per (source, user name) per 15 minutes, a table of 10,000 keys, swept every minute. Source = the socket address, or `webrtc:<session>` when the WebRTC header matches the authenticated session.
2. **Token**: `Authorization: Bearer <20..512 chars of A-Za-z0-9_->`. The host stores `base64url(sha256(token))`, compares in constant time, a session has an expiry, a disabled member never authenticates. WebRTC peers have in-memory "remote sessions" that are checked first. The WebSocket uses the sub-protocol `codebot-token.<token>` (<= 512).
3. **Member roles**: `owner`, `admin`, `member`. `canAdministerServer` = owner or admin. `requireAdmin` -> 403 "Administrator access is required."; `requireOwner` -> 403.
4. **Per-agent levels** `none < view < chat < manage`: owner/admin always `manage`; a member gets the best of the "everyone" level, the roles they belong to, and `manage` on agents they created. No access answers 404 "Agent not found." (hides existence).
5. **Protocol and capabilities of the request** (`CodeBot-Protocol-Version`, `CodeBot-Capabilities`, `CodeBot-Absent-Capabilities`) pick the codec and which fields the answer may carry. A route that needs a capability answers 400 when the peer did not announce it.
6. **Audit**: `ServerAuditStore` keeps the newest 500 change records per server (members joined/removed/role, agent access roles); read by admins through `POST /v1/admin/host/audit`.
7. Errors are `{ "error": <English source text> }` with the status; unexpected failures answer 500 "Request failed.".

Rust: `auth.rs` holds all of 1..4, 6 as a library; `api.rs` shows the order (401 -> 404 for unknown -> role -> capability -> body -> codec) on one route.

## 5. Port order (routes by group)

Routes (151 files, 11.4k lines). Groups and a suggested order: simplest and most read-only first, each group = routes + its body codecs + fixtures.

1. **Done here**: server audit (`route-server-audit`).
2. Read-only host info: compatibility, identity, `route-host-*` getters (appearance, personality, timezone, turn-limits, voice-model, signal-home, machine-load, machine-resources), `route-usage-credits`, `route-agent-colors` (read), `unserved-capabilities`.
3. Members and team: `route-team`, `route-direct`, presence, `mcp-member-access`, agent access (`route-agent-access`, needs `agent-access-store` port).
4. Agent settings (small PATCH/POST): `route-agent-{colors,folders,hidden,instructions,memories,memory-limit,notification-levels,session-settings,tasks,waits,...}`, `route-sidebar-*`, `route-chat-colors`, `route-working-style`.
5. Conversation: `route-agents` (417), `route-agent-conversation`, `route-replies`, `route-message-*`, `route-files`, attachments, `route-agent-queue*`. Needs the runtime (p4-runtime) APIs.
6. Providers and models: `route-providers` (564), `route-provider-*`, `route-model-visibility`, `route-custom-agents`.
7. Channels, connectors, MCP, vault, password managers, browser (`route-channels`, `route-connectors`, `route-mcp*`, `route-vault*`, `route-browser*`). Needs messaging (S9) and browser (S3).
8. Workflows, routines, projects, CRM (`route-workflows`, `route-routine-*`, `route-projects`, `route-crm`). Needs workflows crate state parts.
9. Host admin and updates (`route-host-admin`, `-restart`, `-update`, `-key-rotation`, `route-instance-transfer*`), remote screen/desktop, live voice.

The host loop itself (`team-api-server.ts`: HTTP server, WebSocket events, response codec choice per protocol, rate limit, hidden agents) moves last in step 5, when most routes exist. Until then TypeScript stays the host and calls the Rust helpers through `team-probe` / `codebot-core`.

## 6. WebRTC choice: keep the browser peer first, webrtc-rs only for headless hosts

- Desktop host today: a **hidden Chromium page owns each `RTCPeerConnection`** (`team-webrtc-bridge.ts`), main talks to it by `MessagePort`. Mobile uses the same protocol from a WebView. In the Tauri shell a hidden webview can do exactly the same.
- **Decision**: phase A (desktop, Tauri shell): keep the page-owned peer; Rust owns the framing, auth transcript, event sequencing, file transfer logic and the Team API behind the `MessagePort`-style channel. Zero risk for ICE/TURN behaviour, ICE restart, consent freshness and network-path features that are already tuned (docs/architecture/team-api.md).
- Phase B (Linux server / Docker, no browser): add `webrtc-rs` (pure Rust, tokio) as a feature `webrtc-host` of `crates/team`, behind a trait `Peer` with the same events the page sends today (`open`, `message`, `binary`, `ice`, `closed`). The reasons to wait: webrtc-rs is bigger on RAM and binary size, its ICE restart and TURN TCP/TLS handling need a soak test against the real Signal and coturn (not allowed in this round: no real servers), and the self-host Docker path currently runs Electron-free only through the HTTP(S) v1..v9 path.
- **Signal and TURN** (`remote/api`, `remote/coturn`) are a separate server product, not part of the app: they stay TypeScript/coturn. The client side of Signal (`remote-peer.ts`, 2.5k lines) stays TypeScript while the UI is React (mobile + web share it); Rust gets only the pure parts (framing, transcript, `read_host_compatibility`).

## 7. Call sites for p4-core (nothing is wired; shared files untouched)

Replace in this order (each is a pure function with fixtures; async pipe round trip, so keep TS where the caller is synchronous):

| TS function | Called from | Rust |
| --- | --- | --- |
| `decodeTeamProtocolSupportExpanded` | `src/main/team-webrtc-client-transport.ts`, `src/main/remote-server-client.ts`, `packages/team-client/src/remote-peer.ts` | `support::decode_support_expanded`, `team:support.decode` |
| `readTeamHostCompatibility`, `teamWebRtcClientProtocol` | `web-host-compatibility.ts`, `apps/browser-extension/src/host-connection.ts`, `apps/mobile/.../mobile-workspace-context.tsx`, `remote-peer.ts` | `support::read_host_compatibility`, `negotiate` |
| `teamCapabilityHeaders` | `src/main/remote-server-client.ts`, `remote-server-http.ts` | `support::capability_headers`, `team:capabilities.headers` |
| `requestCapabilities`, `requestProtocol`, `bearerToken` | `src/main/team-api/request-helpers.ts`, `team-api-server.ts`, `server-safe-mode-api.ts` | `support::request_capabilities`, `request_protocol`, `auth::bearer_token` |
| `decodeTeamProtocolV2{Rpc,Event,Auth,FileControl}Frame`, `encodeTeamProtocolV2Frame` | `team-webrtc-host-peer.ts`, `team-webrtc-client-transport.ts`, `team-webrtc-file-transfer.ts`, `packages/team-client/{remote-peer,file-upload,file-download}.ts` | `framing::*`, `team:frame.decode/encode` |
| `encode/decodeTeamProtocolV2FileChunk` | `team-webrtc-file-transfer.ts`, `file-upload.ts`, `file-download.ts` | `framing::encode_file_chunk`, `decode_file_chunk` |
| `teamProtocolV2AuthenticationTranscript` | `team-webrtc-host-peer.ts`, `team-webrtc-client-transport.ts`, `remote-peer.ts` | `framing::authentication_transcript` |
| `agentAccessLevel`, `requireAgentLevel`, `requireAdmin` | `team-api-server.ts`, every `route-*.ts` via `request-helpers.ts` | `auth::*` (move together with the route) |
| `ServerAuditStore.read` + `route-server-audit.ts` | `team-api-server.ts` `routeServerAudit` | `api::router` (first route to switch) |

Registering in `codebot-core`: add `codebot_team::dispatch::call` under the `team:` prefix (same pattern as `os:`); the methods and param shapes are in `crates/team/src/dispatch.rs` and `src/main/rust-bridge/team.ts`.

## 8. Risks and known differences

- JSON text with a lone UTF-16 surrogate escape: `JSON.parse` accepts it, serde_json rejects it (no real peer sends it).
- `JSON.parse` numbers above 2^53 become doubles; the Rust decoder does the same, so encode output is identical (tested).
- The rate limiter, sessions and audit store are written from the TS code, not recorded (they depend on time and state): unit tests only.
- `axum` is a new dependency of the workspace (first user); other crates that add an HTTP server should reuse it.
