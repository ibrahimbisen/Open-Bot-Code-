# Agent runtime port plan (S6)

Scope: `src/backend/agent-service.ts` (8,073 lines) and `src/backend/agent/*.ts` (144 files, about 52,000 lines), plus the stores it uses
(`agent-store.ts` 2,221, `routine-store.ts` 1,452, `agent-tasks/` 1,161, `agent-threads/` 578, `agent-waits/` 416, `routine-timer.ts` 109).
Rule for the port: the app keeps working at every step. Each Rust piece sits behind a flag, TypeScript stays the fallback, and a piece moves only when its recorded fixtures pass byte for byte.

## 1. Sub-modules

Lines are from the current tree. "Side effects" are what blocks a pure port.

| Sub-module | Files (lines) | Depends on | Side effects | Port class |
| --- | --- | --- | --- | --- |
| Plan continuation + finish check | plan-continuation 435, finish-check ~100, delivery-content prompts 825 | delivery-content | none (in-memory chains) | pure. **Ported** (plan-continuation). Finish-check prompt builder next. |
| Context compaction | context-compaction 838, cache-expiry-compaction | provider client, thread-lifecycle (rotate/load), store | timers, provider requests, emits errors | split: budget math **ported**; timers and requests async later |
| Usage pricing / collection | usage-pricing 202, usage-collection 282, usage-limit-gate 553, usage-read-gate 70 | contracts | pricing pure; collection reads/writes DB; gate waits on timers | pricing **ported**; collection and gate pure parts next |
| Delivery content, turn context | delivery-content 825, turn-context 136, prompts 798, developer-instructions 645, workspace-instructions 167, tool-guidance 213 | contracts, live-voice, routine-quiet-runs | none (string building) | pure, high volume: good Haiku-assisted fixtures |
| Tool catalog / schemas | tool-catalog 667, advertised-json-schema, schema-typed-arguments 108 | gates (browser, advanced feature) | none | pure |
| Tool router | codebot-tool-router 3,695 (105 imports), model-tools, mcp-tools 605, history-tools 622, many `*-tools.ts` | nearly everything | DB, files, browser, network, other agents | last: port tool by tool behind the router |
| Memory | agent-memories 808, memory-review 678, memory-hold, memory-review-prompt 238, memory-tool-inputs | store, conversation-runtime | DB, model calls (review) | pure prompt parts first; DB parts with the db crate |
| Conversation runtime / thread items | conversation-runtime 1,143, thread-items 697, delta-buffer 208, step-labels 145, turn-step-details 256, trace-step-facts 115 | delivery-content | in-memory state, emits events | mostly pure state machines |
| Turn lifecycle | turn-lifecycle 4,009 (63 imports) | compaction, plan-continuation, attention, memories, finish-check, processes | provider calls, DB, events, timers | the core; port after its parts exist |
| Thread lifecycle | thread-lifecycle 1,781 | compaction, mcp-tools, handoff-history, provider-status | provider sessions, DB | after turn lifecycle |
| Drain scheduler / queue | drain-scheduler 1,618, queue-controls 402, turn-slots 91, mailbox-sync 265 | plan-continuation, compaction, memory-hold | mailbox DB, timers | after turn lifecycle |
| Attention / approvals | attention-registry 2,548, approval-automation, plan-approval, inactive-attention-request | prompts, thread-items | UI events, waits on user | after conversation runtime |
| Routine scheduler | routine-scheduler 1,481, routine-quiet-runs 188, routine-start-retry 75, routine-tools 148, routine-timer 109, routine-store 1,452 | store, timers | clock, DB, starts turns | clock-driven: needs a clock trait; schedule math is pure |
| Waits | agent-waits/ 416 | store | DB, timers | small, after drain |
| Tasks / threads (stores) | agent-tasks 1,161, agent-thread-store 578 | db | DB | with the db crate |
| Background model | background-model 40ish, warm-generations 176 | usage-pricing | provider calls | small |
| Providers | provider-runtime 4,862, provider-accounts 1,176, provider-diagnostics, provider-models | claude/providers crates | processes, network, OAuth | owned by the providers/claude crates, not here |
| Live voice, image gen, browser tools, login flows | live-voice 651, image-gen-runtime 311, browser-uploads 452, cli/codex/muse login | provider, browser | network, files | stay TypeScript until their phase |

```mermaid
graph TD
  AS[agent-service.ts 8073] --> TL[turn-lifecycle 4009]
  AS --> DS[drain-scheduler 1618]
  AS --> TH[thread-lifecycle 1781]
  AS --> RS[routine-scheduler 1481]
  AS --> TR[codebot-tool-router 3695]
  AS --> PR[provider-runtime 4862]
  TL --> CC[context-compaction]
  TL --> PC[plan-continuation]
  TL --> FC[finish-check]
  TL --> AT[attention-registry 2548]
  TL --> CR[conversation-runtime 1143]
  TL --> DC[delivery-content]
  DS --> PC
  DS --> CC
  DS --> MB[mailbox-sync]
  TH --> CC
  TH --> CR
  CC --> UP[usage-pricing]
  PC --> DC
  TR --> TC[tool-catalog]
  TR --> MEM[agent-memories]
  TR --> AT
  RS --> CR
  RS --> DC
  AT --> CR
  MEM --> CR
  BM[background-model] --> UP
  DC --> TCX[turn-context / prompts]
```

## 2. Port order

1. **Pure leaves (done in this phase):** plan continuation, compaction budget, usage pricing.
2. **Pure text and shape:** delivery-content (prompts), turn-context, finish-check, tool-catalog, tool-guidance, step labels, thread-items. Fixtures from TS, Haiku may draft them.
3. **Usage:** usage-collection and usage-limit-gate decision logic (clock passed in).
4. **State machines with a seam:** conversation-runtime, delta-buffer, queue-controls, turn-slots, routine schedule math (next run time, quiet runs, start retry).
5. **Wire the first adapter:** one `runtime:*` endpoint set in codebot-core; TS calls Rust for plan-continuation, budget and pricing, with TS fallback (flag off by default). Needs the call points in section 5.
6. **Stateful async services:** compaction runner (timers, refusal holds, cache expiry), waits, drain scheduler, routine scheduler. Each is a tokio service owned by the Supervisor.
7. **Turn lifecycle, thread lifecycle, attention registry**, together with the db and providers crates (they own the sessions).
8. **Tool router**, one tool group at a time (data, memory, skills, sidebar first; browser and workflow tools last).
9. **agent-service.ts** is reduced to wiring; at the end it is the Rust `Runtime` service.

## 3. Conformance strategy

- Every ported function has a recorder in `crates/runtime/tools/record-fixtures.ts` that imports the real TS code and writes JSON into `crates/runtime/tests/fixtures/`.
  Run: `bun crates/runtime/tools/record-fixtures.ts` (repo root). Rust replays them in `crates/runtime/tests/conformance.rs`.
- Stateful classes are checked by random traces (seeded, 400 traces each): TS runs the operations and logs result and emitted errors; Rust must give the same results after every operation.
- Text heuristics use a corpus (hand cases, generated English and Portuguese combinations, edge cases). Seen counts: 1,500+ texts.
- Fixtures are regenerated when the TS file changes; a diff in the fixtures without a Rust change is the signal that the TS behaviour moved.
- JS semantics that differ from Rust are isolated in `js_text.rs` (UTF-16 length, `\s`, `\b`, `/i` without `u` is ASCII-only, `trim`). Floats: use `serde_json` `float_roundtrip`, same operation order as the TS code.
- A turn-level replay (record a whole turn: inputs, provider events, outputs) is needed before step 7; the recorder pattern from `crates/claude` traces applies.

## 4. Effect to tokio mapping

Follow `runtime-pattern.md`. For this runtime:

| Effect code in agent/ | tokio |
| --- | --- |
| `Effect.fn` generator of a service method | `async fn` on a service struct; cancellation by `CancellationToken` |
| `Effect.runFork` (for example `turn/interrupt` in compaction `#stop`) | `JoinSet::spawn` owned by the service, joined at shutdown |
| `Effect.onInterrupt` cleanup | `Drop` guard or `select!` on the token with cleanup in the cancel branch |
| `setTimeout` + `unref` (deadlines, grace, usage-change delay) | `tokio::time::sleep_until` in a task owned by the service; a `HashMap<thread, AbortHandle>` replaces `#timers` |
| `Schema.TaggedError` + `causeHelpers.rewrap` | `thiserror` enum per module, code string kept for the UI |
| `Map` / `Set` private state in a class | owned by one actor task; callers use an `mpsc` command channel (no shared locks across `await`) |
| callbacks in options (`emitError`, `scheduleDrain`, `changed`) | an event `mpsc::Sender` plus a trait for provider requests |
| `Date.now()` | injected `Clock` trait (tests use a fake clock) |
| mailbox/DB access | `spawn_blocking` through the db crate |

Pure modules (this phase) hold no timers: the async layer drives them and arms the timers they describe (`DeadlineAction`).

## 5. TS call points (for the later adapter, nothing is wired now)

| Rust function | TS caller |
| --- | --- |
| `PlanContinuation::consider / afterFinishCheck / afterFailedCompaction / afterProviderExit / claim / cancel / dispose` | `#planContinuation` (agent-service.ts:662, passed at 1482, 1863, 2035); `turn-lifecycle.ts` (consider), `drain-scheduler.ts:730` (claim), `drain-scheduler.ts:787` endPlanContinuation (cancel), `boot-recovery.ts:328` (afterProviderExit), `agent-service.ts:5431,6236` |
| `waits_for_user`, `promises_work`, `stopped_before_next_step` | plan-continuation.ts exports; `turn-lifecycle.ts` and finish-check use `waitsForUser` / `promisesWork` |
| `ContextBudget::update_budget, retrying, expect_input, repeats_compaction, used_percent, context_input_characters, reserve, claim_turn, mark_compacted, finish, drop_reservation, begin_turn, observe_usage, observe_compaction` | `ContextCompaction` created at agent-service.ts:1235; used by turn-lifecycle.ts, thread-lifecycle.ts, drain-scheduler.ts, agent-removal.ts |
| `estimate_usage_cost`, `input_price` | usage-collection.ts, `database/usage-report-reader`, background-model.ts (`inputPrice`) |

The adapter file will be `src/main/rust-bridge/runtime.ts` (not created: no wiring in this phase). TS keeps the class; only the pure decision calls move, one by one. Because these classes are stateful, the state must live on one side: either Rust owns the `PlanContinuation` and `ContextBudget` instances (calls by lane key / thread id) or TS does. Decision for the next phase: Rust owns them; TS calls `runtime:planContinuation.*` and `runtime:contextBudget.*` over the sidecar.

## 6. Risks

- Regex semantics (lookbehind width, `/i` folding, UTF-16 counting): covered by tests; any new regex goes through `js_text`.
- Timer-driven parts cannot be fixture-tested with the pure approach; they need a fake `Clock` and trace replay.
- `turn-lifecycle.ts` and `codebot-tool-router.ts` (7,700 lines together) cannot be ported in one step; keep the seams listed in section 2.
