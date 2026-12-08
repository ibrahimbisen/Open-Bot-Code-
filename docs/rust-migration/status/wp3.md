# WP3 status: providers crate (Codex app-server + ACP)

Stopped at the time limit. Code is in `crates/providers`, compiles, clippy clean, 8 unit + 11 fake-CLI + 1 trace-replay tests pass.

## Done
- `rpc.rs`: newline JSON-RPC peer (256 MiB line limit, pending table, timeouts, `jsonrpc:"2.0"` option for ACP).
- `process.rs`: spawn targets (Windows `.bat/.cmd` via `cmd.exe /d /s /c`, port of `cliSpawnTarget`), env (drops `CODEX_WINDOWS_REGISTERED_CORE`), process group on unix, tree kill (`kill` group / `taskkill /T /F`), stderr crash record + redaction, exit explanation (code/signal/detail).
- `codex.rs`: `CodexClient` (start/stop/restart, request, notify, respond, model_list, account/login helpers, release/archive thread, history paging with cursor guards, interrupt stop-watch + abandoned turns, SessionBusy, subagent stop, tool-call cancel tokens, wire param rewrite for thread/start and thread/resume, hang probe via config/read, sandbox warning).
- `acp.rs`: `AcpClient` on the same transport (initialize, authenticate, session new/load/prompt/cancel, set model/config, permission answers, events, crash/restart).
- `releases.rs`: sha256/sha512 file verify (+size), GitHub/npm digest parsing, blocklist parse (tested against the repo's `provider-runtime-blocklist.json`).
- bins: `provider-probe` (prints event trace), `fake-codex`, `fake-acp` (test support, cross-platform, no bun).
- `src/main/rust-bridge/providers.ts`: flag `CODEBOT_RUST_PROVIDERS` (off), probe runner. Not wired into the app.

## Next (ordered)
1. Record real traces from the TS client (`CodexAppServerClient` against `scripts/dev-automation/bench-fake-codex.ts` and `scripts/provider-fakes/*`) and add them as fixtures in `tests/fixtures`; the replay harness in `tests/trace_replay.rs` already takes the format. Current fixture is hand-written from the TS code, NOT recorded.
2. Port the stall clock (15 min / 60 min), Linux sandbox probe, `TurnContext` block injection (app layer), `config/read` hang-probe tests.
3. ACP depth: flavors (`acp-flavor*.ts`), fs/terminal client methods, slash commands, steering, `acp-sign-in`, agent check/scan, opencode child updates. Run against `scripts/provider-fakes/agents/*.ts` via bun.
4. Codex login flow (`codex-login.ts`), idle sessions, archive retries, MCP config, model source (only thin request helpers exist).
5. Release metadata fetching (`provider-runtime-releases.ts` latest-release resolvers) and archive download+extract.
6. Decide on `agent-client-protocol` crate vs this hand-written transport (see problems). Windows/Linux CI runs of the process tests.

## Open problems
- ACP uses own JSON-RPC, not the `agent-client-protocol` crate (single transport, fewer moving versions). Needs the user's OK; unverified against a real ACP CLI.
- Not tested against the real `codex` CLI (not installed here); no tokens spent.
- Windows paths (cmd launcher, taskkill) are unit-tested for string building only, not run on Windows.
- Event ordering assumes one pump task per connection; request ids to the app are UUID strings like the TS client.

## Run tests
```
export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/wp3
/Users/ibrahimbisen/CodeBot/Shared/heavy-lock.sh cargo test -p codebot-providers
$CARGO_TARGET_DIR/debug/provider-probe codex $CARGO_TARGET_DIR/debug/fake-codex
```
