# QA-BD: browser crate and main database (independent test pass)

Worker QA-BD tested the browser crate (`crates/browser`, browser bridge TS) and the main database (`crates/db`, all
areas, sync bridge and TS routing) against the TypeScript originals. No product code was changed. Each bug below has a
test that fails today (`it.fails` in vitest, `#[ignore = "QA bug #n"]` in Rust) and a "(today)" test that pins the
current behaviour, so the suites stay green until a fix lands. When a bug is fixed, its "(today)" test starts to fail
and its tracked test starts to pass: delete the "(today)" test and drop the `.fails` / `#[ignore]`.

## Test files (all new)

| File | Tests | Needs |
| --- | --- | --- |
| `src/main/rust-bridge/qa-db-transport.test.ts` | 10 (bugs 1-5) | `codebot-main-db` |
| `src/main/rust-bridge/qa-db-search.test.ts` | 4 (bug 11) | `codebot-main-db` |
| `src/main/rust-bridge/qa-browser-host.test.ts` | 4 (bugs 6-7) | `codebot-browser-host` |
| `src/main/rust-bridge/qa-browser-pages-chrome.test.ts` | 4 (bugs 8-9) | host + test Chrome (`CB_BROWSER_ROOT`) |
| `src/main/rust-bridge/qa-browser-scrub.test.ts` | 2 (TS reference for bug 10) | nothing |
| `crates/browser/tests/qa_scrub.rs` | 3 (bug 10; 1 ignored) | nothing |

Run (one command per lock call):

```sh
. ~/.cargo/env
~/Developer/heavy-lock.sh cargo build -p codebot-db --bin codebot-main-db --offline
~/Developer/heavy-lock.sh cargo build -p codebot-browser --bin codebot-browser-host --offline
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
export CB_BROWSER_ROOT=$HOME/Developer/browser-test-root   # Chrome for Testing 158 under chrome/
~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/qa-db-transport.test.ts \
  src/main/rust-bridge/qa-db-search.test.ts src/main/rust-bridge/qa-browser-host.test.ts \
  src/main/rust-bridge/qa-browser-pages-chrome.test.ts src/main/rust-bridge/qa-browser-scrub.test.ts
~/Developer/heavy-lock.sh cargo test -p codebot-browser --offline --test qa_scrub -- --include-ignored   # shows bug 10
```

## Bugs, most severe first

| # | Severity | Area | Short |
| --- | --- | --- | --- |
| 3 | high | db sync bridge | A thread over 16 MiB is committed by Rust but the call fails; reading it back fails |
| 1 | high | db sync bridge | A lone surrogate in any parameter freezes the main thread for the timeout (60 s), nothing is written |
| 7 | high | browser bridge | After the host process dies, every later browser call hangs forever |
| 2 | medium-high | db sync bridge | After a timed-out call, the next call returns the previous call's reply |
| 8 | medium (privacy) | browser pages | Filled card number in page title / URL reaches the model on hosted pages |
| 6 | medium | browser host | A lone surrogate in a browser call: the call never settles |
| 4 | medium | db sync bridge | After the db helper dies, every routed call fails until the app restarts |
| 5 | medium | db + DeltaBuffer | "database is locked" during a streamed save throws instead of being retried |
| 11 | low-medium | db projects (and threads) | Title search with a Turkish/Azeri/Lithuanian system locale misses chats on the Rust path |
| 9 | low | browser pages | A hosted snapshot can exceed the 128 KiB bound that TS guarantees |
| 10 | low (privacy) | browser scrub | A short typed secret next to a non-letter "Alphabetic" character is not hidden |

### Bug 1: lone surrogate in a database parameter

- Test: `qa-db-transport.test.ts` "QA bug #1".
- Scenario: `db:browser.profileCreate` with name `"Cut emoji \uD83D"` (a string cut with `.slice` inside an emoji), switch on.
- Expected (TS): node:sqlite stores the name with U+FFFD; the call returns at once.
- Actual: the call blocks the calling thread until the timeout (60 s by default, the main process) and then throws
  "The database helper did not answer ... in N ms."; nothing is stored.
- Cause: `JSON.stringify` writes the lone surrogate as `\ud83d`; serde_json refuses that escape and
  `crates/db/src/bin/main_db.rs:19` skips a line it cannot parse (`else { continue }`) without any reply.
  Fix idea: answer unparseable lines with an error that carries the id (parse the id leniently), or replace lone
  surrogates (`toWellFormed()`) in `db-sync.ts` before sending.

### Bug 2: late reply delivered to the next call

- Test: `qa-db-transport.test.ts` "QA bug #2" (POSIX). A stand-in helper (Node script written by the test) answers each
  request after a set delay, so the order of events is fixed: call `slow` (3 s) times out at 2 s, call `fast` starts
  right after, and the late reply of `slow` arrives while `fast` waits.
- Expected: `fast` returns its own reply (or times out).
- Actual: `fast` returns `{echo: "slow"}`, the reply of the previous call.
- Real helper: the same happens when a write waits on another connection's lock past the timeout: `profileCreate`
  times out and, in most runs, the next `profileList` returned the created profile. In one run it got its own list
  although `profileCreate` had timed out and was answered while `profileList` waited; most likely both replies came in
  one chunk and the worker wrote the second over the first in the shared buffer before the caller read it. So the
  result depends on timing (which is why the test uses the stand-in); a reply written while the caller reads could
  also be torn (not observed).
- Cause: the worker in `src/main/rust-bridge/db-sync.ts:37-43` hands any reply line to whoever waits; the reply `id` is
  never compared with the id of the waiting call (`db-sync.ts:103`), and a reply nobody waits for still overwrites the
  buffer. Fix idea: keep the id being waited for, drop replies with another id, and only write the buffer while a call
  waits.

### Bug 3: a thread over 16 MiB

- Test: `qa-db-transport.test.ts` "QA bug #3" (200 messages of 90 KB).
- Expected (TS): `persistConversation` and `readConversation` work.
- Actual: `persistConversation` commits all 200 messages but throws "The database reply is too large."; every later
  `readConversation` of that thread throws the same, so the thread cannot be opened on the Rust path.
- Cause: the shared reply buffer is 16 MiB (`db-sync.ts:14`, `reply()` at `:23-32`), and
  `crates/db/src/conversation_writer.rs:336` returns the whole written snapshot. Fix idea: return only the revision
  from the write, and grow the buffer (or stream large replies in parts) for reads.

### Bug 4: db helper death is permanent

- Test: `qa-db-transport.test.ts` "QA bug #4" (POSIX; the helper is killed with SIGKILL).
- Expected: the area keeps working (restart the helper or fall back to TS).
- Actual: every routed call throws "The database helper stopped." until the app restarts.
- Cause: `db-sync.ts:44-52` records the death and answers every later call with it; nothing in `db-startup.ts`
  restarts the helper or clears the `set*Rust` hooks.

### Bug 5: busy database during a streamed save

- Test: `qa-db-transport.test.ts` "QA bug #5" (another connection holds the write lock; DeltaBuffer flushes 9 KB).
- Expected (TS): `isStorageFailure` sees `ERR_SQLITE_ERROR` with errcode 5, the delta stays buffered for the next flush,
  nothing is thrown.
- Actual (`CODEBOT_RUST_DB_THREADS`): `buffer()` throws `RustBridgeRpcError: database is locked`.
- Cause: `src/backend/agent/delta-buffer.ts:22-23` checks `code === "ERR_SQLITE_ERROR"` and `errcode`; the bridge error
  (`db-sync.ts:111-119`) has only the JSON-RPC code -32603. Fix idea: send the SQLite extended code in the error data
  and map it to `code`/`errcode` in `RustBridgeRpcError`, or teach `isStorageFailure` the bridge error.

### Bug 6: lone surrogate in a browser host call

- Test: `qa-browser-host.test.ts` "QA bug #6".
- Scenario: `pageContains(tab, "Cut emoji \uD83D")`.
- Expected: a reply (an error is fine).
- Actual: no reply ever; the promise never settles (`RustBrowserHost.call` has no timeout). The same call without the
  surrogate is answered.
- Cause: `crates/browser/src/main.rs:37-39` skips a line serde_json cannot parse. Same fix ideas as bug 1.

### Bug 7: browser host death

- Test: `qa-browser-host.test.ts` "QA bug #7" (POSIX; the host is killed with SIGKILL).
- Expected: later calls are rejected (or the host is restarted).
- Actual: calls pending at the exit are rejected ("codebot-browser-host exited", `browser.ts:374-378`), but every call
  made afterwards never settles: agent browser tools hang.
- Cause: `src/main/rust-bridge/browser.ts:374` (`once("exit")`) only rejects the calls pending at that moment;
  `call()` (`:386`) keeps writing to the dead stdin, whose error is swallowed (`:353`). The shared host
  (`browser-signals.ts`) is never replaced. Fix idea: remember the exit and reject new calls at once; restart the host.

### Bug 8: card number in title and URL of a hosted page

- Test: `qa-browser-pages-chrome.test.ts` "QA bug #8" (real host + test Chrome, local page titled
  `Card 4242 4242 4242 4242 saved` at `/receipt?card=4242424242424242`, card registered like `fillHostedCard` does).
- Expected (TS engine): `snapshot()` and `pageStatus()` report `Card •••• 4242 saved` and a URL without the number
  (`CardValueScrub.snapshot` scrubs every string; `pageStatus` scrubs title and URL). The host's own `snapshot` reply
  does the same.
- Actual: the hosted engine reports the title and URL in clear text.
- Cause: `src/backend/browser-rust-pages.ts:251,266-267` (snapshot) and `:289-290` (pageStatus) take title and URL
  from `route.host.location()`, i.e. the host `url` method (`crates/browser/src/host.rs:670`), which does not scrub;
  they are not passed through `inner.scrubText` either. Typed secrets (`documentSecret`) are affected the same way
  (e.g. after `history.pushState` puts them in the URL).

### Bug 9: hosted snapshot over 128 KiB

- Test: `qa-browser-pages-chrome.test.ts` "QA bug #9" (64 fields with 2,000-character values, 10 console errors).
- Expected (TS): `boundSerializedSnapshot` keeps the whole serialized `BrowserSnapshot` within 128 KiB (it drops
  elements to make room for diagnostics and actions).
- Actual: the host bounds only its own part (`crates/browser/src/snapshot.rs:805`, called at `host.rs:689-690`);
  `browser-rust-pages.ts:262-276` then adds diagnostics, actions, title, URL and `bounds: null` per element without
  bounding again, so the snapshot exceeds 128 KiB.

### Bug 10: scrub word boundary

- Tests: `crates/browser/tests/qa_scrub.rs` (ignored test shows it), reference outputs in `qa-browser-scrub.test.ts`.
- Scenario: typed secret `pw1` (shorter than 4, so it must stand alone); text `Ⓐpw1` (U+24B6, So) or `pw1ि` (U+093F, Mc).
- Expected (TS `(?<![\p{L}\p{N}])...(?![\p{L}\p{N}])`): `Ⓐ•••`, `•••ि`.
- Actual: unchanged, the secret stays visible.
- Cause: `crates/browser/src/scrub.rs:28` uses `char::is_alphabetic`, which also counts Other_Alphabetic marks and
  symbols. Fix: test the general category Letter (`L*`) or numeric (`N*`) instead.

### Bug 11: title search and the system locale

- Test: `qa-db-search.test.ts` "QA bug #11" (title `IŞIK Planı`, query `ışık` or `IŞIK`, Turkish default locale).
- Expected (TS): the query and the stored title are both lowercased with `toLocaleLowerCase()`
  (`project-chat-queries.ts:245`, SQL function `codebot_lowercase` in `database-core.ts:101-102`), so the chat is found.
- Actual (`CODEBOT_RUST_DB_PROJECTS`): the Rust connection's `codebot_lowercase` uses `str::to_lowercase`
  (`crates/db/src/store.rs:249-251`), which has no locale (`IŞIK` -> `işik`), while the query is still lowercased by TS
  (`ışık`): no match. Same function in the attachment-name search (`conversation_queries.rs:1034`, threads area).
  With an English/C locale both paths agree (control test). The test stands in for a Turkish default locale by passing
  `tr-TR` to `toLocaleLowerCase` and checks that a real Node process under `LANG=tr_TR.UTF-8` gives the same result.
  Fix idea: let TS pass its lowercased title form, or register the Rust function with the locale TS uses (ICU).

## Fixes (REV-BD, 2026-12-09)

All 11 bugs are fixed. Each tracked test now runs as a plain test named "QA bug #n (fixed): ..."; every "(today)" twin
was deleted and the `it.fails` / `#[ignore]` dropped.

| # | Fix | Where |
| --- | --- | --- |
| 1, 6 | A request line with a lone surrogate escape (`\ud83d`) is read again with U+FFFD in its place (what `node:sqlite` stores); a line that still cannot be parsed is answered with an error carrying its `id` (db `INVALID_PARAMS`, browser `BAD_REQUEST`); bytes that are not UTF-8 no longer end the reader | `crates/db/src/line_json.rs` (also used by the agent db host, `protocol.rs`), `crates/browser/src/line_json.rs`, both `main` loops |
| 2 | Requests carry ids; the worker hands each caller only the reply with its own id and drops late replies | `src/main/rust-bridge/db-sync.ts` |
| 3 | Replies cross from the worker through a `MessageChannel` (`receiveMessageOnPort`), not the 16 MiB shared buffer: no size limit | `db-sync.ts` |
| 4 | Supervised restart: a helper that dies is started again on the next call and gets the last `db:init` again; at most 5 restarts a minute, then `HELPER_GONE` and a warning in the log. Later (CAT's e2e finding): the worker starts with `execArgv: []`, a call waits at most 5 s for it, `db:init` is awaited without blocking the thread, a timed-out call stops that helper (the next call gets a new one) and a second time-out stops it for good | `db-sync.ts`, `db-startup.ts` |
| 5 | Error replies carry the SQLite extended code (`errcode`); TS throws `RustSqliteError` (`code` `ERR_SQLITE_ERROR`, `errcode`), so `DeltaBuffer` keeps the delta for retry as on the TS path | `crates/db/src/endpoints.rs` (`sqlite_code`), `main_db.rs`, `db-sync.ts` |
| 7 | Calls after the host died are rejected at once (`EXITED`); with `restart: true` (the app's host) a dead host is replaced (3 a minute), its browser process group is ended, the last `launch` runs again, and listeners get `exited` (`reason: "host"`) | `src/main/rust-bridge/browser.ts`, `browser-signals.ts` |
| 8 | Hosted snapshot and page status scrub title and URL (and every other snapshot string) with the tab's card scrub, as the TS engine does | `src/backend/browser-rust-pages.ts` (`scrubbedSnapshot`) |
| 9 | The whole hosted snapshot goes through `boundSerializedSnapshot` (128 KiB) before and after scrubbing | `browser-rust-pages.ts` |
| 10 | The scrub word boundary uses the general categories `\p{L}\p{N}` (JS regex parity), not `char::is_alphanumeric` | `crates/browser/src/scrub.rs` |
| 11 | `codebot_lowercase` and the query lowercasing follow the ICU special casing rules of the caller's locale (Turkish/Azeri dotted and dotless i, Lithuanian dot above, final sigma); TS probes its default locale and sends `caseLocale` with each request | `crates/db/src/case.rs`, `store.rs`, `conversation_queries.rs`, `main_db.rs`, `db-sync.ts` |

Test change (bug 2): the test sent both calls with a 3 s delay and a 2 s timeout, so the second call could never get
its own reply in time. The second call now answers after 0.5 s (inside its budget, with room for the start of a new
helper); it asserts that the first call times out and the second gets `{ echo: "fast" }`. Since the worker fix the
timed-out helper is stopped, so the second call goes to a new helper and the late reply never comes (ids still guard
against it).

## Checked and judged solid

- `crates/db/src/browser.rs` vs `browser-profile-store.ts` / `browser-proxy-store.ts` (limits, names, hues, links).
- `agent_waits.rs`, `agent_threads.rs`, `store.rs` dispatch (events, projection, receipts, replay by command id).
- `messaging.rs` composites incl. `deleteForAgent`; `channel_writes.rs` logic.
- Catalogue SQL (channels, messaging, projects, routine extras, workflows): every shared op has the same SQL text as the
  TS statement (scripted comparison); placeholder differences are consistent.
- Busy timeout (5000 ms on both connections), `codebot_collapse_whitespace` (JS `\s` set), helper binary names on
  Windows (`.exe`), schema parity (already covered by the builders' parity fixtures).
- Browser `CardValueScrub` card-number and security-code rules (JS whitespace separators, digit boundaries,
  encoded forms), `text.rs` UTF-16 helpers.

## Seen, not filed (no behaviour difference found)

- serde_json re-serializes numbers differently from `JSON.stringify` (`0.000003` -> `3e-6`); the values parse equal.
- `area_sql.rs` `sql_arg` comment says node binds whole numbers as INTEGER (node:sqlite binds every JS number as REAL);
  typed columns hide the difference.
- `channel_writes.rs` deleteMessage: key order of a rewritten event entry that has no `sequence` differs from TS.
- `crates/browser/src/policy.rs` URL helpers are not used by product code yet; not compared in depth.
- `crates/browser/src/main.rs` answers a 17th concurrent request with `BUSY` ("too many running requests"); this is the
  documented backpressure rule (`docs/rust-migration/runtime-pattern.md`), but the TS bridge does not retry on `BUSY`,
  so many agents waiting at once (each `waitFor`/`navigate` can run 30 s) would see that error where the TS engine has
  no limit. Not tested. REV-BD: `RustBrowserHost.call` now sends a `BUSY` call again (it was not run) after 20 ms,
  doubling up to 500 ms, for about 60 s (`browser.test.ts`, stand-in host).
