# QA-RT: independent tests of the runtime ports (turn loop, boot recovery, drain start, TS route, net tools)

QA-RT did not write the code under test. Every finding below has a test that reproduces it. A bug test was
`#[ignore = "QA bug #n"]` (Rust) or `it.fails` (vitest): it states the right behavior. Next to it, an "as it is
today" test pinned the wrong behavior until the fix. All eleven bugs are fixed now; the bug tests are plain tests.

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
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline --test qa_turn_lifecycle --test qa_boot_recovery --test qa_local_time --test qa_drain_scheduler --test qa_host_wire --test qa_net_tools --test date_parse
PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH ~/Developer/heavy-lock.sh node_modules/.bin/vitest run src/main/rust-bridge/qa-runtime-turn-route.test.ts src/main/rust-bridge/qa-runtime-local-time.test.ts
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tests/qa_record_whole_turn.ts      # re-record (real TS loop)
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/runtime/tests/qa_record_boot_recovery.ts
QA_RECORD=1 ~/Developer/heavy-lock.sh node_modules/.bin/vitest run src/main/rust-bridge/qa-runtime-local-time.test.ts
```

## Bugs (most serious first)

No bug is open. #3, #4, #6, #7, #9 and #10 were fixed by REV-RT; #1, #2, #5 and #11 by RT-WIRE; #8 by RT-NET2 (below).

Not a bug: `America/Havana` differs around 2026-11-01 and 2027-03-14 because jiff reads the system zone database
(tz 2026f on this Mac, where Cuba stays on daylight time until 2027-11-07), while Node 24 has tz 2026e. RT-A2 chose
the system database on purpose. `qa_havana_follows_the_system_database` checks that only those dates differ.

### Fixed by REV-RT (the `#[ignore]` marks are removed; every QA bug test is a plain test now)
- #7 (high): the busy-session wait overflowed i64 at 51 refusals in a row (debug: panic; release: a negative wait,
  then 0 from refusal 64, so a tight retry loop). `drain_scheduler/start.rs` `busy_retry_delay_ms` is now
  `min(15000 * 2^(n-1), 120000)` with `checked_pow`/`checked_mul` (an overflow is the 120 s cap, as in the TS float
  maths), and `refusals` uses `saturating_add`. Tests: `qa_bug_7_busy_session_backoff_stays_two_minutes_after_fifty_refusals`;
  unit tests `busy_wait_is_the_js_float_maths_for_every_count` (counts 1 to 2000 and up to `u32::MAX` against the f64
  formula) and `refusal_count_saturates_and_the_wait_stays_two_minutes` (three busy refusals from `u32::MAX - 1`).
  Also `drain_scheduler.rs` `channel_turn_limit`: `saturating_sub`.
- #6 (medium): a request line with a lone surrogate escape got an answer with `id: null`. New crate
  `crates/line-json` (`codebot-line-json`): a line serde_json refuses is read again with U+FFFD for each lone surrogate
  escape (REV-BD's algorithm from the db and browser hosts, the same text as `String::from_utf16_lossy`), and
  `leading_id` reads the id of a line that is still bad. `bridge` `parse_incoming` returns `BadFrame {id, error}`: a
  parse error, a missing or wrong `method` and a too-long frame (`framing.rs` keeps its first 64 bytes) are answered
  with the request's id. Tests: `qa_bug_6_a_frame_with_a_lone_surrogate_is_answered_with_its_id` (the "as it is today"
  test is removed), `bridge/tests/server.rs` `lone_surrogates_and_bad_frames_keep_their_id` and the oversized-frame
  test (id kept), `protocol.rs` and `line-json` unit tests. The same bug was in the other JS-peer line readers; they
  use the crate now, each with a lone-surrogate test: `os` and `remote` sidecars (a bad line is answered with its id),
  `providers` `rpc.rs` (one such line closed the whole ACP or Codex session), `provider-host`, `pipe.rs` (it stopped
  at the first non-UTF-8 byte), `claude` `protocol.rs` `parse_line`, `client.rs` and the transcript readers in
  `sessions.rs`/`slash.rs`, and `workspace/src/local_server.rs` (ready and working lines).
- #9 (medium): `turn_lifecycle::util::{parse_iso, parse_any_iso}` added `.123456` as 123 456 ms and accepted
  `23:59:60`, month 13, `T24:00:00.001` and `+24:00`. Both now are `util::date_parse` = `codebot_workflows::jsdate::parse_local`,
  the V8 `Date.parse` port (fractions truncated to ms, V8's range checks, the legacy forms, a date-time without a zone
  read in the system zone, a date alone in UTC). `util::iso` writes `+010000` / `-000001` years like `toISOString`.
  Tests: `qa_bug_9_narrow_date_parsers_never_give_a_wrong_value`, `qa_bug_9_turn_loop_parsers_equal_v8_for_every_spelling`
  (replaces the "as it is today" test) and the new `tests/date_parse.rs`: recorder `tools/record-date-parse.mjs`
  (Node 24, the real `routineLocalTime` from `delivery-content.ts`), fixture `tests/fixtures/date-parse.json`: 397
  `Date.parse` texts in UTC, Asia/Kolkata and America/New_York (fractions, leap seconds, month 13, `24:00`, offsets,
  expanded years, RFC and legacy forms, NUL), 17 `toISOString` values and 2202 `routineLocalTime` cases. The table
  found two more differences in `codebot-workflows`, fixed: V8 stops reading a date at a NUL (`jsdate.rs`), and ICU's
  `SystemV/*DT` zones have standard time before 1902 and other 1974/1975 dates (`zone.rs` `system_v_zone`, checked
  against `crates/workflows/tests/fixtures/system-v.json`, every change 1890 to 2040 recorded from Node 24).
- #3, #4, #10 (low): `delivery/local_time.rs` now re-exports `codebot_workflows::local_time::{parse_date,
  routine_local_time}`, which reads dates with the V8 `Date.parse` port and zones with the ICU zone list
  (`codebot_workflows::zone`: U+2212 offsets accepted, `posixrules`/`Factory`/`localtime` refused, instants past
  jiff's range moved by 400-year cycles). `workflows/src/local_time.rs` now prints the era year for years before 1
  (year 0 as `1`, -1 as `2`, as Intl does). Tests: `qa_bug_3_unicode_minus_offset_zone`,
  `qa_bug_4_date_spellings_v8_reads`, `qa_bug_10_range_and_zone_name_edges` and `date_parse.rs`
  `routine_local_time_matches_v8`.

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
