# Plan: Rust owns the main database (`codebot.db`)

Decision (user): YES, the main database moves to Rust. This is the design and the state after slice 1 (`crates/db`, branch `rust-rewrite`).

## What exists today (TS)
- `src/backend/database/database-core.ts` opens `codebot.db` with `node:sqlite` in the main process: WAL, `foreign_keys=ON`, `busy_timeout=5000`, `synchronous=NORMAL`, two SQL functions (`codebot_collapse_whitespace`, `codebot_lowercase`), then `migrateCodeBotDatabase` (62 frozen migrations, 8 to 69) and `migrateProjectTables` (3 frozen migrations, table `cb_schema_migrations`), then `chmod 600`.
- About 12k lines of TS on top (`CodeBotDatabase`, conversation, roster, usage, mailbox, provider history, thread compaction, memory store...). All of it uses one synchronous connection and `dispatch(commandId, events, project)`: an event is appended to `orchestration_events`, a projection table is updated, a receipt is stored, all in one transaction.
- The agent shared-data DB (`agent-database-host`) is a different thing and already has a Rust host (WP2).

## Design: one writer at a time
Rust uses `rusqlite` (bundled SQLite 3.5x, FTS5, JSON1, math functions) with the same file, the same pragmas and the same functions. The Rust code in `crates/db`:
- `schema.rs`: `migrate_codebot_database`, `migrate_project_tables`, same rules as TS (contiguous registry, refuse newer DB, FK check per migration, `quick_check`, VACUUM after the two big rewrite migrations).
- `migrations/mNNNN.rs` and `project_migrations.rs`: ports of every frozen migration. SQL text is copied byte for byte (SQLite keeps the text in `sqlite_master`).
- `store.rs`: `CodeBotDb::open` (mkdir 0700, WAL, pragmas, functions, migrate, chmod 0600, empty `-wal` on failure so the next start checks integrity) and `dispatch` (same transaction shape and receipts as `DatabaseCore.dispatch`; nested calls use a savepoint).
- `memory.rs`: the typed API for the agent memory tables (see below).

### How TS calls Rust during the move
Two options were weighed:
1. **Typed query API over the bridge** (`db:memory.list`, `db:memory.save`, ...) in `codebot-core`, called from a thin TS facade with the same method names as today (`AgentMemoryStore`, later `CodeBotDatabase` parts). Rust is the only writer and the only opener.
2. **Keep `node:sqlite` reads and let Rust write.** Rejected: two connections in two processes against one WAL file is allowed by SQLite, but reads would race the writer's multi-statement projections and the TS migrator could run a second time. It also keeps all of the TS code that is meant to go away.

**Chosen: option 1, in slices, per aggregate.** Order of slices: (a) open/migrate + memory (done in Rust, wiring pending), (b) agent roster + usage, (c) conversation and thread projections, (d) mailbox/provider history/compaction. Until a slice is switched on, TS stays the owner of the whole file. The switch is one flag, `CODEBOT_RUST_MAIN_DB=1` (read by `rustMainDatabaseEnabled()` in `src/main/rust-bridge/db.ts`). With the flag on, the TS side does NOT open `codebot.db` for writing; slices not yet ported call Rust through a generic `db:sql` read endpoint only (reads allowed, writes refused) until their aggregate is ported. This keeps the "only ONE writer" rule: the flag moves ownership of the entire file, so ports must land before the flag is shipped. For dev, TS-only code paths that still write must be routed through Rust first.

### Migration ownership
- The migrator runs in whoever opens the file first. After the switch it is Rust only. TS keeps `migrateCodeBotDatabase` until the flag is the default, because TS tests and old builds use it. Both refuse a newer database (same text), so an old TS build cannot damage a DB Rust has upgraded past it.
- New migrations after the switch are written in Rust only (`mNNNN.rs` + registry line + a new fixture); the TS registry gets a matching file until TS is removed (the parity test fails if they drift).
- The two data migrations with real logic (0008 history compaction, 0013 agent id rewrite, 0032 memory selection) are exercised with custom data in the fixtures.

### Schema parity test (done)
`src/main/rust-bridge/db-parity.test.ts` (run with `CODEBOT_DB_WRITE_FIXTURES=1`, Node 22+) builds with the TS code and the test harness of `src/backend/migration-harness.ts`: a fresh install, released schemas (v0.1.12, v0.3.0, v0.17.0, v0.45.0, v0.77.0: new install and upgraded), databases built at versions 8, 13, 32, 46, 63, each empty and with a row in every table, plus three hand-made data cases. For each it records the dump before (exact object SQL, all rows as `quote()` text) and the dump after the TS migration. `crates/db/tests/parity.rs` rebuilds the "before" state in a temp file, runs the Rust migrator and requires the same object SQL (byte for byte) and the same rows, FK pragma back ON, and a second run changing nothing. Fixtures: `crates/db/tests/parity/fixtures.json` (1.3 MB; regenerate whenever a migration is added).

### Typed API in slice 1
- `dispatch` / `command_result` / `delete_events_and_receipt` (event log + receipts).
- `AgentMemoryStore`: list, get, count, create/update manual, `save_automatic` (expected updatedAt and selection revision checks), delete, clear, duplicate, `list_for_sites`, selections (`list_selections`, `selection_state`, `set_inclusions` with budget/conflict/user-controlled errors), the 500-char and per-agent limit rules, dedupe-by-text merge with selection merge. Read-side search and paging stay in `codebot-catalog` (`memory.rs`, same SQL) until both move behind one DB endpoint. This unblocks "memory store writes" noted in status/p2-catalog.md.
- Round trip with the TS store on one file, both directions, is tested (`db-roundtrip.test.ts` + `crates/db/tests/memory.rs`).

### Rollback
- Flag off = TS opens the file as before. Rust never makes a change the TS migrator cannot read: it uses the same schema, the same `schema_migrations` rows and only ever the same projections.
- Before the first Rust migration of a real user file, the app should copy `codebot.db` (+ `-wal`) to `codebot.db.pre-rust-<version>` (not done yet; belongs to the wiring slice). A migration step is atomic (one transaction), so a crash leaves the previous version.
- A newer DB stays unreadable to older builds in both worlds (`NewerDatabaseError`), as today.

## Known differences from TS (accepted)
- After an unclean close Rust always runs `quick_check` before migrating (TS can use a separate probe process first).
- JSON written by Rust uses `serde_json`: numbers like `1.0` keep their text where JS prints `1` (only matters for hand edited payloads; migration 0008 keeps raw value text to stay exact).
- JS string length rules use UTF-16 units; the Rust code counts the same way where the contract needs it (memory text 500).
- `toLocaleLowerCase` is approximated by Rust `to_lowercase` (root locale); the SQL function is only used for matching.
