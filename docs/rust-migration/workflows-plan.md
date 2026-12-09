# Workflows, routines, webhooks, projects: map and port plan (S7, agent p4-workflows)

Crate: `crates/workflows` (lib `codebot_workflows`, bin `workflows-probe`). Adapter: `src/main/rust-bridge/workflows.ts` (flag `CODEBOT_RUST_WORKFLOWS`, off).
Status and how to run tests: `status/p4-workflows.md`.

## 1. Map of the TypeScript code (about 15k lines)

| Area | Files | Nature |
| --- | --- | --- |
| Schedules, cron, next run, DST | `packages/team-client/src/routine-schedule.ts` (446), `routine-schedule-draft.ts`, `routine-calendar.ts`, `routines-once.ts`; contract `packages/contracts/src/ipc-routines.ts` (`isRoutineSchedule`) | Pure. Uses `Intl.DateTimeFormat` for the zone. PORTED. |
| Routine store and scheduler | `src/backend/routine-store.ts` (1452, SQLite), `agent/routine-scheduler.ts` (1481), `agent/drain-scheduler.ts` (1618), `routine-timer.ts` (109, 60 s tick), `channel-routine-scheduler.ts`, `channel-routine-store.ts`, `routine-flows/*`, `routine-results/*`, `routine-wake.ts`, `routine-hold-file.ts`, `local-routine-calendar.ts`, `routine-feed-ics.ts`, `routine-feed-server.ts` | Stateful (SQLite, timers, agent runs). NOT ported (needs db crate event log and runtime crate). |
| Workflows | `src/backend/workflows/*` (graph, walk, store, run-store, triggers, matching for github/discord/slack/telegram, media catalogs), contracts `ipc-workflows.ts`, `ipc-workflow-*.ts` | Mixed. Node registry and field checks PORTED (`nodes.rs`). Graph walk, run store, matching, media catalogs: not ported. |
| Webhooks | `src/main/webhook-security.ts` (HMAC), `webhook-relay.ts`, `host-events-*.ts`, `src/backend/webhook-route-store.ts`, `agent/webhook-routine-tool.ts`, contract `signal-protocol/webhook-route.ts` | Signature, timestamp, delivery id, body limit PORTED (`webhook.rs`). Relay (network), route store (SQLite): not ported. |
| GitHub relay and connector | `github-relay.ts`, `github-connector-*.ts`, `github-rest.ts`, `github-device-flow.ts`, `github-bot-tokens.ts`, `github-mcp-proxy.ts`, `workflows/github-*.ts` | Network and secrets. Not ported. |
| CRM | `crm-preference-store.ts` only (a preference); no CRM engine in this tree | Nothing to port beyond the preference store (S5a). |
| Projects | `src/backend/projects/*` (service 1183, store 363, chat queries 339, prompt, context), `src/main/ipc/project-*.ts`, contract `ipc-projects.ts` (592), `ipc-agent-folders.ts` | Folder rules and prompt text PORTED (`project.rs`). Service and store need the db crate. |

Finding: the TS app has no "project template / file map" and no scaffold copy. Creating a project only records a
main folder (`ProjectService.create`, `checkFolder`, `addFolder`). So `project::plan_copy` is NEW logic (never overwrite,
case-insensitive collisions, no `..`, no absolute or drive paths, no duplicates), unit tested but with no TS fixture.
If a template feature exists on another branch, give `plan_copy` its list.

## 2. What is ported (all pure, all replayed against TS-recorded fixtures)

- `schedule.rs`: `isRoutineSchedule`, `validateStoredRoutineSchedule`, `validateRoutineSchedule` (save-time cron syntax),
  `nextRoutineOccurrence`, `nextValidRoutineOccurrence`, `routineOnceInstant` (spring-forward gap handling),
  `normalizeRoutineSchedule`, `collapseMissedOccurrences`. `chrono-tz` gives the zone parts; the day-by-day search is a
  line-by-line port. Quirks kept on purpose: JS `Number()` parsing in cron fields (`0x5`, `1e1`, empty = 0),
  a repeated local hour yields both instants, `Date.UTC` two-digit years, error texts.
- `nodes.rs`: the field registry of all 12 node kinds, `workflowUnknownFields`, `workflowNodeHasUnknownValue`,
  `workflowNeedsAdmin`, `workflowFieldsWithoutIds`, runtime/template/step/id field lists.
- `webhook.rs`: native `sha256=` signature and Standard Webhooks (`v1,` base64, `whsec_` keys in both base64 forms),
  clock skew 5 min, delivery id and timestamp patterns, 64 KiB body limit, constant-time compare.
- `project.rs`: `folderInside`, `projectFolders`, `insideProjectFolders`, `projectAgentWorkspace`, name rule,
  `tagSafe`, `projectWorkingDirectoryText`, `projectInstructionLines`, plus `plan_copy`.
- `dispatch.rs`: 18 `workflows:*` methods; `workflows-probe` serves them as JSON lines.

Fixtures: `crates/workflows/tests/fixtures/{schedule,nodes,webhook,project}.json` (about 3,250 cases) are recorded from the
real TS code by `bun crates/workflows/tests/ts/record-workflows.ts` (zones: UTC, New York, London, Lord Howe, Kolkata,
Sao Paulo, Apia, Kathmandu, St Johns, Dublin; instants around the 2026 DST changes; chains through DST days).

## 3. Known differences

- Time zone data: Rust uses the tzdata inside `chrono-tz` 0.10 (2025b-2025c era); Electron uses ICU. They agree for the zones above
  (checked with Node 20, tzdata 2025c). Bun's ICU is older: Africa/Casablanca differs, so fixtures avoid it. Update `chrono-tz`
  together with Electron.
- `parse_js_date` accepts ISO shapes only (what `toISOString` writes). A date-time without an offset counts as UTC (JS: local time).
- `Intl` accepts some zone spellings `chrono-tz` does not (for example `EST5EDT` is fine, abbreviations such as `PST` are not).
  Case-insensitive parsing is on. Stored routine zones come from the renderer's `Intl` list, so IANA names.
- Errors from an invalid zone inside `routineOnceInstant` are the raw `RangeError` in TS; Rust gives "The routine timezone is invalid."

## 4. Call sites for p4-core (nothing is wired; shared files untouched)

The schedule functions are SYNCHRONOUS in TS and called inside SQLite transactions and 60 s timer code. A pipe call is async.
So do not swap them one by one. Options: (a) move `routine-store` and the schedulers to Rust first (then they call `schedule::*` directly),
(b) compile the crate to wasm or napi for in-process sync calls, (c) leave schedules in TS. Recommendation: (a), after the db event log port.

Schedule (`@codebot/team-client/routine-schedule`):
- `src/backend/routine-store.ts`: lines 248, 293, 365 (normalize), 340, 449, 757, 762, 866, 1323, 1410 (next, once), 1344-1345, 1381-1382 (validate, step).
- `src/backend/agent/routine-scheduler.ts:979`, `channel-routine-scheduler.ts:208`, `workflows/workflow-triggers.ts:89,102,117-118` (collapse, next, normalize, validate).
- `src/backend/routine-flows/routine-flows.ts:460-468`, `packages/team-client/src/routine-calendar.ts:77,87`.
- UI side (must stay JS or use the shim): `packages/ui/.../routine-schedule-saved.ts`, `src/renderer/.../routine-timezone-prompt.ts`, `preview/mock-workflows.ts`.

Webhooks: `src/main/host-events-service.ts:457` (sign) and `:616` (verify, picks native or standard). This is async-friendly: swap to
`workflowsApi.verifyWebhook` / `signWebhook` first (best first switch).

Workflow nodes: `src/backend/workflows/workflow-graph.ts`, `workflow-store.ts`, `workflow-tools.ts`, `src/main/team-api/route-workflows.ts`
(server side, can call Rust); `packages/ui/.../workflow-step-settings.tsx`, `WorkflowCanvas.tsx` and the contracts files use the
registry in the renderer: keep TS (renderer) and use the Rust copy only for host checks.

Projects: `src/backend/projects/project-service.ts:374,752`, `src/backend/agent/developer-instructions.ts:518,525` (prompt text),
`src/renderer/.../mock-projects.ts` (preview, keep TS).

## 5. Next steps (ordered)

1. p4-core: register `workflows:*` in `codebot-core` (`codebot_workflows::dispatch::call`) and switch webhook verify/sign in `host-events-service.ts`.
2. Port the stores to Rust on the db crate: `routine-store`, `webhook-route-store`, `project-store` (SQL is in the Rust-owned codebot.db).
3. Port the routine scheduler and timer on the runtime crate (60 s tick, 2 s re-fire gap, missed policy).
4. Port the workflow graph walk and run store, then the per-app matchers (github, discord, slack, telegram).
5. GitHub relay and connectors with the remote crate (network, tokens in the OS keychain).

## 6. Update (second round)

Also ported, each with a trait or scenario runner and fixtures recorded from the real TS code (see `status/p4-workflows.md` for the table):
`routines.rs` (skipMissed, missed walk, timer delay), `graph.rs` (workflow walk), `runstore.rs`, `routes.rs`, `events.rs`, `github.rs` (matching, payloads, relay state machines with fake ingress), `projects.rs` (project store).
Still blocked on other crates: routine/workflow writers and schedulers (db event log, runtime), project service (agent service), GitHub connector network (remote crate, secrets).
