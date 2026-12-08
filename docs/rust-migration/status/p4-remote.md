# p4-remote status: S10 Computer Use + remote desktop (crate `remote`)

## Done
- `crates/remote` (lib `codebot_remote`, bin `codebot-remote-host`, line JSON like `codebot-os-host`), adapter `src/main/rust-bridge/remote.ts` (flag `CODEBOT_RUST_REMOTE`, off).
- Launcher (`sunshine.rs`, `process.rs`, `lock.rs`): port family allocation with claim set, WebRTC range, sunshine.conf / apps / credentials (salted hash) / moonlight config / ICE helper text, Sunshine up to 3 start attempts with new ports, then Moonlight Web, reverse-order stop, header redaction in diagnostics, capture-denied phrase detection (macOS and Windows). Spawner and readiness are injected, so tests use fake shell programs. Runtime path resolution and lock/hash checks (`remoteDesktop` in native-runtime.lock.json: target file list, archive sha256).
- cua-driver (`cua.rs`, `daemon.rs`): driver lookup (packaged / override / build / PATH), socket or pipe endpoint (sha256 of userData, random Windows pipe name kept in profile), AppImage command alias, serve/mcp args and env, daemon client (line protocol, 2 s timeout, 4 MiB limit, drop on error).
- Permissions as data (`permissions.rs`): ComputerUseState with the same JSON as contracts, state transition rules, Sunshine setup shape.
- Golden from TS: `crates/remote/tests/golden/record.mjs` (hash, endpoints, alias, driver lookup, runtime lookup).

## Next (ordered)
1. Real readiness: Sunshine HTTPS with its pinned certificate (`waitForHttps`), Moonlight HTTP; Moonlight bootstrap/pairing and Sunshine REST (`sunshineJson`, setup/test/displays/pairings) over the host.
2. cua daemon supervision in Rust (`CuaDriverRuntime`: orphan stop, recheck backoff constants are in `cua.rs`, permission read over MCP, action tap).
3. Wire the adapter into `sunshine-moonlight-runtime.ts` / `cua-driver-runtime.ts` behind the flag; Windows shortpath (`windows-short-path.ts`).
4. TODO new TS features (not in this branch yet, not copied): adaptive quality `remote-desktop-stream-watch.ts`; clipboard `remote-desktop-copy.ts`; file transfer `remote-desktop-files.ts`; permissions/power `remote-desktop-power.ts` and gateway `viewerPermits`. Add as new host methods.

## Open problems
- Only macOS tested; Windows named-pipe client is cfg-gated and not compiled here.
- Real Sunshine and the real driver were never started.

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-remote
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo build -p codebot-remote   # then:
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/remote.test.ts
bun crates/remote/tests/golden/record.mjs   # re-record TS golden
```
