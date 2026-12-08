# p3-runtime status

## Done
- `docs/rust-migration/agent-runtime-plan.md`: sub-module map, mermaid graph, port order, conformance strategy, Effect to tokio table, TS call points.
- `crates/runtime` (library, no adapter, no flag needed because nothing calls it):
  - `plan_continuation.rs`: all heuristics (ASKS_TO_CONTINUE, NAMES_NEXT_STEP, ANNOUNCES_WORK, STATES_WORK, Portuguese, PROMISES_WORK with hand-made variable lookbehind), the five continuation prompts, the chain state machine (limit 5, finish-check limit 3, next-step limit 2).
  - `context_budget.rs`: budget logic (threshold 0.65, ineffective/failed/repeated limits, reserve/claim/finish, display flags that affect decisions), error codes returned instead of emitted. Timers and provider requests left out.
  - `usage_pricing.rs`: price table and `estimate_usage_cost` with the exact `basis` JSON text.
  - `js_text.rs`: JS text semantics helpers.
- Conformance: `tests/conformance.rs` replays fixtures recorded from the TS code: about 1,900 texts, 400 plan traces, 400 budget traces, 25k pricing cases. All pass.

## Next (in order)
1. Port delivery-content prompts, turn-context, finish-check, tool-catalog (pure text, add recorders).
2. usage-collection / usage-limit-gate pure parts with an injected clock.
3. Adapter `src/main/rust-bridge/runtime.ts` + `runtime:*` endpoints in codebot-core (state owned by Rust).
4. Async compaction runner (tokio service).

## Open problems
- Fixtures are about 10 MB (pricing 6 MB). Shrink the pricing token sets if the repo size matters.
- Budget fixtures use a stub client with mode "request" only; handoff/native modes are untested.

## Run
`bun crates/runtime/tools/record-fixtures.ts` (regenerate), then
`CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p3-runtime CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only /Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-runtime`.
