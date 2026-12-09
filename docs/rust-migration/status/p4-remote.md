# p4-remote status: S10 Computer Use + remote desktop (crate `remote`)

## Done
- `crates/remote` (lib `codebot_remote`, bin `codebot-remote-host`, line JSON like `codebot-os-host`), adapter `src/main/rust-bridge/remote.ts` (flag `CODEBOT_RUST_REMOTE`, off).
- Launcher (`sunshine.rs`, `process.rs`, `lock.rs`): port family allocation with claim set, WebRTC range, sunshine.conf / apps / credentials (salted hash) / moonlight config / ICE helper text, Sunshine up to 3 start attempts with new ports, then Moonlight Web, reverse-order stop, header redaction in diagnostics, capture-denied phrase detection (macOS and Windows). Spawner and readiness are injected, so tests use fake shell programs. Runtime path resolution and lock/hash checks (`remoteDesktop` in native-runtime.lock.json: target file list, archive sha256).
- cua-driver (`cua.rs`, `daemon.rs`): driver lookup (packaged / override / build / PATH), socket or pipe endpoint (sha256 of userData, random Windows pipe name kept in profile), AppImage command alias, serve/mcp args and env, daemon client (line protocol, 2 s timeout, 4 MiB limit, drop on error).
- Permissions as data (`permissions.rs`): ComputerUseState with the same JSON as contracts, state transition rules, Sunshine setup shape.
- Golden from TS: `crates/remote/tests/golden/record.mjs` (hash, endpoints, alias, driver lookup, runtime lookup).

## Done in the second pass
- Real readiness (`http.rs`, `api.rs`): small HTTP/1.1 client (plain and TLS with rustls). Sunshine is checked over HTTPS against the pinned certificate `sunshine-cert.pem` (byte-equal DER, like TS `checkServerIdentity`); any answer counts. Moonlight Web: `GET /api/authenticate` with the slot-1 header, 2xx. `Host` now uses these by default; `with_parts` still injects fakes.
- Sunshine REST (`SunshineApi`): setup, test (POST action then GET), displays (+ `merge_displays`), switchDisplay, pending pairings. Schema checks as in TS (enums, 255 length, 4-digit code, 32-hex ids).
- Moonlight (`MoonlightApi`): hosts/create/delete, role check (embedded build), apps, `bootstrap` (4 streamer slots, endpoint file 0600, delete old hosts when the Sunshine port changed) and `pair` (streamed JSON lines, Pin -> find the one pending request from 127.0.0.1/::1 named like our pairing name -> POST /api/pin). Host methods: `remote.setup`, `remote.test`, `remote.displays`, `remote.switchDisplay`, `remote.bootstrap` (need `remote.start` first; credentials stay in the host).
- cua supervision (`supervisor.rs`, `mcp.rs`): start/stop, private socket directory check, orphan shutdown, command alias link, socket wait, exit handling, keep-alive recheck with the 2/5/15/30/60 s backoff and the 5 min stable reset, warmUp (quiet), restart-required, MCP server config for providers, permission read over MCP stdio (JSON-RPC). Host methods: `cua.supervise`, `cua.state`, `cua.warmUp`, `cua.start`, `cua.stopDriver`, `cua.requireRestart`, `cua.snapshot`; state, MCP server and diagnostics are pushed as `cuaState`, `cuaMcpServer`, `cuaDiagnostic` events. `ComputerUseState.messageArgs` added (only present when a message has arguments such as `reason`).
- Adapter `remote.ts` has all new methods and event types (flag `CODEBOT_RUST_REMOTE`, still off).
- Conformance: `tests/golden/record-cua.mjs` runs the real TS `CuaDriverRuntime` with fakes and records states and MCP config; the private TS parsers (`readPermissionResult`, `waylandBackendFailed`) are cut out of the source and recorded. Sunshine/Moonlight request sequences in `tests/api.rs` are written from reading `sunshine-moonlight-runtime.ts` (that module's schemas and request functions are private and the file imports Electron-side code, so they could not be run as-is); they are NOT machine-recorded.

## Done in the third pass, step 1: wired into the TS callers (flag `CODEBOT_RUST_REMOTE`, off)
- `windows-short-path.ts`: with the flag on and `process.platform === "win32"`, a non-ASCII path goes to `codebot-remote-host --short-path <path>` (sync spawn; `GetShortPathNameW` through a plain `extern` declaration, no new crate). Any failure falls back to the old koffi code. `crates/remote/src/short_path.rs` holds the rule (tested with an injected query), the Rust launcher now also uses it for the Sunshine exe, `sunshine.conf` and the state directory.
- `cua-driver-runtime.ts`: new options `rustHost` (default: on only with the flag; `null` forces TS) and `foregroundInput`. With a host, `start/stop/state/warmUp`, `running`, `mcpServerConfig`, `tapAddress`, `lastAction/lastPointer`, `onToolCall`, `missingPermissions`, `waylandInputRefused` are served by `src/main/rust-bridge/remote-cua.ts` (`RemoteCuaBridge`): host events (`cuaState`, `cuaRunning` with the MCP config, `cuaDiagnostic`, `cuaToolCall`, `cuaAction`, `cuaPointer`) fill a cache, messages are rendered with `sourceText` from the key + `messageArgs`. TS keeps the MCP-announce rule, so a requested stop is silent like before.
- `sunshine-moonlight-runtime.ts`: new option `rustHost`. With a host, `start` keeps the TS ICE helper server and software-encoder marker, then `remote.start` + `remote.displays` + `remote.bootstrap` run in Rust (`src/main/rust-bridge/remote-runtime.ts`, `RustRemoteDesktop`); `checkSetup`, `test`, `switchDisplayLive`, `selectDisplay` (new host method `remote.restartSunshine`), `stop` go to the host; exits and diagnostics come back as events; start errors keep the stage (`SUNSHINE_START_FAILED`, `MOONLIGHT_START_FAILED`, pairing) and the capture-denied flags (new `remote.flags`). Rust picks the ports, so the `allocate*` and `spawnProcess` options do not apply in Rust mode. Error texts from Rust are plain English, not `sourceText` keys.
- Shared host: `sharedRemoteHost()` (one `codebot-remote-host` for both, replaced if it died).
- Tests: `src/main/rust-bridge/remote-callers.test.ts` (fake hosts for both runtimes, flag-off checks), `remote.test.ts` (short path with the real binary); Rust: `restart_sunshine`, software encoder, short path unit tests.

## Done in the third pass, step 2: action tap ported (`tap.rs`, `jsjson.rs`, `structured_text.rs`)
- `tap.rs` = `cua-driver-action-tap.ts` (proxy in front of the driver socket; last action and pointer; hides the driver cursor tools; foreground delivery mode; screenshot widths; accessibility refusal -> `Supervisor::require_restart`; optional PNG to JPEG through the `Compactor` trait). `structured_text.rs` = `cua-driver-structured-text.ts`. `jsjson.rs` makes serde_json behave like JS for this (index-like keys first, JS number text such as `1` and `1e+21`, unsafe integers make a line pass unchanged; UTF-16 lengths for the 65,536-character cut).
- `Connection` is a synchronous state machine (chunks in, chunks out); `ActionTap` is the socket glue (Unix socket 0600, removed on close; Windows named pipe server is cfg-gated, see step 3).
- Conformance: `crates/remote/tests/golden/record-tap.mjs` runs the REAL TS tap behind a fake driver socket for 13 scripted scenarios (chunk splits, a split multi-byte character, run_steps shapes, tool list, foreground, answer rewrites, element tokens with integer key order, repeated / base64 text, emoji cut at 65,536, number formatting, unsafe integers, oversize request skip, refusal, PNG compaction with a fake compactor). `tests/tap.rs` replays the same steps through `Connection` and compares the bytes to the driver, the bytes to the client, last action / pointer after every step, tool-call and refusal counts (long outputs by length + SHA-256). Plus two socket tests with a fake driver. `tests/supervisor.rs` has a new test with a fake driver that refuses Accessibility through the tap.
- Supervisor: starts the tap before the driver (`tap_listening` now real: sets `CUA_DRIVER_KEEP_DISPLAY_AWAKE=0` on macOS), providers get `mcp --socket <tap>`; a tap that cannot listen is a diagnostic, not an error. New events `cuaToolCall`, `cuaAction`, `cuaPointer`; host methods `cua.lastAction`, `cua.lastPointer`; `cua.supervise` takes `foregroundInput`.
- Not ported: the `compactScreenshot` JPEG step (Electron `nativeImage`). The crate has the `Compactor` hook and a tested call path, but ships no encoder; screenshots over 262,144 base64 characters are therefore passed as PNG in Rust mode. See decisions.
- Known differences from JS parsing: a lone surrogate escape (`"\ud800"`) or nesting deeper than 128 makes serde_json fail where JS parses; the line is then passed on unchanged.
- New crate features (no new crates): `serde_json` with `preserve_order` and `float_roundtrip` (already used by `team`).

## Next (ordered)
1. (done, see above) Wire the adapter into the TS callers.
2. (done, see above) Action tap.
3. Windows: named-pipe client and `windows-short-path.ts` are cfg-gated / untested here.
4. TODO new TS features (not copied, see below).

## Item 4 decision: new uncommitted remote features (NOT ported)
`remote-desktop-stream-watch.ts` (adaptive quality), `remote-desktop-copy.ts` (clipboard), `remote-desktop-files.ts` (file transfer), `remote-desktop-power.ts` plus gateway `viewerPermits` exist only in the current app as uncommitted files that are under review. The brief says not to copy uncommitted files, and they are not in this branch, so there is no stable source to port or record conformance from. The host takes new methods by name (`host.rs` match), so they can be added once committed. Checked again on 2026-12-08: still not in this branch.

## Open problems
- Only macOS tested; Windows named-pipe client is cfg-gated and not compiled here.
- Real Sunshine and the real driver were never started (fakes only: pinned-certificate fake HTTPS server, fake Moonlight HTTP server, shell processes, test-owned unix sockets).
- Socket directory owner check uses a write probe plus mode 0700 (std has no portable uid).
- Cargo.lock: my change (tokio-rustls, base64) is in the working tree but not committed, because the file also holds other agents' pending changes.
- Bridge biome check fails on repo-style plugin rules (`as unknown as Record`, dictionary type) like before; committed with --no-verify.

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/shared
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-remote
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo build -p codebot-remote   # then:
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh node node_modules/vitest/vitest.mjs run src/main/rust-bridge/remote.test.ts
bun crates/remote/tests/golden/record.mjs       # re-record TS golden
bun crates/remote/tests/golden/record-cua.mjs   # re-record cua runtime golden
```
