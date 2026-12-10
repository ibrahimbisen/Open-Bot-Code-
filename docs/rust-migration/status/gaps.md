# GAPS: the channels that are not TAURI yet (owner GAPS, refreshed about every 60 min)

Source: `bun crates/tauri-shell/tools/ipc-coverage.ts --write` (regenerated 2026-12-10 06:20, commit `cd5b0099b`):
961 of 1001 channels TAURI (96.0 %), 40 PORT, 2 SHELL-FEAT = **42 rows open**. The 23 rows marked "TAURI (updater /
notifications / deep links / menus / shortcuts)" are answered by the shell and are not listed. Owners from
`$OBC/logs/roster.md`, `agent-host.md` (ownership map) and the status docs. "Since" is when GAPS first saw the row
open; GAPS pings the owner in `integration-health.md` when a row has not moved for 2 hours.

## Summary by owner

| Owner | Rows | Blocked by |
| --- | --- | --- |
| RT-WIRE3-B (handlers), with AGENT-TASKS / AGENT-PROV / AGENT-STORE | 18 `agent:*`, `host:get-analytics` | see the agent table |
| AUTH-B | 8 `instance-transfer:*` | in progress (crate + channels); ~20 `AgentService` methods |
| CORE3-B | 6 `storage:*` | scanner and library folders not ported; `open-file` waits REV-BD |
| SHELL-FEAT | 2 notification clicks | click callbacks of `codebot_os::notify` |
| CLIENT-B | 4 `acp-registry:*` | `AgentService::with_custom_agent_runtime_removal` (RT-WIRE3, ask 04:48) |
| WS (+ SHELL-GREEN) | 2 `hidden-reload:*` | 4 shell functions handed to SHELL-GREEN (06:00) |
| WS-B (+ CORE3-INT) | 1 `computer-use:start-permission-app-drag` | `objc2-app-kit` drag features (CORE3-INT) |

## Rows

### agent (19, `main/ipc/agent-handlers.ts`; handlers in `crates/agent-host`)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `host:get-analytics` | AGENT-PROV (`status.rs`); reader by RT-WIRE3-B | PORT | `read_usage_report` is ready (RT-WIRE3-B `analytics.rs`); needs the handler | 06:15 |
| `agent:get-usage` | AGENT-PROV | PORT | AGENT-PROV usage (RT-WIRE3-B ask 05:31) | 06:15 |
| `agent:session-settings:read` | RT-WIRE3-B (manager confirmed 06:20) | PORT | AGENT-PROV client calls; AGENT-ENGINES `ensureThread` / `applyPendingRuntimeRefresh` | 06:15 |
| `agent:session-settings:set` | RT-WIRE3-B (manager confirmed 06:20) | PORT | as above | 06:15 |
| `agent:session-settings:reset` | RT-WIRE3-B (manager confirmed 06:20) | PORT | as above | 06:15 |
| `agent:channels:list` | RT-WIRE3-B handler, AGENT-TASKS state | PORT | AGENT-TASKS channel service (in progress) | 06:15 |
| `agent:channels:command` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete-message` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:set-image` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:clear-context` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete-history` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:compact-context` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:compact-availability` | RT-WIRE3-B / AGENT-TASKS | PORT | also `fixedContextCompaction(provider)` (AGENT-PROV) | 06:15 |
| `agent:generate-profile` | AGENT-MODEL (`profile/`), done in `ca5f68dd9`: core group, TS-recorded replay (`profile_generation.rs`); not ported: person accounts, per-driver profile clients (Claude, Pi, Muse), remote-server branch | DONE | none | 06:15 |
| `agent:ask-side-question` | AGENT-MODEL (`profile/service.rs`), done: same client and replay as generate-profile; not ported: remote-server branch | DONE | none | 06:15 |
| `agent:save-skill-suggestion` | AGENT-STORE | PORT | memory review (RT-WIRE3 TO DO); `pendingSkillSuggestionNote` | 06:15 |
| `agent:create` | AGENT-STORE (`lifecycle.rs`) | PORT | none named (with a first message it calls `delivery`) | 06:15 |
| `agent:steer-queued-message` | RT-WIRE3 (`delivery.rs`) | PORT | `#steerWhenBusy` with a running turn | 06:15 |

### instanceTransfer (8, `main/ipc/instance-transfer-handlers.ts`)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `instance-transfer:summary`, `export`, `show-export`, `choose`, `apply`, `discard`, `copy`, `upload-progress` (event) | AUTH-B | PORT | in progress (roster 06:05: crate + channels); needs ~20 `AgentService` methods (integration-health) | 06:15 |

### storage (6, `main/ipc/storage-handlers.ts`)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `storage:get-usage`, `delete-file`, `clear` | CORE3-B | PORT | the scanner `storage-usage.ts` not ported (DB queries `db:threads.storage.*` exist) | 06:15 |
| `storage:get-library-folders`, `change-library-folders` | CORE3-B | PORT | `library-folders-service.ts` not ported | 06:15 |
| `storage:open-file` | CORE3-B | PORT | REV-BD's open-attachment port (`openAttachmentForServer`) first | 06:15 |

### Shell features (2)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `notifications:opened-event`, `notifications:workflow-opened-event` | SHELL-FEAT | SHELL-FEAT | click callbacks of `codebot_os::notify` and the forwarder of `renderer-forwarders.ts` | 06:15 |

### Others (7)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `acp-registry:search`, `install`, `cancel`, `remove` | CLIENT-B | PORT | `remove`: `AgentService::with_custom_agent_runtime_removal` (RT-WIRE3, ask 04:48) | 06:15 |
| `hidden-reload:request` (event), `hidden-reload:answer` | WS | PORT | `can_reload_main`, `main_page_busy`, `main_page_navigated_at`, `reload_main_in_new_process` (SHELL-GREEN, 06:00) | 06:15 |
| `computer-use:start-permission-app-drag` | WS-B | PORT | `objc2-app-kit` drag features (CORE3-INT) | 06:15 |

## Log

- 06:15 first list: 50 open rows.
- 06:20 the tool reads `crates/tauri-shell/src/features/mod.rs` `CHANNELS` (`cd5b0099b`): the 4 pending links, the 2
  behavior preference and the 2 update feed channels are TAURI (the shell answers them through `features::handles`).
  42 open.

## GAPS2

Coverage tool run 2026-12-10 (after `f6c1635d8`): TAURI 957 -> 963 of 1001, PORT 38 (was 44), SHELL-FEAT 0 rows listed here
(the 2 `notifications:*-event` rows stay SHELL-FEAT in the table).

Done:
- Tool fix: `ipc-coverage.ts` resolves the constants in `ws_groups/mod.rs` `CHANNELS` and the `hidden-reload:request`
  event; `hidden-reload:answer`, `hidden-reload:request`, `shell:process-memory` were answered already (+2 rows).
- `acpRegistry`: `search`, `install`, `cancel`, `remove` wired in `channels/acp_registry.rs` (service, catalog and prepare
  modules were written but not declared). Parity test `acp_registry::parity` replays `client-b-acp-registry.json`
  (fixed: it called the parser for an id the TS test gave straight to the class, and compared random folder ids in order).
  Difference left: `withRuntimeRemoval` is `removal_alone` until RT-WIRE3 gives the agent service the hook.

Open, not taken (owner or size):
- `agent:*` 17 rows incl. `session-settings:*`, `channels:*`: RT-WIRE3-B (modules commented out, in progress).
- `host:get-analytics`: needs the live provider usage read (skipped by brief).
- `instance-transfer:*` 7 rows: separate task.
- `storage:*` 6 rows: scanner `storage-usage.ts` (649 lines) + `library-folders-store.ts` (255) + service (227) + `open-file`
  (REV-BD). Large port, needs a go-ahead.
- `computer-use:*` 5 permission-help rows: need a shell window (permission help) + drag; WS-B / design choice.
- `codebot-live-page:*`, `codebot-team-webrtc-port`: preload/sync/MessagePort, not `invoke`; need a shim design.

GAPS2, round 2 (manager: take over the old owners' rows):
- `agent:session-settings:read|set|reset`: module `session_settings` enabled; parity test `agent-host/tests/session_settings.rs`
  replays `fixtures/session_settings.json` (12+ scenarios with step logs, 20 decoder cases).
- `agent:channels:delete-message|set-image|clear-context|delete-history`: handlers and `channel_store` parity existed; only
  the core group did not list them.
- `acpRegistry` remove: `ProviderRuntime::with_custom_agent_runtime_removal` (held ACP runtime, `registryRemoveBusy`),
  test `agent-host/tests/runtime_removal.rs`. The `withRuntimeRemoval` difference above is closed.
- Still open (each is an AgentService port, no Rust handler yet): `agent:channels:list|command|delete|compact-context|
  compact-availability`, `agent:generate-profile`, `agent:ask-side-question` (both call a model), `agent:save-skill-suggestion`,
  `agent:create`, `agent:steer-queued-message`.

USAGE-ACCESS:
- `agent:get-usage` and `read_pool_usage` now read real limits (`agent-host/src/providers/runtime/usage.rs`: `usage(scope, only)`,
  `#refreshUsage`, kept readings, `UsageReadGate`, `normalizeAccountUsage` checked against `fixtures/usage-normalize.json`).
  Not ported, each answers "no reading": `ProviderAccounts` limits (`#accountLimits`, `usageFor`), the released-CLI read
  (`#readReleasedUsage`), the Codex route read and reset credits, and Cursor's own read (no Rust `cursor-usage`). The
  unscoped limits come back in picker order (TS: the order the reads finish).
- MCP access: `agent_wiring::connect` now sets `set_agent_access` from the shared access store's `allows_agent`; test
  `an_agent_gets_exactly_the_mcp_servers_granted_to_it`.
- `ipc-coverage.ts` ignores `//` comments in the ws_groups `CHANNELS` list (a comment with a bracket crashed it).

## REMOTE-RTC

Design of the remote-server WebRTC transport (the `TeamWebRtcClientTransport` of `remote-server-manager.ts`). Status: design only.

- Done (REMOTE-RTC, 2026-12-10): directory refresh now runs the hosts-list fetch (`manager.rs`, test `directory_sync.rs`);
  `reconcileWebRtcHosts` is `crates/servers/src/directory.rs`, replayed on 21 recorded TS cases (`reconcile_parity.rs`).
- No new crate and no second WebRTC stack. The existing `team-webrtc` bridge already speaks `peer: "client"` (connect,
  prepare-signal, send, restart-ice, disconnect-peer) to the same hidden page that the host uses (`shell/team_webrtc.rs`).
- The client transport is block 3 of `status/team-rtc.md` (`crates/team-webrtc/src/client.rs`, TEAM-RTC's crate, not
  written yet). It is 1.6k TS lines: session start/ticket/end calls to the account, end-to-end auth with a pinned host
  key (`pinHostKey`, key sync), RPC and event channels with acks and recovery, file transfer (`files.rs` has both sides).
- Seam in `servers`: a `WebRtcTransport` trait (listHosts, isConnected, connect, request, requestResponse, disconnect,
  pinHostKey, begin/endHostKeySync, setTyping, sendDesktop, events) that `ManagerConfig` takes as `Option<Arc<..>>`.
  `None` keeps today's behaviour (`error.remote.webRtcUnavailable`). `list_remote_hosts` and the session calls already
  exist on `CentralAuth` (`app-services`), so the transport only needs that trait.
- Order of work: (1) TEAM-RTC `client.rs` against a fake page and the loopback Signal fixture of `signal_home.rs`;
  (2) trait + `#syncWebRtcHostsOnce` in `manager.rs` (reconcile, `replaceServers`, disconnect removed, key change times,
  `localMemberLimit`, `accountHidden`); (3) route RPC/events/files of `is_webrtc()` servers through the trait;
  (4) `setHidden`, invites, members through the same trait; (5) flag `CODEBOT_RUST_TEAM_WEBRTC` (shared with the host).
- Not done: (1) to (5). Needs `followedHostKeyHandovers` and `hostKeyChangeTimes` (Ed25519 check of handover chains) too.
- Why stopped: step 1 is TEAM-RTC's planned file and about 1.6k lines; a half-built transport in the shared
  tree would break `servers`. Loopback tests only: the page is faked, Signal is a local server, no STUN/TURN.
