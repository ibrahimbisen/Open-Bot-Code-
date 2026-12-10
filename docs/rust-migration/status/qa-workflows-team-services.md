# QA-WT: workflows, team, services (independent tests)

Tester: QA-WT. Scope: `crates/workflows` (schedule, answers, project rules), `crates/team` (host, store, tz), the
finished skill methods of `crates/services`, and their TypeScript routing. Only new test files were added; no product
code was changed. Every bug below has a test that fails today and is marked `#[ignore = "QA bug #n"]` (Rust) or
`it.fails` (vitest), so the suites stay green until the fix lands; remove the mark with the fix.

Reference engine: the app's own Electron 45.3.0 (`ELECTRON_RUN_AS_NODE=1 node_modules/electron/dist/...`): Node
24.22.2, V8 15.6, ICU 78.2, tzdata 2026e. The vitest runs use Node 24.24 (same ICU major, tzdata 2026e).

## How to run

```sh
cargo test -p codebot-workflows --offline --test qa_schedule --test qa_rules --test qa_answers -- --include-ignored
cargo test -p codebot-team --offline --test qa_host --test qa_tz -- --include-ignored
cargo test -p codebot-services --offline --test qa_skill_paths
# probes in $CARGO_TARGET_DIR/debug (workflows-probe, codebot-main-db)
CARGO_TARGET_DIR=... vitest run src/main/rust-bridge/qa-workflows-schedule.test.ts \
  src/main/rust-bridge/qa-workflows-answers.test.ts src/main/rust-bridge/qa-workflows-framing.test.ts \
  src/main/rust-bridge/qa-services-skill-paths.test.ts
node crates/workflows/tests/qa/record-tz-offsets.cjs   # re-record tz-offsets.json from the running engine
```

## Bugs (ranked)

### #9 (high, security, TypeScript side; flag off differs from flag on): skill lock slug leaves the workspace

- Where: `src/main/skill-marketplace-service.ts` `isLockEntry` (~line 1288: `slug` is any string; only `folders`
  are checked with `SKILL_FOLDER_PATTERN`), `assertSkillPaths` (~1334, refuses links only), `removeFolder` (~861,
  `rm(target, { recursive: true, force: true })`).
- Scenario: `.codebot/skills-lock.json` in the agent workspace (the agent can write it) holds an entry with
  `"slug": "../../../victim"`; the user removes that skill.
- Expected (Rust port, `skill_lock.rs` `check_entry_folders` / `is_plain_folder_name`): "The installed skill record is
  invalid. It was left unchanged.", nothing removed. Actual on the TypeScript path (CODEBOT_RUST_SERVICES off, or
  `RustServicesNotRun` fallback when the sidecar is busy or missing): `<workspace>/../victim` is removed recursively.
- Tests: `src/main/rust-bridge/qa-services-skill-paths.test.ts` (`it.fails` + a test that shows the removal today),
  `crates/services/tests/qa_skill_paths.rs` (Rust refuses; passes).
- Fix idea: check `slug` like the folders (`SKILL_FOLDER_PATTERN`) in `isLockEntry`, or resolve and require the target
  inside the workspace in `assertSkillPaths`.

### #6 (high for the first item): JS vs Rust white space in the team host (and one workflows function)

JS `trim` removes U+FEFF and keeps U+0085; Rust `str::trim` keeps U+FEFF and removes U+0085.
- Sign-in limit bypass: `crates/team/src/auth.rs:270` (`RateLimiter::check` keys on `username.trim()`), while
  `TeamStore::login` (`store.rs:1230`) looks the member up with `js_trim`. With CODEBOT_RUST_TEAM on, after 5 failed
  sign-ins "owner.one\u{feff}", "owner.one\u{feff}\u{feff}", ... each start a fresh counter for the same account.
  TS: 429 for all of them (key `username.trim().toLowerCase()` is "owner.one"). Rust: 400 (tries go on). Mixing
  U+FEFF with spaces at either end gives more names than the limiter holds, so one address gets up to
  `RATE_LIMIT_CAPACITY` (10,000) x 5 password guesses per 15 minutes for one account instead of 5.
- `host.rs:679` `string_field` (`!text.trim().is_empty()`): username "\u{feff}" gives Rust "The username or password
  is incorrect." (and counts a try), TS "username is required."; password "\u{feff}" likewise; username "\u{85}" gives
  Rust "username is required.", TS "The username or password is incorrect.".
- `host.rs:736` `first_header_value` (`.trim()`): protocol header "8\u{85}" (Node gives a raw 0x85 byte as U+0085)
  passes in Rust (200), TS answers 400 `protocol_error` (`Number("8\u0085")` is NaN).
- `crates/workflows/src/project.rs:49` `validate_name` trims U+0085 ("\u{85}" is refused, TS keeps it). Not on an app
  path today (probe method `workflows:project.name` only).
- Tests: `crates/team/tests/qa_host.rs` (3 ignored; the ASCII control passes), `crates/workflows/tests/qa_rules.rs`
  (1 ignored).
- Fix idea: use a `js_trim` (as `store.rs:539` does) in `auth.rs`, `host.rs` and `project.rs`.

### #10 (high): a workflow check with a non-ASCII value panics

- Where: `crates/workflows/src/answers.rs:858` `unquote`: `let inner = &value[1..value.len() - 1];` runs before the
  quote test, with byte indexes.
- Scenario: a check node "title = café", "title is ſtraße", "title contains 😀", "title = é" (the compared value starts
  or ends with a character of 2+ UTF-8 bytes). Found by the seeded fuzz (`" is  iſ TagséTags😀"`).
- Expected (TS `parseWorkflowCheck`): the parsed check. Actual: panic "byte index N is not a char boundary".
  `plan.rs:287` reads node checks with `parse_check`, so with CODEBOT_RUST_WORKFLOWS on the Rust plan of every run with
  such a check fails ("The endpoint panicked.") and TS plans it instead (logged); without TS (Tauri) the run cannot be
  planned. The probe process exits.
- Tests: `crates/workflows/tests/qa_answers.rs` (1 ignored, control passes), `qa-workflows-answers.test.ts`
  ("checks whose values start or end with a non-ASCII character", `it.fails`).
- Fix idea: take `inner` only after `first`/`last` are known quotes, with `first.len_utf8()` / `last.len_utf8()`.

### #1 (high): stale tz rules in the schedule (chrono-tz 0.10.4 = tzdata 2025b; the app has 2026e)

- Where: `crates/workflows/src/schedule.rs:9` (`chrono_tz::Tz`), `Cargo.toml` `chrono-tz = "0.10"`.
- Scenario: daily or one-time routines in zones whose rules changed in tzdata 2026a-e. 7 zones differ 2025-2031:
  Africa/Casablanca and Africa/El_Aaiun (+00 after Ramadan 2026, chrono-tz +01), America/Vancouver, Edmonton, Inuvik,
  Winnipeg (no fall-back on 2026-11-01), Europe/Chisinau (transition hour).
- Expected vs actual: Casablanca daily 09:00 after 2026-12-09: TS 2026-12-09T09:00Z, Rust 08:00Z; Vancouver daily
  09:00: TS 16:00Z, Rust 17:00Z; once 2027-01-15 09:00 Casablanca: TS 09:00Z, Rust 08:00Z. Routines fire an hour off
  today (2026-12-09).
- Tests: `crates/workflows/tests/qa_schedule.rs` (`chrono_tz_offsets_match_v8_2025_to_2031` against
  `tests/qa/tz-offsets.json`, recorded by `tests/qa/record-tz-offsets.cjs`; Casablanca case),
  `qa-workflows-schedule.test.ts` ("daily and one-time routines in zones whose rules changed").
- Note: `local_time.rs` already moved `routineLocalTime` to jiff (system tz database) for the same reason; the
  schedule still uses chrono-tz.

### #4 (high, app-wide transport; found here, belongs to the DB bridge): U+2028/U+2029 cut reply lines

- Where: `src/main/rust-bridge/db-sync.ts:37` (worker: `createInterface(...).on("line")`) and
  `src/main/rust-bridge/workflows.ts:68` (`RustWorkflowsClient`, test helper today). node:readline ends a line at
  U+2028 and U+2029 too; serde_json writes them raw. Both halves fail `JSON.parse` and are dropped.
- Scenario: any synchronous DB call whose reply holds U+2028 (pasted text: a memory, a workflow title, a routine prompt).
- Expected: the reply. Actual: the main thread is blocked in `Atomics.wait` for the whole time-out (60 s in the app),
  then "The database helper did not answer ..."; the row was written anyway, so from then on every reply that holds
  the row (each list of that agent's memories) times out the same way. `RustWorkflowsClient` never settles.
- Tests: `src/main/rust-bridge/qa-workflows-framing.test.ts` (3 `it.fails`, controls pass; reproduced with the memory
  area, `CODEBOT_RUST_DB_MEMORY=1`, and the 5 s time-out of the test).
- Fix idea: split on "\n" only (as `RustBridgeClient` in client.ts does), or escape U+2028/U+2029 on the Rust side.

### #2 (medium): time zone names V8 accepts

- Where: `schedule.rs:445` `parse_timezone` (`timezone.parse::<Tz>()`: exact case, no offsets, no SystemV, although the
  `case-insensitive` feature is on); `crates/team/src/tz.rs:4` (no offset zones; the fixture `tz-names.json` was recorded
  on node 20, which refused them).
- Expected (Electron 45): "america/new_york", "UTC" in any case, "SystemV/EST5", and offset zones "+01", "+0100",
  "+01:00", "-05:30", "-00:00", "+2359", "\u{2212}01:00" are valid. Rust: "The routine timezone is invalid."; team drops
  a message time zone or answers "Invalid analytics time zone.".
- Tests: `qa_schedule.rs` `time_zone_names_that_v8_accepts`, `crates/team/tests/qa_tz.rs`, 3 `it.fails` in
  `qa-workflows-schedule.test.ts`. Names both refuse ("+24:00", "+1:00", "UTC+1", "Local", "") match.

### #3 (medium): interval anchors read unlike `Date.parse`

- Where: `schedule.rs:306` `parse_js_date` (ISO only, calendar-checked, trims, no-offset date-time read as UTC).
- Expected (V8): "2026-02-30T00:00:00Z" and "2026-02-30" (rolls to March 2), "Tue, 08 Dec 2026 10:00:00 GMT",
  "12/08/2026", "+002026-12-08T10:00:00Z" are valid anchors; " 2026-12-08T10:00:00Z" is NaN (invalid);
  "2026-12-08T10:00:00" is local time of the computer. Rust: the first five are "The routine schedule is invalid.",
  the leading space is accepted, the last is UTC. Anchors come from the routine tools too (agent input); normalize
  keeps any text that `Date.parse` reads.
- Tests: `qa_schedule.rs` `interval_anchors_read_like_date_parse`, 3 `it.fails` in `qa-workflows-schedule.test.ts`
  (one sets `process.env.TZ = "America/Chicago"`).

### #7 (low): empty team file check

- Where: `crates/team/src/store.rs:1483` `is_empty_stored_file` (Rust `trim`).
- Expected (TS `isEmptyStoredFile`): a file of only U+FEFF (and "\u{feff}\r\n", "\0\u{feff}\0") is empty: set aside,
  start unconfigured. Rust: "cannot read ... The file is damaged." and the host does not start. A file of only U+0085:
  TS damaged, Rust sets it aside.
- Test: `qa_host.rs` `a_file_of_only_a_byte_order_mark_is_empty_and_one_of_next_line_is_damaged`.

### #8 (low): damaged team file message lacks the path

- Where: `store.rs:818,832` `parse_loaded("the team server file", ...)`.
- Expected (TS `parseStoredJson(this.#path, ...)`): "OpenBot Code cannot read /path/team-server.json. The file is
  damaged." Actual: "OpenBot Code cannot read the team server file. The file is damaged." (`team:host.open` path).
- Test: `qa_host.rs` `the_damaged_file_message_names_the_file`.

### #5 (low): error text at the end of the JS date range

- `next_occurrence` for an hourly routine one hour before 8.64e15 ms: TS throws "Invalid time value"
  (`toISOString` of an invalid Date), Rust "The schedule has no occurrence within the next five years.".
- Test: `qa-workflows-schedule.test.ts` "the error text at the end of the date range" (`it.fails`).

## Fixes (REV-WT, 2026-12-09)

The marks are gone from the tests of every fixed bug (Rust `#[ignore]`, vitest `it.fails`); the tests pass.

- #1: the schedule no longer uses chrono-tz. `crates/workflows/src/zone.rs` resolves a name the V8 way and takes the
  rules from jiff (the system tz database on macOS and Linux, jiff's bundled 2026f copy on Windows). schedule.rs,
  local_time.rs and `jsdate` use it. `chrono_tz_offsets_match_v8_2025_to_2031` stays ignored: it checks the chrono-tz
  crate, which no product code uses now. Its replacement, `crates/workflows/tests/zone.rs`
  `offsets_match_v8_2025_to_2031`, replays the same `tests/qa/tz-offsets.json` through `Zone` and passes. This Mac has
  tzdata 2026f, one release newer than the recording: Cuba stays on daylight time (-04) through the winter of 2026-27
  there, so America/Havana differs from V8 (2026e) from 2026-11-01 to 2027-03-14 and Rust follows the newer rule. The
  test accepts either offset in that window.
- #2: `zone.rs` holds the V8 name list (`crates/workflows/data/v8-time-zones.txt`, 638 names with their canonical
  form, recorded from Electron 45 by `tests/ts/record-zone-names.cjs`), the ICU-only names (ACT, AET, US/Pacific-New,
  ...), the 13 SystemV zones with their POSIX rules, and the ECMA-402 offset zones (also with U+2212). Team `tz.rs`
  uses the same code (`codebot-team` depends on `codebot-workflows` now). `tz-names.json` was re-recorded with
  Electron (1874 names). One difference to note: Electron 45 accepts `Factory` and node 24 refuses it; both sides here
  refuse it (`zone::REFUSED`), as `time_zone_names_both_refuse` expects.
- #3: `parse_js_date` is `jsdate::parse_local`: the full V8 `Date.parse` (ISO first, then the legacy parser), local
  time through the computer's zone with ICU's rule for gaps and repeats, the +10 day check, TimeClip.
- #4: `workflows-probe` writes U+2028 and U+2029 as `\u2028` and `\u2029`, and `RustWorkflowsClient` ends lines at
  "\n" only. The `db-sync.ts` part belongs to the DB stream.
- #5: `zoned_parts` throws "Invalid time value" past 8.64e15, like `toISOString`.
- #6: one `js_trim` (`codebot_team::js`) in `auth.rs` (the limit key), `host.rs` (`string_field`, headers),
  `support.rs`, `store.rs`; `project.rs` and `nodes.rs` use `graph::js_trim`.
- #7: `is_empty_stored_file` uses `js_trim`. #8: the message names the file (`StoreIo::describe`).
- #10: `unquote` slices only after both ends are known one-byte quotes. The probe also answers a panic with -32603
  "The endpoint panicked." instead of exiting.
- #9 (services, TypeScript) is routed to SVC2 in `integration-health.md`.

## Judged solid (tests pass)

- DST logic of the schedule: daily, hourly, every-n, custom cron, once and collapse across spring/fall changes in 14
  zones (New York, London, Berlin, Lord Howe, Chatham, St Johns, Kathmandu, Santiago, Havana, Beirut, Troll, Apia,
  Asuncion, Tehran), all equal to TS.
- Cron parsing and all error texts; schedule shapes and their texts; validate vs stored validation; normalize.
- Team: sign-in limit after ASCII trim and lower case; `jsdate::parse` validity equals Electron 45 V8 on all 18,756
  fixture texts; tz names in any case and SystemV links.
- Services: local skill IDs (`LOCAL_ID`) refuse traversal and odd forms for revisions, bundle and withdraw; lock
  entries with traversal slugs are refused by uninstall and set_enabled, the lock and outside folders stay.
- Project rules: the project service port uses `js_trim`; `folder_inside` equals `folderInside`.
- Answers, templates and checks (`qa-workflows-answers.test.ts`, TS on V8 vs the probe): 1,600 seeded random
  specs, checks, templates and template-name calls over an alphabet of JS/Rust white-space and case-fold specials
  (ſ, K U+212A, İ, ı, ß, ẞ, Σ/ς, ﬀ, U+0085, U+FEFF, U+2028, astral), 222 check/answer pairs and 30 reply readings:
  all equal except the 50 comparisons where bug #10 stops the probe. A second replay found no other panic site.

## Not covered

- Team flag-on vs flag-off HTTP differential through `runRustFront`, revision conflicts under concurrent writers,
  codec v1-v10 round trips beyond the existing fixtures, routine scheduler/timer recovery after a restart.
