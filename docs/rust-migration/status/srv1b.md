# SRV1-B: `remoteDesktop` (8) and `hostBorrow` (6)

Handoff of 2026-12-10. The split with SRV1 and the asks are in `integration-health.md` (entry "01:56 SRV1-B").

## Done

All 14 rows are TAURI (`ipc-coverage.ts --write`).

- `crates/servers/src/host_borrow/` (`contract.rs`, `file.rs`, `service.rs`, `handlers.rs`): `host-borrow-service.ts`
  and `ipc/host-borrow-handlers.ts`.
- `crates/servers/src/remote_desktop/` (`manager.rs`, `handlers.rs`): `remote-desktop-manager.ts` and the
  `remoteDesktop` handlers of `ipc/team-handlers.ts`.
- Both modules are in `crates/servers/src/lib.rs`.
- `crates/core/src/channels/{host_borrow,remote_desktop}.rs`:
  - The handlers wait for `app_servers(context).ready()` (SRV1).
  - The `host-borrow:*` channels are in `GROUP.remote`.
  - `remote-desktop:event` goes with `emit_to_main_window`.
  - Shutdown steps: 27 (the sharing rule) and 80 (remote desktop).
  - The one sharing rule: `channels::host_borrow::service(&context)`.
- Shared files, with not-ready defaults:
  - `app-services/src/host.rs`: 5 remote desktop methods and `agent_access_levels`.
  - `app-services/src/servers.rs`: `create_remote_desktop_session` and `RemoteDesktopFailure` (SRV1 implements them).
  - `servers/src/texts.rs`: `error.app.finishLocalTest`.
- Parity:
  - `crates/servers/tests/ts/record-srv1b.ts` and `srv1b-electron-stub.ts` record the real TS code into
    `tests/fixtures/{host_borrow,remote_desktop}.json`.
  - `tests/{host_borrow,remote_desktop}_parity.rs` replay them. 5 tests and 18 unit tests pass.
- Checks:
  - Clippy is clean for codebot-servers and codebot-app-services.
  - Core clippy gives no lint in my files.
  - `e2e/run.sh --shell-only` passes.

## In progress

Nothing. The tree compiles with my files.

## Next steps

1. When the core is green, run `cargo clippy -p codebot-core --no-deps -- -D warnings`. Other files had lints on
   2026-12-10.
2. After SRV2 binds the host methods, run the local branches (`checkSetup`, `openSetup`, local `test`, local
   connect) once against the real host.

## Open requests

- SRV2: implement the 5 remote desktop methods on `HostService`.
- HOSTADMIN: `agent_access_levels` (the agent access store).
- SRV2 / HOSTADMIN: the Team API routes (`route-host-borrow.ts`, `route-machine-load.ts`) use
  `channels::host_borrow::service(&context)`.
- RT-WIRE3 / REV-THREADS: the person account source (`setPersonAccountsSource`) is the same `HostBorrowService`:
  - methods `owner_of`, `pending_owner`, `claim_new`, `person_of`, `fallback`, `has_own_account`, `pool_on`, `rule`,
    `may_start`;
  - `source_active()` false is `NO_PEOPLE`.

## Known gaps

- The Linux Wayland idle fallback is not ported.
- A member name cut in a surrogate pair ends in U+FFFD.
- When the sharing file cannot be read, Electron does not start. The core logs the error and keeps the defaults.
