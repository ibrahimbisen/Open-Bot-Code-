# RT-A2 status: runtime pure-port leftovers (wave 2)

All four tasks of the p4-runtime "Thirty-third pass" left list are ported. Each is replayed against a recording of the real TS code, made with logging fakes. Nothing is wired: no `runtime:*` endpoint, no TS call site, and no flag. While every `CODEBOT_RUST_*` flag is off, nothing changes.

## Done

| Area | Rust | Recorder | Fixture | Replay test |
|---|---|---|---|---|
| ui-blocks contract (`normalizeConversationUiBlock`, `uiBlockResponseFromAnswers`, `validateUiBlockResponse`, `uiBlockFallbackQuestions`, `uiConfirmPreviewEdit`, `uiBlockOutcomeText`, privileged-action checks) | `crates/contracts/src/ui_blocks.rs`, `ui_blocks/js.rs` | `crates/contracts/tools/record-ui-blocks.ts` | `crates/contracts/tests/fixtures/ui-blocks.json` | `crates/contracts/tests/ui_blocks.rs` |
| Attention registry, prompt half: dynamic prompts, prompts, MCP elicitations, ui blocks (API key, Vault, location, confirm preview), answers, detach and expiry timers, late answers, clear, release and cancel | `src/attention_approvals/registry.rs` | `tools/record-attention-registry.ts` | `tests/fixtures/attention-registry.json` (380 scenarios, 9,420 ops, 782 settled tool calls) | `tests/attention_registry.rs` |
| Browser takeovers: surface, await, answer, held results, release and detach timers, sign-in arrival, secret answers, typed-password save, fill from Vault or a password manager, cancel for missing tabs | `src/attention_approvals/takeovers.rs` | same | same | same |
| Vault and API-key flows: list, save, request, delete, list logins, card fill (approval and finish) | `src/attention_approvals/vault.rs` | same | same | same (plus the unit test `brands_and_schemes`) |
| `QueueControls.steer` | `src/queue_controls/steer.rs` | `tools/record-queue-steer.ts` | `tests/fixtures/queue-steer.json` (900 scenarios, every failure branch) | `tests/queue_steer.rs` |
| `TurnContext` (one entry per thread), `memoryContext`, `memoryContextUpdate`, `instructionsFileUpdate`, `MEMORY_OFF_UPDATE`, `NATURAL_TURN_REMINDER` | `src/prompts/turn_context.rs` | `tools/record-turn-context.ts` | `tests/fixtures/turn-context.json` | `tests/turn_context.rs` (4 tests) |
| `routineLocalTime` (IANA zones in any case, ECMA-402 offset zones, LMT second offsets, `Date.parse` ISO forms) | `src/delivery/local_time.rs` | same | same (1,608 date and zone cases) | same |

Other edits in owned files:
- `attention_approvals.rs`: the submodules are `pub`. `ApprovalPorts::tool_decided` is a default no-op hook that runs at decision time. It is needed because the TS starts the card fill synchronously inside the decision.
- `queue_controls.rs`: `pub mod steer`.
- `prompts.rs`: `pub mod turn_context`.
- `delivery.rs`: `pub mod local_time`.
- `tools/gen-attention-data.ts`: five steer texts were added, and `src/data/attention.json` was regenerated.

`Cargo.toml` (runtime):
- `codebot-contracts` (path).
- `jiff = "1.1"`. It is already in the lock file, so `--offline` works.
  - jiff reads the system time zone database on macOS and Linux, and a bundled copy on Windows.
  - chrono-tz 0.10.4 (the crate `codebot-workflows` uses) has stale rules. It gives Casablanca +01:00 after 2026, where V8, JSC and the system tzdata 2026f all give +00:00. The fixture caught this.
  - `codebot-workflows::events::routine_local_time` has the same problem. It belongs to another owner.

## Design notes
- The registry is synchronous over the `AttentionPorts` trait, where the TS uses Effect.
  - The TS fibers that wait for an answer become queued calls (`TakeoverAnswer::Waiting(id)`), and their results are collected with `take_takeover_results`.
  - The timers run on an injected clock (`advance_to`), in the order (due time, creation order).
- `steer` takes these as ports, because they are not ported or they need the live app: `deliveryPromptInput` (the Rust one in `delivery.rs` needs its `resolved` inputs), `agentSteersTurns` and `promptMessage`.
  - `quietTeammateTurnDelivery` is in the port itself, with its two lazy mailbox reads.
- `crates/providers/src/acp_context.rs` (P3) already has a single-thread `TurnContext` for ACP, which expects the instruction text to be redacted already.
  - The runtime one is the app's class: one entry per thread id, with redaction through `Redactor`, and members and memories kept as they were sent.
  - Merging the two later is a decision for the user.

## Not done / next steps
- No rpc endpoints. RT-WIRE would add the `lib.rs` lines if any are needed; the modules hang off existing `pub mod` lines.
- Production `AttentionPorts`, `SteerPorts` and `QueueControlsPorts` implementations belong to whoever wires the runtime.
- `routineLocalTime` reads a date-time with no offset as UTC. JS reads it as process-local time, but the app always writes `toISOString()`.
- Fixture sizes: attention-registry 7.6 MB, turn-context 3.4 MB, queue-steer 2.1 MB.

## Verification (2026-12-09)
- `cargo test -p codebot-runtime --features rpc --offline`: every target passes, including `attention_registry`, `queue_steer`, `turn_context` (4 tests), `attention_approvals`, `attention_prompts` and `queue_controls`. The one exception is `host_wire` (3 tests). That test and `host_ports/engines.rs` belong to another worker and are being edited now; none of them touches RT-A2 code.
- `cargo test -p codebot-contracts --offline`: passes.
- `cargo clippy -p codebot-runtime --features rpc --tests`: no warnings in RT-A2 files.
- vitest `src/main/rust-bridge/runtime-catalog-data.test.ts`: passes. `gen-attention-data.ts --check` reports the data is current.
