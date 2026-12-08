# Brief p3-providers (resume)
Read docs/rust-migration/status/wp3.md, status/p2-integration.md, status/p3-core.md.
A first run was stopped by a session restart; it committed 1cbae483b9 (real TS Codex traces: prompt, interrupt, resume, crash) and partial work in 52b8633bb2. Continue from there.
Package: finish crates/providers (Codex app-server + ACP) and make it usable by the app.
1. Real traces from the TS clients (src/backend/app-server-client.ts, acp-*.ts) against the repo's fake providers (see .claude/codebase/testing-and-scripts.md): cover tool approval, model list, login status, and ACP too; compare Rust vs TS event sequences; fix differences.
2. Port model catalog logic (src/backend/agent/model-catalog.ts, provider-models.ts) with conformance fixtures.
3. Replace the probe-only adapter src/main/rust-bridge/providers.ts with a real client implementing the interface the TS AppServerClient/ACP client exposes, behind CODEBOT_RUST_PROVIDERS (off). Do NOT edit src/main/index.ts or src/main/rust-bridge/index.ts; put wiring patches in your status file.
4. Decide ACP transport (own JSON-RPC vs the agent-client-protocol crate); document why.
