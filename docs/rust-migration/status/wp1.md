# WP1 status: contracts codegen, Rust bridge, conformance harness

Work moved to this folder (branch rust-rewrite). The old repo has none of it.

## Done
- `scripts/gen-rust-contracts.ts` (bun scripts `gen:rust-contracts`, `check:rust-contracts`). Output `crates/contracts/src/generated.rs`: groups `providers`, `explorer`, `app` (84 endpoints, 164 types), `ENDPOINTS` table, `UNSUPPORTED` list, `check_endpoint_json`. Output is stable (second run: no diff). The task text says group "provider"; the real name is `providers`.
- `crates/bridge`: lib + binary `codebot-core` (JSON lines on stdio; `ping`, `echo`, `debug.*`, `shutdown`, `$/cancel`, size limit, BUSY limit, panic to error, shutdown order, watchdog). `--stub-fixtures <dir>` answers from fixtures.
- `src/main/rust-bridge/{flags,client,index}.ts` and `test-support/fake-core.mjs`.
- `tests/conformance/` (22 sample fixtures, TS replay and record, README).
- `docs/rust-migration/runtime-pattern.md`.

## Next (in order)
1. `index.ts` has no test and no typecheck yet (needs `bun run typecheck:node`). Add a vitest with `vi.mock("../trusted-ipc")`.
2. Wire `startRustBridge`, `routeGroupToRust`, `attachRustBridgeToApp` at the app entry (one call site each). Not wired: no existing file was changed.
3. Add a TypeScript fallback when the sidecar is not ready (BoundHandler registers on ipcMain directly, so `routeGroupToRust` throws RustBridgeUnavailableError now).
4. Replace sample fixtures with recordings (`record.ts`) from real handlers.
5. CI: run `bun run check:rust-contracts` and `cargo test`. Add `tests/conformance` to the vitest include list (now covered by `src/main/rust-bridge/conformance.test.ts`).
6. Generator: more groups; numbers are `f64` (ids that need `i64` must be mapped by hand); unions of objects without a literal tag become `serde_json::Value` (see `UNSUPPORTED`).
7. Packaging: add `codebot-core` to extra resources (`bin/`), cross-compile for win/linux.

## Open problems
- Generator needs a TS compiler API. TS 7 has none, so it loads `@typescript/typescript6` (a transitive dependency). This folder has `node_modules` as a symlink to the old repo's.
- Routed groups lose per-endpoint `authorizedHandler` checks; Rust must repeat them before a group is routed.
- Payload validation moves to Rust serde types when routed.

## Test results (13:20)
- cargo: 12 unit + 9 integration tests pass (`cargo test -p codebot-bridge -p codebot-contracts`). Clippy shows 3 warnings, not fixed.
- vitest: 20 tests pass (flags, client, conformance incl. real sidecar). Run with a temp config (the repo vitest.config.ts cannot load without a real node_modules): `/tmp/wp1-vt/vitest.config.mjs` with root = this folder, alias `@codebot/contracts/ipc`.

## How to run
- `export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/wp1`
- `/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-bridge -p codebot-contracts`
- `/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh bun run check:rust-contracts`
- `/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh npx vitest run --project node src/main/rust-bridge` (needs node_modules; the symlink works). The real-sidecar conformance test runs when `codebot-core` is built in `$CARGO_TARGET_DIR/debug`.
