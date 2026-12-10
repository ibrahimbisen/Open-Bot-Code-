# GAPS: the channels that are not TAURI yet (owner GAPS, refreshed about every 60 min)

Source: `bun crates/tauri-shell/tools/ipc-coverage.ts --write` (regenerated 2026-12-10 06:15, commit `640420d43`):
953 of 995 channels TAURI (95.8 %), 42 PORT, 8 SHELL-FEAT = **50 rows open**. The 23 rows marked "TAURI (updater /
notifications / deep links / menus / shortcuts)" are answered by the shell and are not listed. Owners from
`$OBC/logs/roster.md`, `agent-host.md` (ownership map) and the status docs. "Since" is when GAPS first saw the row
open; GAPS pings the owner in `integration-health.md` when a row has not moved for 2 hours.

## Summary by owner

| Owner | Rows | Blocked by |
| --- | --- | --- |
| RT-WIRE3-B (handlers), with AGENT-TASKS / AGENT-PROV / AGENT-STORE | 18 `agent:*`, `host:get-analytics` | see the agent table |
| AUTH-B | 8 `instance-transfer:*` | in progress (crate + channels); ~20 `AgentService` methods |
| CORE3-B | 6 `storage:*` | scanner and library folders not ported; `open-file` waits REV-BD |
| SHELL-FEAT | 6 (behavior pref 2, update feed 2, notification clicks 2) | notification clicks: click callbacks of `codebot_os::notify` |
| CLIENT-B | 4 `acp-registry:*` | `AgentService::with_custom_agent_runtime_removal` (RT-WIRE3, ask 04:48) |
| CORE3 (coverage tool) + SHELL-FEAT (deep links) | 4 take-pending links | none: the shell answers them (`features/deep_links.rs` `CHANNELS`); only the tool's status is wrong |
| WS (+ SHELL-GREEN) | 2 `hidden-reload:*` | 4 shell functions handed to SHELL-GREEN (06:00) |
| WS-B (+ CORE3-INT) | 1 `computer-use:start-permission-app-drag` | `objc2-app-kit` drag features (CORE3-INT) |

## Rows

### agent (19, `main/ipc/agent-handlers.ts`; handlers in `crates/agent-host`)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `host:get-analytics` | AGENT-PROV (`status.rs`); reader by RT-WIRE3-B | PORT | `read_usage_report` is ready (RT-WIRE3-B `analytics.rs`); needs the handler | 06:15 |
| `agent:get-usage` | AGENT-PROV | PORT | AGENT-PROV usage (RT-WIRE3-B ask 05:31) | 06:15 |
| `agent:session-settings:read` | RT-WIRE3-B (map says REV-THREADS, not on the roster) | PORT | AGENT-PROV client calls; AGENT-ENGINES `ensureThread` / `applyPendingRuntimeRefresh` | 06:15 |
| `agent:session-settings:set` | RT-WIRE3-B (as above) | PORT | as above | 06:15 |
| `agent:session-settings:reset` | RT-WIRE3-B (as above) | PORT | as above | 06:15 |
| `agent:channels:list` | RT-WIRE3-B handler, AGENT-TASKS state | PORT | AGENT-TASKS channel service (in progress) | 06:15 |
| `agent:channels:command` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete-message` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:set-image` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:clear-context` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:delete-history` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:compact-context` | RT-WIRE3-B / AGENT-TASKS | PORT | as above | 06:15 |
| `agent:channels:compact-availability` | RT-WIRE3-B / AGENT-TASKS | PORT | also `fixedContextCompaction(provider)` (AGENT-PROV) | 06:15 |
| `agent:generate-profile` | AGENT-STORE (`profile.rs`, agreed with RT-WIRE3-B) | PORT | none named | 06:15 |
| `agent:ask-side-question` | AGENT-STORE | PORT | AGENT-PROV profile clients | 06:15 |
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

### Shell features (6)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `app:get-behavior-preference` | SHELL-FEAT | SHELL-FEAT | answers in the test mode (`shell-features.md`); check the tool status | 06:15 |
| `app:set-behavior-preference` | SHELL-FEAT | SHELL-FEAT | login item, background run, keep awake, quit guard | 06:15 |
| `app-update:get-feed`, `app-update:set-feed-url` | SHELL-FEAT | SHELL-FEAT | answer in the test mode (`shell-features.md`); only the tool status looks stale | 06:15 |
| `notifications:opened-event`, `notifications:workflow-opened-event` | SHELL-FEAT | SHELL-FEAT | click callbacks of `codebot_os::notify` and the forwarder of `renderer-forwarders.ts` | 06:15 |

### Pending deep links (4)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `agent-templates:take-pending-link`, `servers:take-pending-invite` | CORE3 (tool) | PORT | none: answered by the shell (`features/deep_links.rs` `CHANNELS`); the tool should read that list | 06:15 |
| `plugins:take-pending-listing`, `marketplace:take-pending-listing` | CORE3 (tool) | SHELL-FEAT | as above | 06:15 |

### Others (7)

| Channel | Owner | Status | Blocker | Since |
| --- | --- | --- | --- | --- |
| `acp-registry:search`, `install`, `cancel`, `remove` | CLIENT-B | PORT | `remove`: `AgentService::with_custom_agent_runtime_removal` (RT-WIRE3, ask 04:48) | 06:15 |
| `hidden-reload:request` (event), `hidden-reload:answer` | WS | PORT | `can_reload_main`, `main_page_busy`, `main_page_navigated_at`, `reload_main_in_new_process` (SHELL-GREEN, 06:00) | 06:15 |
| `computer-use:start-permission-app-drag` | WS-B | PORT | `objc2-app-kit` drag features (CORE3-INT) | 06:15 |

## Log

- 06:15 first list: 50 open rows.
