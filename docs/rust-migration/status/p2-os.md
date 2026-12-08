# p2-os status: S4 OS services (crate `os`)

## Done
- `crates/os`: secrets (obk1 key-file cipher byte-identical to TS, Electron safeStorage macOS/Linux/Windows blob formats, keyring store, Claude mac credential read), notifications (notify-rust), idle, process launcher (spawn/stdin/kill/kill-tree/shutdown), resource monitor (ps parser, provider trees, device class, sysinfo lister), line-JSON host `codebot-os-host`.
- `src/main/rust-bridge/os.ts` (flag `CODEBOT_RUST_OS`, off).
- Golden conformance from TS: `crates/os/tests/golden/record.mjs` -> `golden.json`.
- Docs: `docs/rust-migration/os-services.md` (secret formats, koffi table, shell leftovers, contract additions).

## Next (ordered)
1. Windows: DPAPI unwrap of the `Local State` key, `CredReadW` for Claude sign-in, GetShortPathNameW, WTS session state (needs an unsafe-allowed module); run launcher tests on Windows.
2. Linux: Secret Service (v11) password lookup; decide `sync-secret-service` vs keyutils; test notify/idle on X11 and Wayland.
3. Wire `os.ts` into real callers behind the flag (secret cipher in `account-service-access.ts`, resource monitor lister, launcher host swap) and add contract groups.
4. Shell: notification callbacks, power events, koffi window calls.

## Open problems
- Only macOS tested. Windows/Linux branches compile-gated but unrun.
- Reading the macOS "OpenBot Code Safe Storage" Keychain item prompts the user once per binary; not exercised (never read real secrets).
- `notify.show` was not run live (would pop a notification).

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p2-os
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-os
CODEBOT_OS_KEYRING_TESTS=1 /Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-os keyring   # touches the login keychain, test service only
bun crates/os/tests/golden/record.mjs   # re-record TS golden
```
