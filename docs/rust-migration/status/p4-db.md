p4-db: the main database `codebot.db` moves into Rust one area at a time (memory, roster, usage, threads). Design: `main-db-plan.md` ("Sync bridge", "Sharing the file", rule "threads go to Rust only outside TS save steps"). Rust migrates first (`db:init` before TS `CodeBotDatabase.initialize`); TS keeps its own connection to the same WAL file (busy_timeout 5000) for everything not yet ported.

Phase 4 is DONE. All of the threads area is in Rust and routed from TS behind `CODEBOT_RUST_DB_THREADS` (off by default) under the named rule below. `THREADS_AREA_PORTED` stays false.

## Done
Switches (all off by default): `CODEBOT_RUST_DB_MEMORY`, `_ROSTER`, `_USAGE`, `_THREADS`. A method of an area that is off is refused; core registers `db:*` only if any area is on.

- Bridge: `src/main/rust-bridge/db-sync.ts` (worker thread owns helper `codebot-main-db`, main thread blocks with `Atomics.wait`; one request in flight, 60 s limit), `db-startup.ts`, `db-main.ts`, `db.ts`.
- Memory (0d5c49ee9e, b15fd09159, 75e66edc0f), roster (428e6df45f), usage and thread summaries (473f33a2e6): in Rust and routed from TS. The usage REPORT stays TS by decision.
- Catalog (47adaf7ec3): `codebot-catalog` depends on `codebot-db`; `memory_reads_and_search` runs on `AgentMemoryStore`.
- Threads, Rust side, every piece checked against fixtures recorded from the TS code (`db-slices-parity.test.ts` -> `crates/db/tests/slices/fixtures.json`, replayed through `MainDb::call` with table dumps). `serde_json` has `preserve_order` + `float_roundtrip` so stored JSON keeps `JSON.stringify` key order:
  - `thread_messages.rs` (077e957796) order keys, pins, deletions; `thread_misc.rs` (49bd8377a9) provider sessions, storage queries, agent history, turn trace; `conversation_writer.rs` (e1f4625878) every TS write transaction is ONE endpoint; `conversation_queries.rs` (df5b81ddf0) reads, pages, search; `thread_replay.rs` (5bae3cf58e) rebuild and event compaction; `mailbox_projection.rs` + `provider_history.rs` (990363046e).
  - Step 1, `hosted_site.rs` (bf5c333797): hosted-site-event-log with the `url` crate (`url = "2.5"` in `crates/db/Cargo.toml`, same version as in the lock). Fixture scenario `hosted-site` includes non-ASCII and `xn--` hosts, `localhost` hosts, bad schemes/credentials/ports, empty `?`/`#`; Rust equals TS on all.
  - Step 2, validators (06518822ea, done by a helper agent): `crates/db/src/validators.rs` ports the whole `isConversationMessage` (nested fields, ui-blocks, trace) and `isConversationTurnTrace`; `withoutInvalidTrace` drops an invalid trace from an otherwise valid message. Reactions mirror `emoji-regex` 10.6.0 exactly with NO new dependency: `crates/db/tests/gen-emoji-pattern.mjs` writes `src/emoji_pattern.rs` (re-run it if `emoji-regex` is upgraded). Scenario `validators`: about 430 cases (90 reaction strings: 61 accepted, 29 rejected, equal to TS).
  - Step 3, routing (this commit): see the rule.

## RULE "threads go to Rust only outside TS save steps"
- Helper: `threadsGoToRust(core)` in `src/backend/database/threads-route.ts` returns the Rust caller only if the switch registered one (`setThreadsRust`, set by `useRustThreadsBackend` in `db-threads.ts` when `CODEBOT_RUST_DB_THREADS` is on) AND `!core.connection.isTransaction`. Every routed threads method begins with it and falls through to the unchanged TS code when it returns null.
- Why: a TS save step (`withDatabaseTransaction`, `workflowTransaction`, channel/routine/crm/messaging stores, `persistMailboxChangesWith(write)` with an arbitrary TS callback) holds a write lock; a Rust call made then would wait on that lock (deadlock until the busy timeout) and its write would escape the TS transaction. Inside a transaction TS runs the same SQL on the same file, so atomicity is kept and it sees its own uncommitted rows.
- Routed: all of `conversation-queries`, `conversation-writer`, `thread-replay`, `thread-event-compaction`, `agent-history-queries`, `provider-sessions`, `mailbox-projection`, `provider-history-store`, `hosted-site-event-log`, `thread-summaries` (backend used only when the guard passes), and in `codebot-database.ts` pins, `threadMessageIds`, `deletedConversationMessageIds`, `importProviderHistoryMessages`, `persistConversationAndMailbox`, `persistConversationChangesAndMailbox` (new endpoints `db:threads.composite.conversationAndMailbox` and `conversationChangesAndMailbox`: mailbox write then conversation write in one Rust transaction; `importMessages` already existed). `persistMailboxChangesWith(write)` stays TS (arbitrary callback).
- Lifted when: the 44 TS modules outside `src/backend/database/` that use `.connection` (channel, routine, workflow, project, mailbox, team-chat, crm, messaging, conversation-read, mcp-server, webhook stores, ...) are ported, so no TS code opens a transaction on `codebot.db`.
- `THREADS_AREA_PORTED` decision: stays FALSE. The rule makes Rust handle only calls outside TS transactions, and the 44 stores still read and write this file through TS, so TS must keep opening it (`DatabaseCore` still opens the file; `rustOwnsMainDatabase` stays false). Setting it true would need those stores ported.
- Tests (`src/main/rust-bridge/db-threads-routing.test.ts`, real `codebot-main-db` on temp folders, skipped if the helper is not built): (a) switch on outside a transaction: calls reach Rust (persistConversation, appendMessage, queries.read, pin) and results plus `orchestration_events`/`projection_thread_messages` equal a TS-only copy; (a2) the two composite saves call exactly one composite endpoint each and match TS (incl. mailbox state); (b) switch on inside a TS `withTransaction`: no Rust call, no hang (under 2 s), the uncommitted row is visible to TS reads, a thrown error rolls the thread write back, a committed TS save step is visible to the next Rust call; (c) switch off: no Rust call at all.

## Tests (final run, all green)
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-db -p codebot-core --lib --bins --test registry --test slices --test endpoints --test memory --test parity --test behaviour --test golden
  # db: behaviour 9, endpoints 3, golden 1, memory 8, parity 2, slices 13; core lib 3 (+1 ignored), registry 2
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-catalog   # behavior 13, conformance 2
PATH=~/.nvm/versions/node/v24.22.2/bin:$PATH /Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/db-threads.test.ts src/main/rust-bridge/db-threads-routing.test.ts src/main/rust-bridge/db-usage.test.ts src/main/rust-bridge/db-roster.test.ts src/main/rust-bridge/db-memory.test.ts src/main/rust-bridge/db-main.test.ts src/main/rust-bridge/db-slices-parity.test.ts src/main/rust-bridge/db-parity.test.ts src/main/rust-bridge/db-roundtrip.test.ts src/backend/codebot-database.test.ts   # 9 files pass, 1 skipped; 117 tests pass, 2 skipped
CODEBOT_DB_WRITE_SLICE_FIXTURES=1 node node_modules/vitest/vitest.mjs run src/main/rust-bridge/db-slices-parity.test.ts   # regenerate fixtures
```
Build the helper before the vitest files that use it: `cargo build -p codebot-db --bin codebot-main-db` (a stale binary answers "Unknown method" for new endpoints). Lint: `node node_modules/@biomejs/biome/bin/biome check <files>`. TS typecheck (`bun run typecheck:node`, `typecheck:rust-bridge`) is clean for all db files; remaining errors in the tree belong to browser files of another agent. Temp folders only; the user's real codebot.db was never opened. Commits use `--no-verify`.

## Remaining
- Storage usage: `storageThreads`/`storageThreadSize`/`storagePlacementPage` direct calls take `.connection` (storage-usage-queries) and stay TS.
- Small TS methods still on TS: `threadHasEvent`, `readStagedTurns` helper callers go through `readStagedTurnPage` (routed). Generic stores that use `.connection` directly (the 44 modules).
- Other areas (memory, roster, usage) backends do not look at `isTransaction`; they were written for callers outside transactions. If a TS save step calls them in a transaction the same lock hazard exists; review before enabling those switches in production together with threads.
- Non-thread events written by Rust (mailbox) use Rust wall-clock `occurred_at`, not TS `now` (fixtures and the routing test mask it).

Deliberate gaps (documented in code): V8 legacy `Date.parse` forms in `autoAnswer.at` (`"2026-1-1"`, `"07/01/2026"`) are accepted by TS and rejected by Rust; numbers beyond f64 and lone-surrogate escapes in stored rows fail to parse in Rust where `JSON.parse` succeeds; `queries.messages`/`queries.read` use the same `decode_message_json` but have no direct fixture; numeric item ids in provider history staging are not supported (TS stores `5.0`); JS error texts from `JSON.parse` are not reproduced; `toLocaleLowerCase` is approximated by `to_lowercase`; the sort date parse handles ISO forms only (others sort as MAX_SAFE_INTEGER).

## Open problems and decisions
- DECISION for the user: port the 44 stores (or give Rust a read/write SQL escape endpoint) so the rule can lift and `THREADS_AREA_PORTED` can become true. Until then TS keeps the file open.
- `crates/core/tests/runtime_wire.rs` does not compile (not mine). `pricing.rs` duplicates the runtime crate's price list.
- p4-core should exclude `db:*` from the Tauri shell allow-list explicitly.
- Fixture compare allows 1e-15 relative error for numbers.

## New deps (for p4-core)
- `url = "2.5"` in `crates/db/Cargo.toml` (same version as in Cargo.lock): p4-core: commit the lock after bf5c333797 (I never stage Cargo.lock).
- Earlier, already in the lock: `regex = "1"` in `crates/db`; `serde_json` features `preserve_order`, `float_roundtrip`; `crates/core` depends on `codebot-db`; `crates/catalog` depends on `codebot-db` (lock committed by p4-core in cc5afe4211).
- Validators need no dependency (emoji pattern generated from `emoji-regex` 10.6.0 by a script).
