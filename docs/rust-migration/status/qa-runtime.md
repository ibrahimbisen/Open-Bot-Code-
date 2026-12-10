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

Open bugs are listed first; the bugs that RT-WIRE and RT-NET2 fixed are at the end.

### #7 (high): the busy-session wait overflows after 50 refusals in a row. Owner: RT-C (drain scheduler)
- Where: `crates/runtime/src/drain_scheduler/start.rs:1196`,
  `(PROVIDER_SESSION_BUSY_RETRY_MS * 2_i64.pow(entry.refusals - 1)).min(PROVIDER_SESSION_BUSY_RETRY_MAX_MS)`.
- Scenario: a provider session answers "busy" to 51 starts in a row (each wait is 2 min after the 4th, so this is
  about 1.6 hours of one stuck session).
- Expected (TS `src/backend/agent/drain-scheduler.ts:538-541`, float math): the wait stays 120 000 ms for ever.
- Actual: `15000 * 2^50` overflows i64. Debug builds panic ("attempt to multiply with overflow"), which takes down
  the scheduler. Release builds wrap: refusal 51 gives a negative wait, and from refusal 64 on the wait is 0. A 0 or
  negative wait becomes 1 ms in `service_clock::timer_delay_ms`, so the scheduler retries the busy session in a
  tight loop. After 2^32 refusals `entry.refusals` (u32) also overflows.
- Fix idea: clamp the exponent (`refusals.min(4)`) or use `checked_pow`/`saturating_mul`.
- Tests: `qa_drain_scheduler.rs` `qa_bug_7_busy_session_backoff_stays_two_minutes_after_fifty_refusals` (ignored)
  and `qa_bug_7_release_arithmetic_of_the_busy_wait` (pins the wrapping values).

### #6 (medium): a request line with a lone UTF-16 surrogate gets an answer without its id. Owner: bridge (p4-core / S0)
- Where: `crates/bridge/src/protocol.rs:77` `parse_incoming` (serde_json refuses `\ud83c` that is not followed by a
  low surrogate), and the TS side `src/main/rust-bridge/client.ts:320` (an answer without a numeric id is dropped).
- Scenario: TS text cut with `.slice()` in the middle of an emoji (for example `clampText` in
  `packages/contracts/src/ipc-conversation-plan.ts`) is sent in a request or in a `runtime:host.reply`.
  `JSON.stringify` writes the lone half as `\ud83c`.
- Expected: an answer with the request's id (the text read with U+FFFD, as `String::from_utf16_lossy` does, or an
  error for that id).
- Actual: `{"id":null,"error":{"code":-32700,"message":"Cannot read the request: unexpected end of hex escape ..."}}`.
  The TS request is never settled and waits for its time limit (30 s; host replies 120 s). A dropped
  `runtime:host.reply` leaves the engine's port call waiting.
- Tests: `qa_host_wire.rs` `qa_bug_6_a_frame_with_a_lone_surrogate_is_answered_with_its_id` (ignored) and
  `qa_bug_6_today_a_lone_surrogate_makes_an_answer_without_id`.

### #9 (medium): `turn_lifecycle::util::parse_iso` reads more than three fraction digits wrongly, and both ISO readers there accept dates V8 refuses. Owner: RT-C
- Where: `crates/runtime/src/turn_lifecycle/util.rs:57-65`: the fraction is `f * 10^(3 - digits)` with a saturating
  subtraction, so `.123456Z` adds 123 456 ms (about 2 minutes) instead of 123 ms.
- Scenario: a delivery `createdAt` or another timestamp with microseconds or nanoseconds (written by a provider,
  SQLite or a Rust `chrono` value, not by `toISOString`).
- Expected (V8 `Date.parse`): the first three digits count, the rest are dropped.
- Actual: `2026-12-09T10:00:00.123456Z` is 123 456 ms late, `.999999999Z` is about 11.6 days late. The queue wait and
  any time computed from it are wrong.
- Also: `parse_iso` and `parse_any_iso` give a time for `2026-12-09T24:00:00.001Z`, `2026-12-09T23:59:60Z`,
  `2026-13-01T00:00:00Z` (`parse_iso`) and an offset `+24:00` (`parse_any_iso`), where V8 answers NaN and TS treats
  the value as missing.
- Tests: `qa_local_time.rs` `qa_bug_9_narrow_date_parsers_never_give_a_wrong_value` (ignored) and
  `qa_bug_9_today_fractions_and_invalid_dates_differ`. The same test checks `parse_any_iso` and `routine_timer::parse_iso`
  against V8 (`dateParses` of the fixture): `routine_timer::parse_iso` gives no wrong value.

### #3 (low): an offset time zone written with U+2212 MINUS SIGN gives no local-time line. Owner: RT-A2
- Where: `crates/runtime/src/delivery/local_time.rs:119` `offset_zone` (only `+` and `-`).
- Expected: Intl (V8, ECMA-402) reads `−05:00` as `-05:00`, so TS `routineLocalTime` adds the line.
- Actual: no line.
- Test: `qa_local_time.rs` `qa_bug_3_unicode_minus_offset_zone` (ignored).

### #4 (low): `routineLocalTime` with date strings that are not ISO, or with years before 1. Owner: RT-A2
- Where: `crates/runtime/src/delivery/local_time.rs` `parse_date` (ISO forms only) and the year printing.
- Expected (V8 `new Date(text)` + Intl): `Wed, 09 Dec 2026 10:00:00 GMT` and `2026-12-09T10:00:00+0100` give a line;
  year 0 prints as `1` and year -1 as `2` (Intl prints the era year).
- Actual: no line for the first two; `0-01-01` and `-1-01-01` for the others.
- The app writes `toISOString()`, so this only matters for values from elsewhere.
- Test: `qa_local_time.rs` `qa_bug_4_date_spellings_v8_reads` (ignored).

### #10 (low): range and zone-name edges of `routineLocalTime`. Owner: RT-A2
- Where: `crates/runtime/src/delivery/local_time.rs` `local_parts` (jiff).
- Expected (V8): a line for every `Date` up to `+275760-09-13T00:00:00Z` (8.64e15 ms); no line for the tz file names
  `posixrules` and `Factory`, which Intl rejects.
- Actual: no line for years after 9999 (jiff's range); a line for `posixrules` (as New York) and `Factory`.
- Test: `qa_local_time.rs` `qa_bug_10_range_and_zone_name_edges` (ignored).

Not a bug: `America/Havana` differs around 2026-11-01 and 2027-03-14 because jiff reads the system zone database
(tz 2026f on this Mac, where Cuba stays on daylight time until 2027-11-07), while Node 24 has tz 2026e. RT-A2 chose
the system database on purpose. `qa_havana_follows_the_system_database` checks that only those dates differ.

### Fixed by RT-WIRE (the QA tests are now plain tests in `qa-runtime-turn-route.test.ts`)
- #1: the closing `codebot/background-work` of a thread whose Rust turn had ended went to the TypeScript loop, which
  never saw the work start, so `backgroundWork()` kept listing it (`rust-turn-route.ts` `#owner`).
- #2: a `codebot/background-process` exit after the Rust turn ended went to the TypeScript loop, and the merge in
  `backgroundProcesses` kept showing the engine's old `running` entry.
- #5: after an engine request timed out (30 s), the route ran the event again on the TypeScript loop (without
  `adoptTurn`) while the engine kept answering port calls of the same request, so both loops completed the turn (two
  `mailbox.markTerminal`). Now the port server refuses late calls and the route hands its turns over.
- #11: `backgroundWork()` appended every entry of the engine's `waiting` probe, with no 100-entry limit
  (TS `turn-lifecycle.ts:568`, `work.slice(-INPUT_LIMITS.agents)`). Over 100 entries the runtime snapshot fails its
  check (`packages/contracts/src/ipc-agent-runtime.ts:329`) and the preload throws "Invalid agent runtime snapshot
  response." Fixed at `rust-turn-route.ts:609`; checked by "QA bug #11" (101 waiting task threads) at 18:46.

### Fixed by RT-NET2
- #8: `Retry-After` dates in forms other than IMF-fixdate were ignored (`feedback_http.rs` `http_date_ms`). The port
  now reads the date with `codebot_workflows::jsdate`, the port of V8's `Date.parse`: RFC 850, asctime, ISO 8601 with
  an offset, `UTC`/`+0100`/`PST` zones and any letter case. A text that names no zone is local time in this computer's
  zone, as in the main process. `qa_bug_8_retry_after_other_date_forms` is a plain test now. Edge tests:
  `tests/retry_after.rs` replays 409 texts in 4 time zones (1636 cases), recorded under Node 24 from the real
  `parseRetryAfterSeconds` by `tools/record-retry-after.mjs`. The wait and the `Date.parse` value are both equal.

## Areas judged solid (no difference found)
- The whole turn loop against TS (27 QA scenarios, see the table above): cancellation mid-tool and mid-stream,
  overlapping and duplicate turns on one thread, late events, steers during tool calls, unicode and huge outputs,
  error texts at the 400-unit limit.
- Boot recovery (15 QA scenarios): restart and reconcile twice, failed reads, cut answers with unicode and
  JS-only whitespace, two agents and two deliveries.
- Busy-session waits for the first 50 refusals; local time at every offset change of 26 zones (DST, 30- and 45-minute
  zones, Lord Howe, Morocco's Ramadan rule, zones that changed rules), `parse_any_iso` and `routine_timer::parse_iso`.
- Bridge frames with escaped surrogate pairs. zod string limits count code points in TS too, so the Rust limits are
  right. Node's timer clamping (negative, NaN, over 2^31-1 ms) is ported in the attention registry and
  `service_clock::timer_delay_ms`.
- "No write before an Unsupported hand-back": no Rust code path answers `unsupported` any more (only the mappings in
  `engines.rs`, `thread_lifecycle/ctx.rs` and `drain_scheduler/start.rs` remain), so there is nothing to test.
- Messaging history tools: the 15 s time limit and its error texts match TS (`messaging.rs:40`, `messaging-threads.ts:230`).
