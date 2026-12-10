# QA-MSG: messaging direct mode, relay equivalence and the WhatsApp protocol (independent test pass)

Worker QA-MSG tested `crates/messaging` (direct mode: Telegram, Discord and Slack with the user's own bot tokens; the
relay contract) and `crates/whatsapp` (protocol and session layers, a port of the vendored Baileys). No product code was changed in `crates/messaging`. Each bug below has a test that fails today, marked `#[ignore = "QA bug #n"]`; run the
file with `-- --ignored` to see it fail. When a bug is fixed, drop its `#[ignore]`. All five are fixed (MSG3, wave 2): the
`#[ignore]`s are dropped and the tests pass; see "Status" under each bug and `messaging.md` ("QA-MSG bugs"). In `crates/whatsapp` (handed to
QA-MSG after WA2 finished) one difference was found and fixed, see "WhatsApp differential" below.

No real phone numbers, bot tokens or network services are used: every platform is a local mock server on 127.0.0.1,
and the WhatsApp reference values are recorded from the vendored Baileys and the TS app code with bun.

## Test files (all new)

| File | What it covers |
| --- | --- |
| `crates/messaging/tests/qa_support/mod.rs` | async mock HTTP server, log capture, a recording `TransportSink` |
| `crates/messaging/tests/qa_telegram_direct.rs` | 429 + `retry_after`, long answers split (UTF-16, order), edit vs replace, files (too large, 404, empty, CRLF name), offline then online; bug 3 |
| `crates/messaging/tests/qa_discord_direct.rs` | 429 (JSON and header), split under 2000, failed edit replaced, gateway op 7 resume and zombie reconnect; bugs 2, 4 |
| `crates/messaging/tests/qa_slack_direct.rs` | 429 + `Retry-After`, token revoked mid-session, Socket Mode reconnect, app token revoked, offline probes; bugs 1, 5 |
| `crates/messaging/tests/qa_relay_equivalence.rs` | the same script through the relay and direct mode gives the same calls and deliveries (Telegram, Discord, Slack) |
| `crates/messaging/tests/qa_token_hygiene.rs` | no token in events, answers, error data or logs, through 401/429/502, failed sends and failed probes |
| `crates/messaging/tests/qa_error_contract.rs` + `src/main/rust-bridge/qa-messaging-error-contract.{json,test.ts}` | the `ADAPTER_FAILED` error data from `host::adapter_error_data`, and `adapterCause` in TS turning it into the right error class |
| `crates/whatsapp/tests/qa_baileys_differential.rs` + `qa_fixtures/record-qa-vectors.ts` | thousands of seeded random vectors recorded from Baileys / the TS app code: binary node encode/decode, damaged frames, JIDs, unpad, participant hash, media keys and encrypted files, composed protobuf messages, WhatsApp Markdown render and chunks, number helpers, Node base64, close decisions and backoff |
| `crates/whatsapp/tests/qa_wa_protocol.rs` | noise frames cut at any point of the byte stream, the edge routing header |

Run (one command per lock call, from the clone):

```sh
. ~/.cargo/env
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:$PATH
~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/whatsapp/tests/qa_fixtures/record-qa-vectors.ts   # writes qa-vectors.json
~/Developer/heavy-lock.sh cargo test -p codebot-messaging --offline --test qa_telegram_direct --test qa_discord_direct --test qa_slack_direct --test qa_relay_equivalence --test qa_token_hygiene --test qa_error_contract
~/Developer/heavy-lock.sh cargo test -p codebot-whatsapp --offline --test qa_baileys_differential --test qa_wa_protocol
~/Developer/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/qa-messaging-error-contract.test.ts
# the bug tests run with the rest now (fixed); `qa_slack_direct` takes about 40 s (Socket Mode ping timings)
```

## Bugs, most severe first

| # | Severity | Area | Short | Owner |
| --- | --- | --- | --- | --- |
| 3 | high | Telegram direct | Probing a bot that already has a live connection breaks that connection (409, state `error`) | MSG (fixed) |
| 2 | medium (security) | Discord direct | Message and user ids go into REST paths unchecked: `/`, `..`, `?` reach the path after the channel check | MSG (fixed) |
| 1 | medium | Slack direct | An offline Slack probe says the token was refused (`PlatformError`), not `Unreachable` | MSG (fixed) |
| 5 | medium | Slack Socket Mode | A connection that goes silent (half-open TCP) is kept forever; no ping/read timeout | MSG (fixed) |
| 4 | low | Discord direct | The probe reads only the first 200 servers of the bot; a server after those is "not in place" | MSG (fixed) |

### Bug 3: probing a polling Telegram bot ends its live long poll

- Where: `crates/messaging/src/direct/mod.rs:557-567` (`probe_telegram` calls `getUpdates`), with
  `crates/messaging/src/host.rs:792` (the comment assumes getUpdates "is busy") and
  `crates/messaging/src/direct/driver.rs:720` (a `PollState::Conflict` sets every sink of the bot to `Error`).
- Scenario: a Telegram connection is running; the user opens the direct-connect form for the same bot (or the app
  re-probes it). The probe sends its own `getUpdates`. Telegram ends the older request with 409 "terminated by other
  getUpdates request" (the mock does the same).
- Expected: the running connection keeps working (the probe skips `getUpdates` while a hub of this bot polls and uses
  `telegram_seen_chats` alone). Actual: the hub's poll gets 409, every connection of the bot shows `error`.
- Test: `qa_telegram_direct.rs` `probing_a_bot_that_already_polls_does_not_break_its_connections`.
- Status: fixed by MSG3. The Telegram hubs of the process are known by Bot API origin and token; while one polls the
  bot, the probe sends no `getUpdates` and lists the chats that poll saw. Extra test in `direct_mock.rs`.

### Bug 2: Discord ids are not checked before they go into REST paths

- Where: `crates/messaging/src/discord/rest.rs:383`, `:399` (edit/delete `/channels/{channel_id}/messages/{id}`),
  `:415` (reactions), `:447`/`:455` (`/guilds/{guild_id}/members/{user_id}`, `/users/{user_id}`). Only the channel is
  checked (`check_channel`, the guild of the connection).
- Scenario: `add_emoji` with message id `1/../../200/messages/9`, `edit` with `9?x=`.
- Expected: ids that are not snowflakes (digits only) are refused before any request. Actual: the mock received
  `PUT /channels/100/messages/1/../../200/messages/9/reactions/%F0%9F%91%8D/@me` and `PATCH /channels/100/messages/9?x=`.
  An HTTP stack that folds `..` sends the first to channel 200, a channel outside the place check. Message ids come from
  stored state and button payloads, so this is defence in depth, but the check costs one line.
- Test: `qa_discord_direct.rs` `ids_that_are_not_snowflakes_never_reach_the_rest_path`.
- Status: fixed by MSG3. Every request is checked as the relay's schema checks it before any call (snowflake ids,
  reaction, page size, file name; `invalid_request`), and every path value is percent-encoded. Extra test in
  `discord_mock.rs`.

### Bug 1: an offline Slack probe blames the token

- Where: `crates/messaging/src/direct/mod.rs:282-283` (`slack_identity`: the `AdapterError::Other` arm matches only
  `"unreachable"` or `"timeout"`), while `crates/messaging/src/slack/web_api.rs:48` (`transport`) gives
  `"the request failed: io: ..."` and `"the request timed out"`.
- Scenario: probe Slack tokens while Slack cannot be reached (connection refused).
- Expected: `Unreachable` (Telegram and Discord give that, checked in the same file). Actual: `PlatformError`, "Slack
  did not accept the bot token: the request failed: io: Connection refused (os error 61)". The user is told to fix a
  token that is fine. "timed out" also misses the `"timeout"` match.
- Test: `qa_slack_direct.rs` `a_probe_while_offline_says_unreachable_not_that_the_token_was_refused`.
- Status: fixed by MSG3 (`unreachable` for every transport failure, with the Telegram and Discord texts; an HTTP error
  page no longer blames the token either).

### Bug 5: Slack Socket Mode keeps a silent connection

- Where: `crates/messaging/src/slack/socket_mode.rs:136` (`session`): the loop waits on `socket.next()` with no read
  deadline and sends no ping.
- Scenario: after `hello`, the server stops sending anything and never closes (a half-open TCP link after sleep or a
  network change).
- Expected: the client notices within about a minute (Slack pings; the client can ping and expect a pong) and opens a
  new connection. Actual: after 70 s no new connection; deliveries stop until the app restarts. Discord has a zombie
  check (tested and working); Slack has none.
- Test: `qa_slack_direct.rs` `socket_mode_replaces_a_connection_that_went_silent` (takes 70 s).
- Status: fixed by MSG3. A ping every 30 s and 10 s for its pong, as the app's relay socket; the test now passes in
  about 40 s. Extra test with short timings in `slack_mock.rs`.

### Bug 4: the Discord probe reads only 200 servers

- Where: `crates/messaging/src/direct/mod.rs:415` (`/users/@me/guilds?limit=200`, no `after=` paging).
- Scenario: a bot in more than 200 servers; the user's server is the 201st.
- Expected: found (page with `after`). Actual: `NotInPlace`, "The bot is not in that Discord server".
- Test: `qa_discord_direct.rs` `the_probe_finds_a_server_after_the_first_200`.
- Status: fixed by MSG3 (pages with `after=`, up to 50, a short 429 waited out; the IPC list of places takes 10 000).
  Extra tests in `direct_mock.rs`.

## WhatsApp differential against Baileys (fixed here)

`qa_fixtures/qa-vectors.json` is recorded from the vendored Baileys and the TS app layer (seeded, no network; the
encrypted-file case writes a temp file and removes it). Replayed against the Rust port: 12 of 12 tests now pass
(1500 random nodes encoded byte for byte, 1500 Baileys frames decoded, 1500 damaged frames, 418 JIDs, unpad and
participant hashes, media keys and encrypted files, composed protobuf messages, 4000 Markdown renders, chunks, number
helpers, Node base64, close decisions and backoff).

The first run found one real difference. WA2 is inactive and the manager gave the WhatsApp fixes to QA-MSG, so QA-MSG
fixed it in `crates/whatsapp/src/binary/jid.rs` (unit test `reads_the_device_like_javascript_number`):

- W1 (low, fixed): `jidDecode` read the device with a decimal-only `+text` and the agent with a digits-only
  `parseInt`. JavaScript also takes exponents, `0x`/`0o`/`0b`, a sign and white space: `1:1e2@s.whatsapp.net` is
  device 100 in TS but `NaN` in Rust, so the binary JID was written with device 0 (`...f7000055` vs `...f7006455`);
  `1_+5@...` was domain 5 in TS and `NaN` in Rust. `js_number` is now JavaScript `StringToNumber` and
  `js_parse_int` takes the sign and `0x`. The server only sends plain decimals, so this did not reach users.
- Known limit, not changed: the device and domain type are `u32`, so TS values outside it (`1:-1@...`,
  `1:4294967297@...`, `1_4294967296@...`) are not modelled. The test counts and skips them (3 of 418).
- Not a difference: a frame of 16 MiB or more wraps its 3-byte length in Rust exactly as in Baileys' `encodeFrame`
  (both mask with `& 0xff`); WhatsApp nodes are never that large.

## Areas judged solid

- Telegram direct: 429 with `retry_after` (waits, gives up after three retries), long answers split under 4096
  UTF-16 units in order, edit in place vs replace, refused files (too large, 404, empty) with no leftovers, offline at
  start then online.
- Discord direct: 429 from the JSON body and from the header, split under 2000, a failed edit replaced, gateway op 7
  resume and the zombie (no heartbeat ACK) reconnect.
- Slack direct: 429 with `Retry-After`, a token revoked mid-session becomes `invalid_token`, Socket Mode reconnect
  after `disconnect` with envelope acks, the app token revoked stops the client.
- Relay vs direct: the same calls (JSON bodies and multipart fields) for Telegram, Discord gateway events through
  the relay contract unchanged, Slack Socket Mode and relay give the same message once.
- Token hygiene: no token in events, answers, error data or logs through 401/429/502, failed sends and probes.
- The `ADAPTER_FAILED` error data matches what `adapterCause` in TS reads, for every `AdapterError` variant.
- WhatsApp: binary codec, JIDs, noise framing (any cut of the byte stream), media keys and file encryption,
  protobuf composition, render and chunks, session close decisions and backoff are equal to Baileys / the TS.

## Not covered

- Live services (not allowed): the mocks are written from the platform docs, so a wrong guess shared by the client
  and the mock would not show.
- The Signal session layer is covered by WA2's `signal_vectors.rs` (vectors from the TS); QA-MSG did not add more.
