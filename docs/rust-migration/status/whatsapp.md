# whatsapp status: WA, the WhatsApp connector in Rust (crate `whatsapp`)

Crate `crates/whatsapp` (lib `codebot_whatsapp`), flag reader `src/main/rust-bridge/whatsapp.ts` (`CODEBOT_RUST_WHATSAPP`, off by default, needs `CODEBOT_RUST_CORE`). Decision D4: the user chose to rewrite (not a Node sidecar, not drop).

## Short state
- Done and tested against recorded TypeScript output and a local mock server: the wire protocol (Noise, binary nodes, payloads), Signal (1:1 and groups), pairing (QR and phone code), the encrypted device store (reads files the TS store wrote), the client (login, prekeys, receive, send 1:1 and groups, receipts, acks, retry receipts, close codes), media (encrypt, upload, download, re-upload request), and the session layer (reconnect, backoff, close decisions, watchdog, send queue with server ack, LID addressing).
- NOT done: the app layer (the `MessagingAdapter`, `MessagingTransport` and `MessagingDriver` of `codebot_messaging` for WhatsApp; the port of `whatsapp-events.ts`, `-transport.ts`, `-adapter.ts`, `-chats.ts`, `-archive.ts`, `-connect.ts`). Nothing in the app uses the Rust connector yet. The flag is read by nothing; when it is on, the app still runs the TypeScript connector.
- NOT verified: anything against the real WhatsApp servers. All tests are local. The first real link (QR scan with a phone) is the open risk (see Open problems).

## Phase 1: the TS connector and the Rust options
- The TS connector is two layers:
  - The protocol: a vendored fork of Baileys (MIT) in `packages/whatsapp/vendor/baileys` (most of the 66k lines), CodeBot's own Signal code (`packages/whatsapp/src/signal`, `signal-repository.ts`) and the encrypted SQLite store (`packages/whatsapp/src/auth-store.ts`).
  - The app layer in `src/backend/messaging/whatsapp/` (about 3.5k lines): session, events, transport, adapter, chats, archive, senders, connect, render, number, loop guard, media.
- What CodeBot uses of Baileys: QR and phone-code linking, login, prekeys, receiving 1:1 and group text and media, sending text, edits, deletes, reactions, quotes, mentions, images and documents, receipts (delivery, read, retry), group metadata, `onWhatsApp`, LID mapping, privacy tokens, media download with the re-upload request. Not used: app-state sync (contacts, chat archive), calls, newsletters, status posts, polls, link previews (`link-preview-js` is not installed in TS either), profile pictures, business features.
- Rust options checked:
  - `whatsapp-rust` / `wacore`: not used. Young, and its README says some files carry AGPL notes. A clean-room port of the MIT Baileys fork the app already runs keeps the behaviour equal and the license simple.
  - libsignal (Signal's Rust crate): AGPL-3.0, not usable. The Signal protocol here is CodeBot's own clean-room code, checked against vectors recorded from the TS Signal code.
- New dependencies and licenses: prost and prost-build (Apache-2.0), protox (MIT OR Apache-2.0), curve25519-dalek (BSD-3-Clause), RustCrypto crates incl. md-5, aes-gcm, cbc, hkdf, hmac, pbkdf2 (MIT OR Apache-2.0), rusqlite with bundled SQLite (MIT, SQLite public domain), indexmap (MIT OR Apache-2.0), flate2 (MIT OR Apache-2.0), tokio-tungstenite, tokio-rustls, webpki-roots, ureq (the same as `codebot-messaging`). `proto/WAProto.proto` is from Baileys (MIT).

## Done (crate `codebot_whatsapp`)
- `binary/`: node encoder and decoder, token tables, JIDs (`WABinary`).
- `noise.rs`: Noise XX handshake with the certificate chain check (the root key is configurable; the app uses `WA_CERT_PUBLIC_KEY`), transport frames.
- `payload.rs`: login and registration payloads, web version.
- `signal/`, `repository.rs`: sessions (X3DH, double ratchet), prekeys, sender keys, the LID mapping and session migration from phone number to LID (`SignalRepository`).
- `creds.rs`, `store.rs`: credentials in the TS JSON form (BufferJSON), the encrypted SQLite store, same file format and schema as `auth-store.ts` (keys, outbound messages, inbox journal, posts, meta). The store key is the `whatsappStoreKey` credential, which the app keeps in the OS secret store; the file is opened with mode 0600 and an exclusive lock.
- `pairing.rs`: QR text, phone pairing code (`companion_hello`, `companion_finish`), `pair-success` checks (HMAC, account signature) and the signed reply.
- `socket.rs`, `ws.rs`: the connection (handshake, reader and writer tasks, queries by id, keep-alive ping every 25 s, 408 when nothing came for keep-alive + 5 s), the `Dialer` trait, the websocket dialer with the `Origin` header and rustls.
- `client.rs` (`Socket/socket.ts`, `messages-recv.ts`, `messages-send.ts`, `groups.ts`, `chats.ts`):
  - QR rotation (60 s, then 20 s, then 408), the `companion_reg_refresh` patch, pair-success, the phone pairing code.
  - `success`: server time, prekey count and upload (812 at first, 5 when low), passive iq, digest check, own LID, own LID session, props (privacy token switch), presence `unavailable`, `unified_session`.
  - `stream:error`, `failure`, `ib` (offline preview and batch, edge routing, offline count, dirty bits, downgrade), `call` ack.
  - Receiving: decrypt `pkmsg`, `msg`, `skmsg` and `plaintext`, unpad, device-sent wrapper, sender key distribution, LID mappings from the envelope, receipts (`inactive`, `sender`, `peer_msg`, `hist_sync`), acks and nacks (487, 495, 500), retry requests (with fresh keys from the second try).
  - Receipts for own messages, and retry receipts: the bundle from the receipt or a new key fetch, sender key memory cleared, the message sent again to that device (at most 5 times).
  - Notifications: prekeys low, identity change, device list change, `link_code_companion_reg`, `companion_reg_refresh`, `privacy_token`, `mediaretry`.
  - Sending (`relayMessage`): device lists by usync with a 5 minute cache, session fetch (`encrypt` iq by LID), device-sent copies for own devices, `phash`, device identity, reporting token, privacy token (`tctoken`) and the token issue after a 1:1 post, groups with sender keys and sender key memory, `edit` attributes, retry resends to one device.
  - Queries: `on_whatsapp`, `lid_for_pn` (store, then usync), `group_metadata`, `groups`, `logout`, `send_receipt`, `read_messages`, `send_presence`, `send_chat_state`, `media_conn`.
- `message.rs`, `compose.rs`: message keys, journal format, padding, message ids (`3EB0` v2), participant hash, reporting tokens; texts, mentions, quotes, edits, deletes, reactions, the message secret.
- `media.rs`: media keys (HKDF), AES-CBC with HMAC, upload to the media hosts, download with the MAC check, image and document messages, the media re-upload request and its answer.
- `session.rs` (`whatsapp-session.ts`): states, `close_decision`, backoff (2 s x 1.8^n, at most 30 s, +-25 %), failing after 12 tries, restart on 515, watchdog (90 s silence, stalled handler 5 min, 3 stalls an hour), per-chat send queue with pacing, server ack wait (10 s), resend after a closed connection (3 tries), refusals, read-only chats, LID address of contacts (5 s wait, 10 min memory of misses), edits and deletes to the chat of the post, echoes, group cache, unread buffer (200), cached web version (meta `wa-version`, fetched from `web.whatsapp.com/sw.js`).
- `app/` (start of the app layer, pure functions): `number.rs` (`whatsapp-number.ts`), `render.rs` (`whatsapp-render.ts`: `whatsapp_text`, `whatsapp_chunks`), `senders.rs` (`whatsapp-senders.ts`: sender rules, number forms, pairing requests), `loop_guard.rs` (`whatsapp-loop-guard.ts`: other-CodeBot posts, self-chat limit). The i18n texts and `chatFailureReason` are passed in by the caller. Unit tests only; the doubtful render and number-form cases were checked by hand against the TS with bun, not recorded as goldens.
- `src/main/rust-bridge/whatsapp.ts`: `rustWhatsAppEnabled(env)`; `whatsapp.test.ts`.

## Differences from the TypeScript (on purpose or not yet ported)
- Incoming nodes are handled one at a time in arrival order (Baileys runs node types side by side). Queries from a handler do not block the reader.
- A media download checks the 10-byte MAC (Baileys does not).
- Not ported: placeholder resend requests to the phone (messages that arrive without content are acked and dropped), app-state sync, history sync processing (the session asks for no full history, as the TS; the `INITIAL_BOOTSTRAP`/`PUSH_NAME`/`NON_BLOCKING_DATA` history the TS keeps is not processed), blocklist and privacy settings queries at login, thumbnails of sent images, audio and video sending.
- Several `enc` parts of one message are merged with a protobuf merge (Baileys uses `Object.assign`).

## Next
1. The app layer, as Rust objects that implement `codebot_messaging` traits (`WhatsAppDriver`, adapter, transport): port `whatsapp-events.ts` (inbound reading, sender rules, pairing requests, approval texts, quotes, files), `-chats.ts`, `-archive.ts`, `-transport.ts` (debounce 1.5 s, journal and `markHandled` after 60 s, self-chat limit), `-adapter.ts` (post, edit within 14 min, remove, react, upload up to 64 MB, history, places, account check) and the linking flow of `-connect.ts`. `src/app/` has the ported helper modules for this (see Done).
2. Register the driver in the Rust messaging service and route the WhatsApp IPC through it when `rustWhatsAppEnabled()`.
3. Refactor the spawned tasks to the D7 pattern (one `run(cancel)` future owned by the caller): `socket.rs` (reader, writer, keep-alive), `client.rs` (node handler, QR timer) and `session.rs` (connect, watchdog) use `tokio::spawn`; every task ends when its socket closes or the session stops, but they are not owned by a `JoinSet`.
4. A first link and a day of use with a real phone, with the flag on, before the TS connector is removed.

## Open problems
- Live interop is unverified. The byte formats are checked against the TS (recorded fixtures), and the flows against a mock server that I wrote from the same Baileys code; a wrong guess shared by both would not show. The risky parts are the parts the mock cannot judge: the server's answers to usync, key fetch and group queries, and the media hosts.
- `codebot_messaging::AdapterError` has no WhatsApp refusal variant. The service's `RefusalCause::WhatsAppRefused` needs one (owner of `crates/messaging`), for example `AdapterError::WhatsAppRefused { code }`.
- `crates/messaging/src/lib.rs` still says WhatsApp is not ported (owner of `crates/messaging`).
- Baileys sends nothing to a phone-number contact that has no LID (the key fetch only asks by LID). The port does the same.

## Last run
- `cargo test -p codebot-whatsapp`: 64 unit (51 in `app/`), client_flow 4, protocol_fixtures 6, session_flow 2, signal_vectors 6, store_compat 1: all pass. `cargo clippy -p codebot-whatsapp --all-targets`: clean after `clippy --fix` on this crate only. vitest `whatsapp.test.ts`: 3 pass.

## How to test
- From the clone, through `~/Developer/heavy-lock.sh`, one command per call:
  - `cargo test -p codebot-whatsapp`
  - `cargo clippy -p codebot-whatsapp --all-targets`
- Fixtures are recorded from the real TS with bun (no network): `~/.bun/bin/bun crates/whatsapp/tools/record-protocol.ts` (codec, noise, payloads, pairing, creds) and `~/.bun/bin/bun crates/whatsapp/tools/record-store.ts` (a store file written by `auth-store.ts`). The Signal vectors in `tests/fixtures/{session-*,sender-keys,signatures,x25519}.json` come from the TS Signal code.
- Tests:
  - `tests/protocol_fixtures.rs`, `tests/signal_vectors.rs`: byte-equal to the TS.
  - `tests/store_compat.rs`: the Rust store opens the TS store file and reads creds, keys, outbound, journal, posts and meta.
  - `tests/client_flow.rs` (mock server in `tests/support`, a websocket on 127.0.0.1 with a test certificate root and fake contact devices): QR pairing with the refresh, pair-success and the signed reply, restart, login with 812 prekeys, receiving `pkmsg` and a second message, receipts, sending 1:1 with device-sent copies and the device identity, the privacy token, server ack, delivery receipt, 401; groups (sender key in, sender key out, sender key memory); 440; a certificate from the wrong root is refused.
  - `tests/session_flow.rs`: posts by LID with the ack, an edit to the same chat with a refusal, a reconnect after a drop, the 515 restart, 401 to `logged_out`, the unread buffer, read-only chats.
  - Unit tests in `media.rs`, `compose.rs`, `session.rs`, `message.rs` and the signal modules.
- `src/main/rust-bridge/whatsapp.test.ts`: `node_modules/.bin/vitest run src/main/rust-bridge/whatsapp.test.ts` (node 24 first on `PATH`).
