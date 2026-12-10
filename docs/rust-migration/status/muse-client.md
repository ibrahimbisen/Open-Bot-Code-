# MUSE-CLIENT status

Owner: MUSE-CLIENT. Scope: the Muse provider client in Rust so that the Rust agent host can run Muse agents: ports of
`src/backend/muse-client.ts` (1112 lines), `src/backend/muse-protocol.ts`, `src/backend/agent/muse-login.ts`, the Muse
parts of `provider-drivers.ts` / `provider-runtime.ts`, and the parts of `@muse-code/sdk` 1.4.12 that they use.

## Plan (posted in integration-health.md, 2026-12-10 06:10)

1. Plan and interface (done: integration-health "MUSE-CLIENT").
2. Protocol and core turn path, with a replay against the TS client.
3. Sign-in (`startMuseDeviceLogin`) and the account read (`readMuseAccount`); credentials.
4. Errors, restart, model changes, usage.

Files (all mine): `crates/providers/src/{muse_protocol,msp,muse,muse_login}.rs`, `crates/providers/tests/muse_*.rs`,
`crates/providers/tests/muse/`, `crates/providers/tests/ts/record-muse*.ts`, `crates/providers/tests/fixtures/muse-*`.
Shared file touched: `crates/providers/src/lib.rs` (4 `pub mod` lines, CLIENT's file).

SQL: none. `muse-client.ts` and `muse-login.ts` have no database access: the `.connection` hits that P4-DB counted
(area 10 CLIENTS) are `host.connection`, the MSP connection of `@muse-code/sdk`.

## Interface for AGENT-PROV

See integration-health.md, "2026-12-10 06:10 MUSE-CLIENT". Gate: `CODEBOT_RUST_MUSE=1` (off by default).

## Progress

(updated after each step)
