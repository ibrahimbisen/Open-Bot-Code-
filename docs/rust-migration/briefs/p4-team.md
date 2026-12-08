# Brief p4-team
Plan row S8: Team API host (~170 route files) + team-protocol codec (v1..v10) + Signal/TURN WebRTC + team-client. Read plan.md S8, .claude/codebase/main-subdirs-and-ipc.md and packages-and-remote.md, docs/architecture/team-api.md. Create crates/team and src/main/rust-bridge/team.ts.
1. Write docs/rust-migration/team-plan.md: route groups, auth model, protocol versions to keep, WebRTC choice (webrtc-rs vs keeping TS), port order.
2. Port the team-protocol codec for ALL versions v1..v10 with byte-identical encode/decode conformance fixtures recorded from the TS codec (packages/contracts team-protocol), including version negotiation and rejects.
3. Port the auth/authorization layer for Team API routes (token checks, member roles, audit) as a library with conformance tests, plus 1 simple read-only route group end to end in an axum test server.
No wiring to shared files; list call sites for p4-core. Never contact real servers; local tests only.
