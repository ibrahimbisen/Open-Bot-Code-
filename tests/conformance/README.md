# Conformance fixtures

One JSON file per call in `fixtures/` (format in `fixture.ts` and `crates/bridge/src/conformance.rs`).
Both sides replay the same files:

- TS: `tests/conformance/replay.ts`, run by `src/main/rust-bridge/conformance.test.ts` (against a TS stub, and against the real sidecar when a binary exists).
- Rust: `cargo test -p codebot-bridge` (`crates/bridge/tests/server.rs`), through the real server loop.

`bun tests/conformance/make-sample-fixtures.ts` rewrites the hand-written samples. Use `record.ts` to record real calls.
