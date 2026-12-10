# whatsapp status: WA and WA2, the WhatsApp connector in Rust (crate `whatsapp`)

Crate `crates/whatsapp` (lib `codebot_whatsapp`). App switch: `CODEBOT_RUST_WHATSAPP` (off by default, needs `CODEBOT_RUST_CORE`), read by `src/main/rust-bridge/whatsapp.ts`; the proxies are `src/main/rust-bridge/whatsapp-runtime.ts` and `whatsapp-driver.ts`. Decision D4: the user chose to rewrite (not a Node sidecar, not drop).

## Short state
- Done and tested against recorded TypeScript output and a local mock server:
  - The protocol and session layers (WA): wire protocol (Noise, binary nodes, payloads), Signal (1:1 and groups), pairing (QR and phone code), the encrypted device store (reads files the TS store wrote), the client (login, prekeys, receive, send 1:1 and groups, receipts, acks, retry receipts, close codes), media, the session (reconnect, backoff, close decisions, watchdog, send queue with server ack, LID addressing).
  - The app layer (WA2): events, chats, archive, transport, adapter (with the lazy open), driver, runtime and connect, against the `codebot_messaging` traits. The inbound conversion is checked against 48 cases recorded from the real `whatsAppInbound`.
  - The tasks follow D7 (owned, cancelled, joined): socket, client, session, runtime, transport, archive, connect, host.
  - The app switch: with the flag on, the TypeScript `MessagingService` and `WhatsAppConnect` keep their logic and the pairing UI, but the WhatsApp runtime and driver they get are proxies: stores, sessions, adapters and transports run in the Rust core (`whatsapp:*` methods, `crates/whatsapp/src/host.rs`). Flag off: the TypeScript connector runs as before; nothing of this is created.
- The core registers `whatsapp:*` (`crates/core/src/lib.rs`, with the history store of the messaging host; `crates/core/tests/whatsapp_wire.rs` checks the names over the line protocol and keeps them out of the renderer). So the flag can be switched on; it stays off by default. The path is tested in parts (the TS proxies against a fake bridge, the core's names over the line protocol, the host against the mock server); the running app with the flag on has not been tried (no app builds on this computer).
- NOT verified: anything against the real WhatsApp servers. All tests are local. The checklist below is the first real check.

## Phase 1: the TS connector and the Rust options
- The TS connector is two layers:
  - The protocol: a vendored fork of Baileys (MIT) in `packages/whatsapp/vendor/baileys` (most of the 66k lines), CodeBot's own Signal code (`packages/whatsapp/src/signal`, `signal-repository.ts`) and the encrypted SQLite store (`packages/whatsapp/src/auth-store.ts`).
  - The app layer in `src/backend/messaging/whatsapp/` (about 3.5k lines): session, events, transport, adapter, chats, archive, senders, connect, render, number, loop guard, media.
- What CodeBot uses of Baileys: QR and phone-code linking, login, prekeys, receiving 1:1 and group text and media, sending text, edits, deletes, reactions, quotes, mentions, images and documents, receipts (delivery, read, retry), group metadata, `onWhatsApp`, LID mapping, privacy tokens, media download with the re-upload request. Not used: app-state sync (contacts, chat archive), calls, newsletters, status posts, polls, link previews (`link-preview-js` is not installed in TS either), profile pictures, business features.
- Rust options checked:
  - `whatsapp-rust` / `wacore`: not used. Young, and its README says some files carry AGPL notes. A clean-room port of the MIT Baileys fork the app already runs keeps the behaviour equal and the license simple.
  - libsignal (Signal's Rust crate): AGPL-3.0, not usable. The Signal protocol here is CodeBot's own clean-room code, checked against vectors recorded from the TS Signal code.
- Dependencies and licenses: prost and prost-build (Apache-2.0), protox (MIT OR Apache-2.0), curve25519-dalek (BSD-3-Clause), RustCrypto crates incl. md-5, aes-gcm, cbc, hkdf, hmac, pbkdf2 (MIT OR Apache-2.0), rusqlite with bundled SQLite (MIT, SQLite public domain), indexmap (MIT OR Apache-2.0), flate2 (MIT OR Apache-2.0), tokio-tungstenite, tokio-rustls, webpki-roots, ureq (the same as `codebot-messaging`), regex (MIT OR Apache-2.0), icu_collator 2.4 (Unicode-3.0, already used by `codebot-catalog`), `codebot-bridge` (ours). `proto/WAProto.proto` is from Baileys (MIT). No AGPL code or dependency.

## Done: protocol and session (worker WA)
- `binary/`: node encoder and decoder, token tables, JIDs (`WABinary`).
- `noise.rs`: Noise XX handshake with the certificate chain check (the root key is configurable; the app uses `WA_CERT_PUBLIC_KEY`), transport frames.
- `payload.rs`: login and registration payloads, web version.
- `signal/`, `repository.rs`: sessions (X3DH, double ratchet), prekeys, sender keys, the LID mapping and session migration from phone number to LID (`SignalRepository`).
- `creds.rs`, `store.rs`: credentials in the TS JSON form (BufferJSON), the encrypted SQLite store, same file format and schema as `auth-store.ts`. The store key is the `whatsappStoreKey` credential (OS secret store); the file is opened with mode 0600 and an exclusive lock.
- `pairing.rs`: QR text (`https://wa.me/settings/linked_devices#...`), phone pairing code (`companion_hello`, `companion_finish`), `pair-success` checks and the signed reply.
- `socket.rs`, `ws.rs`, `client.rs`: the connection (handshake, reader and writer, queries, keep-alive), login, receiving and sending (1:1, groups, device-sent copies, privacy tokens, retry receipts), notifications, queries (`on_whatsapp`, `lid_for_pn`, group metadata, logout, receipts, presence, media connections).
- `message.rs`, `compose.rs`, `media.rs`: message keys, the journal form of the TS transport, padding, ids; texts, mentions, quotes, edits, deletes, reactions; media keys, encryption, upload, download with the MAC check, re-upload request.
- `session.rs` (`whatsapp-session.ts`): states, `close_decision`, backoff (2 s x 1.8^n, at most 30 s, +-25 %), failing after 12 tries, restart on 515, watchdog, per-chat send queue with pacing, server ack wait (10 s), resend after a closed connection (3 tries), refusals, read-only chats, LID address of contacts, group cache, unread buffer (200), cached web version.

## Done: the app layer (`app/`, worker WA2)
- Ports of `src/backend/messaging/whatsapp/`: `events.rs` (`whatsapp-events.ts`), `chats.rs` (`whatsapp-chats.ts`), `archive.rs` (`whatsapp-archive.ts`), `transport.rs` (`whatsapp-transport.ts`: debounce 1.5 s, journal, `markHandled` after 60 s, self-chat limit, hourly prune), `adapter.rs` (`whatsapp-adapter.ts` with `LazyWhatsAppAdapter`: post, edit within 14 min, remove, react, private posts, answers in chunks, files up to 64 MiB, history, places, account check), `driver.rs` (`whatsAppDriver`, `createWhatsAppTransport`), `runtime.rs` (`whatsapp-runtime.ts`, plus an observer for the app bridge), `connect.rs` (`whatsapp-connect.ts`: link flow, senders, pairing requests, settings; it is the runtime policy and the `ConnectionHooks` when the Rust service runs WhatsApp), `texts.rs` (the source texts, recorded from `@codebot/i18n` by `tools/record-texts.ts`), `image_size.rs` (`image-size.ts`). From WA: `number.rs`, `render.rs`, `senders.rs`, `loop_guard.rs`.
- Errors: `SendError` maps to `AdapterError` as the TS errors map to its classes: `not_connected`, `place_read_only`, `not_confirmed`, `WhatsAppRefused { code }` (TS `WhatsAppRefusedError`, code `whatsapp_<code>`), `WhatsAppPartlySent` (TS `WhatsAppAnswerPartlySent`).
- D7: `socket::run`, the client driver, `WhatsAppSession::run`, the runtime's `JoinSet` (one task per open connection), the transport's reading task (`start` spawns into the transport's own set, `stop` cancels and joins), the archive worker (`run(cancel)` with the connection's token), `WhatsAppConnect` (link watcher and sends, `shutdown`), the host (event forwarder and state mirrors, `shutdown`). Exit never hangs: every join has a grace time and then aborts. Bounded: the host's event queue (1024; when full an event is dropped with a warning, as `messaging:conn`). Left as is: `spawn_blocking` for file reads and writes and the media HTTP download; they are awaited where they start and end on their own (the HTTP client has timeouts).

## The app switch
- `src/main/application-services.ts`: `rustWhatsAppForApp(getRustBridge, <userData>/whatsapp)` gives `{runtime, driver, dispose}` when `rustWhatsAppEnabled()`; the messaging service gets that runtime (`whatsapp` option, also used by `WhatsAppConnect`) and driver. Otherwise `null`, and the old `new WhatsAppRuntime(...)` and `whatsAppDriver(...)`. `dispose` runs at teardown.
- `whatsapp-runtime.ts`, `RustWhatsAppRuntime extends WhatsAppRuntime`: `open` (sync, as in TS) gives a proxy handle at once and opens the store with `whatsapp:store.open`; the proxy's state, link and identity come from `whatsapp:host` events, its session calls go to `whatsapp:session.*` (`start`, `stop`, `logout`, `pairingCode`, `registered`, `groups`, `send` text). A store that does not open reads as `unreachable`, so a link fails as `unavailable` as in TS. `promote`, `close`, `closeAll`, `delete` go to `whatsapp:store.*`. The files folder helpers stay the TS ones (same folder). The policy that `WhatsAppConnect` sets answers the Rust asks (`rules`, `pairing`) with `whatsapp:reply`. `load()` needs no Baileys (only `newStoreKey`).
- `whatsapp-driver.ts`, `rustWhatsAppDriver`: the adapter is a proxy of `whatsapp:conn.*`, opened on first use and only while `isCurrent()` (as `LazyWhatsAppAdapter`), with the operations and error data of `messaging:conn.call`, turned back into the TS error classes by `adapterCause`. `placeId`, `directChat` and `mention` stay in TS (sync). The transport starts with `whatsapp:conn.start {identity, historyConnectionId}` and gets its states and messages from `whatsapp:conn` events.
- Core restarts: every `ready` of the bridge is a new core process. Store handles answered by an earlier process read as `unreachable` (a running link fails as `unavailable`; a store whose open waited for the new process is kept). Connection handles of earlier processes are dropped; running connections report `reconnecting`, then open and start again (one `conn.start` per handle, also when a start waited for the same process). The first store call sends `whatsapp:init` again; a call that still reaches a core without its folder (`not_ready`) sends it and runs once more. Handle and ask ids start at a random base in each process, so an id from before a restart names nothing instead of another connection.
- `crates/whatsapp/src/host.rs` (`WhatsAppHost`): one `WhatsAppRuntime` per folder; its policy asks TS (5 s, then the last known rules); its observer mirrors every open store (`opened`, `session` with the state of each change or a QR code, `closed`; in the order of the opens and closes). `conn.start`, `conn.stop`, `conn.close` and the shutdown take turns per connection (calls run side by side; no transport starts after another call stopped or replaced it). Errors: `-32020` with `data.code` (`not_ready`, `other_root`, `unreadable`, `locked`, `not_open`, `not_connected`, `refused`, `failed`); `ADAPTER_FAILED` and `UNKNOWN_HANDLE` as `messaging:*`.

## Requests to other owners
- Done by the core owner: the host is registered in `register_with` (`app_host(history)` with the messaging host's history store, `register`), and `Background::shutdown` awaits `whatsapp.shutdown()`.
- Done by MSG3: `DriverOptions.is_current` (TS `isCurrent`). The Rust service's is true while its live entry for the connection is the one made with that adapter (a new start, a stop or the end of the service makes it false for good; `crates/messaging/tests/service_loop.rs`). `WhatsAppDriver::create_adapter` hands it to the adapter (`WhatsAppAdapter::current_while`; `WhatsAppAdapter::new` stays always current, for `host.rs`), which opens its connection on first use only while it is current and otherwise fails with `not_connected` and opens nothing, as `LazyWhatsAppAdapter.#create` (`tests/driver_current.rs`). Still open for the Rust service to run WhatsApp connections itself: `MessagingHost::register_driver(WhatsAppDriver, WhatsAppConnect)` and the WhatsApp connect flow in the Rust service.
- Done by MSG3: `AdapterError::WhatsAppRefused { code }` and `WhatsAppPartlySent`.

## Spec vectors (checks that do not come from Baileys)
- `tests/spec_vectors.rs` with `tests/fixtures/spec-vectors.json`, taken from the public texts by `tools/spec-vectors.py` and checked with Node's OpenSSL by `tools/check-spec-vectors.mjs` and `tools/check-aes-vectors.mjs`: HKDF-SHA256 (RFC 5869 A.1 to A.3, also without salt), HMAC-SHA256 and -SHA512 (RFC 4231), SHA-256 (FIPS 180), X25519 (RFC 7748 5.2 incl. the iterated 1 and 1000 rounds, 6.1 Diffie-Hellman), XEdDSA verification with the RFC 8032 Ed25519 vectors (key turned to Montgomery form, sign bit moved), AES-GCM (the GCM spec test cases 13 to 16 and a tampered tag), AES-CBC and AES-CTR (SP 800-38A), and the Noise XX handshake against the cacophony vector `Noise_XX_25519_AESGCM_SHA256` (BSD-3), step by step.
- Not covered by any public vector (only by recordings of the TS, so a misreading shared with Baileys would not show; the real phone test checks them): WhatsApp's change to Noise (the client's first message has no payload and does not hash one; `noise_state_matches_typescript`), the binary node format and token tables, the Signal message framing and MAC truncation, XEdDSA signing (random nonce), the info strings of the media keys, the pairing HMAC and signature prefixes, and the shapes of the server's iq answers.

## Real phone test (for the user, later)
Before: a test phone with WhatsApp, a second phone (contact), a test group with both. Start the app with `CODEBOT_RUST_CORE=1 CODEBOT_RUST_WHATSAPP=1`.
1. Link with the QR code (Settings, WhatsApp): the code shows, the phone accepts, the state becomes linked with the masked number, the welcome arrives in the own chat. Unlink on the phone and link again: works, the old store is replaced.
2. Link with the phone code: enter the number, type the 8-character code on the phone: linked as above.
3. Own number: write to yourself; the agent answers in the own chat.
4. Dedicated number: write from the second phone without being allowed: a pairing code arrives there; approve it in the app: the approval text arrives, the next message reaches the agent.
5. 1:1 both ways: text, a reply that quotes, an edit within 14 minutes, a delete, a reaction, an approval menu answered with "1" and with "2".
6. Group: allow the test group; a message that names the number is answered in a thread; one that does not is kept as history only; read-only stops the answers.
7. Media in: an image with a caption, a voice note, a PDF: the agent gets the files; the saved copies are in `whatsapp/files/<connection>`.
8. Media out: let the agent send an image and a document: both arrive and open on the phone.
9. Reconnect: network off for a minute, then on: reconnecting, then connected; messages sent meanwhile arrive once. Quit and start the app: the connection comes back without a new link.
10. Log out on the phone: the connection shows an invalid login; linking again works.
Report any step that fails, with the time, so the logs can be matched.

## Differences from the TypeScript (on purpose or not yet ported)
- Protocol layer (WA): incoming nodes are handled one at a time in arrival order (Baileys runs node types side by side); a media download checks the 10-byte MAC; several `enc` parts of one message are merged with a protobuf merge. Not ported: placeholder resend requests, app-state sync, history sync processing, blocklist and privacy queries at login, thumbnails of sent images, audio and video sending.
- App layer (WA2):
  - A failed `putPost` after a send is logged (TS: the effect fails as a defect after the message went out).
  - `runtime.close` also stops the session (TS leaves that to the transport).
  - The texts of file errors (stat, download) differ; they are not shown to users.
  - The pairing code is cleaned to ASCII letters and digits (the codes are Crockford base32, so the result is the same).
  - `groups` sorts with the root collation of ICU; Node's `localeCompare` uses the machine's default locale.
- With the app switch: `WhatsAppConnect` reads the session state, link and identity of the mirror, a few ms behind the Rust session; `session.socket()` is a marker (only its truthiness is read); `session.send` sends text only (all that `WhatsAppConnect` sends); a restart of the core ends a running link as `unavailable`.

## Open problems
- QA-MSG (after WA2): `tests/qa_baileys_differential.rs` replays `tests/qa_fixtures/qa-vectors.json` (recorded from Baileys
  and the TS app layer by `tests/qa_fixtures/record-qa-vectors.ts`); 12 of 12 pass. One difference was fixed in
  `src/binary/jid.rs`: the device and agent of a JID are now read like JavaScript `Number()` / `parseInt()` (exponents,
  `0x`, sign). Device and domain type stay `u32`, so TS values outside it are not modelled. See `status/qa-messaging.md`.
- Live interop is unverified (see Spec vectors and the checklist). The risky parts are what the mock cannot judge: the server's answers to usync, key fetch and group queries, and the media hosts.
- Baileys sends nothing to a phone-number contact that has no LID (the key fetch only asks by LID). The port does the same.
- A post to the own chat (the welcome, notes to self) keeps the phone number as address (as the TS session) and asks the own number's devices twice in one usync query (sender and destination, as Baileys). The mock answers both, so the stanza carries two `to` nodes for the phone; what the real server answers is unchecked (real phone test steps 1 and 3).
- `spawn_blocking` work (file IO, media HTTP) cannot be cancelled; it ends on its own.

## Last run
2026-12-09, after the resume, on the committed tree:
- `cargo test -p codebot-whatsapp --offline`: every WA/WA2 target passes: lib 82, `app_events` 1 (the 48 recorded cases), `client_flow` 4, `connect_flow` 4, `host_flow` 2, `protocol_fixtures` 6, `session_flow` 2, `signal_vectors` 6, `spec_vectors` 8, `store_compat` 1. Repeated: `connect_flow` and `host_flow` 6 runs in a row, the lib tests 10 runs in a row, all green. QA-MSG's `qa_wa_protocol` passes (2); its `qa_baileys_differential` fails 12 of 12 only because `tests/qa_fixtures/qa-vectors.json` is not recorded yet (read at run time; not this stream).
- `cargo clippy -p codebot-whatsapp --all-targets --offline`: no warnings.
- `cargo test -p codebot-core --offline --test whatsapp_wire --test registry`: 2 and 6 pass (the core's registration of this host).
- vitest `whatsapp-driver.test.ts` and `whatsapp.test.ts`: 23 pass. `tsc --noEmit -p tsconfig.rust-bridge.json`: no errors.
- Fixed in this run: the welcome check of `connect_flow` (the own chat is addressed by phone number, as in TS), a race in its "credentials cannot be saved" case (the client may leave the login at any point), two clippy warnings (a boxed event variant, the session's test module last), and an fsync the TS does not do (`write_private`; it made the archive test flaky on a busy machine).

## How to test
- From the clone, through `~/Developer/heavy-lock.sh`, one command per call (`. ~/.cargo/env` first; node 24 first on `PATH` for vitest):
  - `cargo test -p codebot-whatsapp --offline`
  - `cargo clippy -p codebot-whatsapp --all-targets --offline`
  - `node_modules/.bin/vitest run --project node src/main/rust-bridge/whatsapp-driver.test.ts src/main/rust-bridge/whatsapp.test.ts`
- Fixtures recorded from the real TS with bun (no network): `tools/record-protocol.ts` (codec, noise, payloads, pairing, creds), `tools/record-store.ts` (a store file written by `auth-store.ts`), `tools/record-texts.ts` (`app/source_texts.json`), `tools/record-events.ts` (`tests/fixtures/app_events.json`: 48 received messages with the event and the chat state changes of `whatsAppInbound` and `WhatsAppChatState`). The Signal vectors come from the TS Signal code; the spec vectors from the RFC texts (`tools/spec-vectors.py`).
- Tests:
  - `protocol_fixtures.rs`, `signal_vectors.rs`, `store_compat.rs`: byte-equal to the TS.
  - `spec_vectors.rs`: public vectors (above).
  - `app_events.rs`: the 48 recorded cases in order; the event and the whole chat state after each.
  - `client_flow.rs`, `session_flow.rs` (mock server in `tests/support`): pairing, login, receive, send 1:1 and groups, receipts, reconnects, close codes, LID addressing, read-only chats.
  - `host_flow.rs`: the `whatsapp:*` host as the TS proxies use it: a linked number (identify, transport states, an inbound message as a `whatsapp:conn` event, a post decrypted on both devices, a refused place, groups and their names, close, the error codes, shutdown) and a link through the host (QR event, scan, `open` with the link and identity, promote, delete).
  - `connect_flow.rs`: the Rust `WhatsAppConnect`: a QR link that replaces an old store (credentials, kept settings, the welcome decrypted on the phone), the phone code asked once and a refusal, failures as `unavailable`, senders, pairing requests, settings and hooks.
  - `src/main/rust-bridge/whatsapp-driver.test.ts` (vitest, fake bridge): the switch on and off, the link flow with `WhatsAppConnect` (QR, phone code, open failure, refusal), the asks, the driver (isCurrent, calls, errors, reopen, transport events, `placeId`) and core restarts.
