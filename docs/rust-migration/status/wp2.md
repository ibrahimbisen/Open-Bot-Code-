# WP2 status: Rust database host (crates/db)

## Done
- `crates/db`: lib `codebot_db` + binary `codebot-db-host`. rusqlite 0.43, bundled SQLite. Same frozen line protocol as `agent-database-host.ts` (ready line, one JSON request per line, one response per line, silent ignore of junk lines, open-file cache of 8, user_version 1 check, hot-journal retry, permission repair retry, integrity-check, close).
- Authorizer ported 1:1 (`src/authorizer.rs`, pure function over raw SQLite action codes).
- `src/main/rust-bridge/db.ts`: `rustDatabaseHostEnabled()` (env `CODEBOT_RUST_DB=1`, off by default), `spawnRustAgentDatabaseHost()` returning the existing `AgentDatabaseHostProcess` shape. `src/main/agent-database-host-process.ts` calls it when the flag is on. The TS supervisor (deadline, kill, restart, backoff) is reused unchanged: kill-on-block is the TS side.
- `.cargo/config.toml` (new, repo root): `LIBSQLITE3_FLAGS=-DSQLITE_ENABLE_MATH_FUNCTIONS` so bundled SQLite has sqrt/ceil/etc like node:sqlite. Root-level file, shared by all crates; harmless for others.
- Test hook: `agent-database-version.test.ts` uses the Rust binary when `CODEBOT_RUST_DB=1`.

## Tests
- `cargo test -p codebot-db`: 10 pass. `tests/golden.rs` replays 77 recorded steps from the TS host (`tests/golden/ts-host.golden.jsonl`, made by `tests/golden/record.mjs` from `cases.json`, Node 24) and compares every response (all equal). `tests/behaviour.rs`: deny-list, provisioning rules, parser junk + 3000-case fuzz, large blob/text, busy timeout, 4 threads writing one file, WAL file from another writer, eviction.
- `tests/ts/supervisor-smoke.ts`: TS supervisor + Rust host: statement, blocked statement killed at deadline, host restarted. Run: `CODEBOT_DB_HOST_BIN=<bin> node --disable-warning=ExperimentalWarning --import tsx crates/db/tests/ts/supervisor-smoke.ts` (Node 24, `node_modules` symlinked to the old repo's).
- Benchmark `tests/bench/bench.mjs ts|rust <bin>`: 100k-row insert 42 vs 41 ms, 3000 point reads 176 vs 97, 300x500-row reads 130 vs 103, 2000 writes 565 vs 530 (TS vs Rust).
- Run cargo with `export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/wp2` through `heavy-lock.sh`.

## Deliberate TS quirks copied
- JS numbers bind as REAL (so `?`=3 into a TEXT column stores '3.0'); integers beyond 2^53 in results fail with the node:sqlite message; multi-statement SQL runs only the first statement.
- Not matched: lone-surrogate cut inside a truncated emoji (Rust stops before the pair).

## Next (ordered)
1. Run the vitest `agent-database-version.test.ts` with `CODEBOT_RUST_DB=1`: could NOT run here (new folder has no `@codebot/*` workspace links; `bun install` was avoided). Needs a real install in the new folder.
2. Rust-writes-then-TS-reads round trip on one file in both directions (golden covers TS-made files read by Rust; add the reverse, plus quick_check on a TS-made file).
3. Decide scope for the main `codebot.db`: the main DB (`database-core.ts`, migrations, `codebot-database*.test.ts`, schema parity) is in-process `node:sqlite`, NOT behind this host. The plan's "whole DB test suite with the Rust host" and "migrations from either host" cannot be met by this protocol. Options: (a) new Rust-owned codebot.db access layer (large, part of the S1 data section), (b) leave the main DB in TS for now. Needs a user decision.
4. Wire packaging: ship `codebot-db-host` in `resources/bin`, `verify-macos-package.ts`, `scripts/agent-database-host-start-e2e.ts` variant.
5. Windows/Linux CI runs of `cargo test`; Windows permission-repair path is only a read-only-flag fallback.
6. Optionally compare error text for rarer errors (SQLITE_FULL path, readonly retry) with a forced-limit golden case.

## Open problems
- WAL: the host never sets journal mode (same as TS); WAL is only tested for files other writers created.
- Old repo: only read from. Vitest was run once there via the symlink and may have written a cache under its `node_modules/.vite`; nothing else.
