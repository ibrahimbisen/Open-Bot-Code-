# QA-RT: independent tests of the runtime ports (turn loop, boot recovery, drain start, TS route, net tools)

QA-RT did not write the code under test. Every finding below has a test that reproduces it. A bug test is
`#[ignore = "QA bug #n"]` (Rust) or `it.fails` (vitest): it states the right behavior and fails today. Next to it,
a passing "as it is today" test pins the current wrong behavior, so the bug test cannot pass for a wrong reason.

## Tests added (all new files)

| File | What it checks |
|---|---|
| `crates/runtime/tests/qa_record_whole_turn.ts` + `fixtures/qa-whole-turn.json` | Recorder. It runs the REAL TS `TurnLifecycle` through RT-C's harness, with the scenario module swapped by `mock.module`, so RT-C's fixture is never touched. 27 scenarios, 2882 calls. |
| `crates/runtime/tests/qa_turn_lifecycle.rs` | Replays the 27 scenarios: interrupt mid-tool, mid-stream and with keepRecoverable; interrupt then a new turn; forgetAgent and settleOrphanedTurn mid-turn; two overlapping turns on one thread; duplicate started and completed events; events after completion; unread steers during a tool; a user message mid-tool; unicode, NUL and U+2028 deltas; a 410 k-char answer; 1 MB command output; JS-whitespace and zero-width answers; the 400-unit error boundary with an emoji; plans with unicode over the limits; microsecond and offset `createdAt`. **All match.** |
| `crates/runtime/tests/qa_record_boot_recovery.ts` + `fixtures/qa-boot-recovery.json` | Recorder. It is RT-C's boot harness copied unchanged, with 15 QA scenarios. |
| `crates/runtime/tests/qa_boot_recovery.rs` | Replays them: restart twice; reconcile twice; two agents of two providers; unicode, JS-whitespace, zero-width and huge cut answers; failed and unreadable history reads, each read twice; a turn still open in the history; interrupted and unknown history statuses; two deliveries in one turn; orphanDeliveriesOfAgent. |
| `src/main/rust-bridge/qa-runtime-local-time.test.ts` + `fixtures/qa-local-time.json` | The V8 truth (Node 24, tz 2026e) for `routineLocalTime`. It covers every UTC-offset change of 26 zones in 2024 to 2031 and 2037 to 2040, probed at -1 min, -1 ms, 0, +1 ms, +1 min and +1 h. It also covers date and zone spellings, and `Date.parse` of 31 timestamp spellings. A plain run checks that the fixture is still what V8 answers. |
| `crates/runtime/tests/qa_local_time.rs` | Checks the Rust `routine_local_time`, `parse_date`, `turn_lifecycle::util::{parse_iso, parse_any_iso}` and `routine_timer::parse_iso` against that fixture. |
| `crates/runtime/tests/qa_drain_scheduler.rs` | Drives the real `DrainScheduler` through 50 to 70 busy-session refusals in a row, with the recorded TS answers of `session-busy-retries`. |
| `crates/runtime/tests/qa_host_wire.rs` | Sends the real bridge server the exact bytes that `JSON.stringify` writes. |
| `crates/runtime/tests/qa_net_tools.rs` | `Retry-After` decoding of the feedback client against V8's `parseRetryAfterSeconds`. |
| `src/main/rust-bridge/qa-runtime-turn-route.test.ts` | `RustTurnRoute` with an engine double that keeps the same probe sections as `engines.rs::turn_probe`. |

How to run:
```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline --test qa_turn_lifecycle --test qa_boot_recovery --test qa_local_time --test qa_drain_scheduler --test qa_host_wire --test qa_net_tools            # add `-- --include-ignored` to see the bugs fail
PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH ~/Developer/heavy-lock.sh node_modules/.bin/vitest run src/main/rust-bridge/qa-runtime-turn-route.test.ts src/main/rust-bridge/qa-runtime-local-time.test.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tests/qa_record_whole_turn.ts      # re-record (real TS loop)
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tests/qa_record_boot_recovery.ts
QA_RECORD=1 ~/Developer/heavy-lock.sh node_modules/.bin/vitest run src/main/rust-bridge/qa-runtime-local-time.test.ts
```

## Bugs (most serious first)

BUGS_PLACEHOLDER

## Areas judged solid (no difference found)
SOLID_PLACEHOLDER
