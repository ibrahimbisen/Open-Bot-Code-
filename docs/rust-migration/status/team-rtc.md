# TEAM-RTC: the team WebRTC transport in Rust

Owner: TEAM-RTC. Flag: `CODEBOT_RUST_TEAM_WEBRTC` (off). Crate: `crates/team-webrtc` (lib `codebot_team_webrtc`).
Requests to other streams: `status/integration-health.md`, heading "TEAM-RTC".

## The spec (Electron)

| Part | Electron | Lines | Rust |
| --- | --- | --- | --- |
| Bridge, main side (hidden page, commands, events, liveness) | `src/main/team-webrtc-bridge.ts` | 505 | `bridge.rs`, `messages.rs` |
| Hidden page (RTCPeerConnection, Signal socket, ICE, private network) | `src/renderer/src/features/team/team-webrtc.ts`, `team-webrtc-private-network.ts`, `team-webrtc.html` | 1.2k | unchanged TS in a hidden Tauri web view; native peer (webrtc-rs) behind a cargo feature for the headless server |
| Preload (hands the page its `MessagePort`) | `src/preload/team-webrtc.ts` | 7 | `crates/tauri-shell/web/src/team-webrtc-port.ts` (in-page `MessageChannel` + Tauri channel) |
| Host gateway (Signal socket of the host, home moves, recovery) | `team-webrtc-host-gateway.ts` | 566 | `host_gateway.rs` |
| Host peer (end-to-end auth, RPC to the local Team API, events, desktop streams) | `team-webrtc-host-peer.ts` | 1.4k | `host_peer.rs` |
| File transfer (both sides) | `team-webrtc-file-transfer.ts` | 934 | `files.rs` |
| Client transport (join a server over WebRTC) | `team-webrtc-client-transport.ts` | 1.6k | `client.rs` |
| Frames, auth transcript, adapters | `packages/contracts/src/team-protocol/*` | | `codebot_team` (TEAM-PROTO, done) |

## Design

- Decision kept (team-plan.md section 6): the page owns each `RTCPeerConnection` (phase A); webrtc-rs only for the
  headless local server (phase B, cargo feature).
- The page code `team-webrtc.ts` stays byte-identical. Only the 7-line preload changes: in Tauri a small page script
  makes a `MessageChannel`, posts one port to `window` (as the preload does) after `team-webrtc.ts` registered its
  listener, and bridges the other port to Rust.
- Page <-> Rust (replaces Electron's `MessagePort` and the IPC channel `codebot-team-webrtc-port`):
  - Rust -> page: a Tauri `Channel` that the page opens with the command `team_webrtc_port`; each message is raw bytes.
  - Page -> Rust: the command `team_webrtc_post` with a raw body.
  - One frame format both ways (`page.rs`): `CBW1`, u32 LE header length, header JSON, then the binary `data` when the
    message carries an `ArrayBuffer` (header key `"$binary": true`). Text `data` stays in the header.
  - Page -> Rust frames carry a sequence number (separate `invoke` calls may arrive out of order; a `MessagePort` is
    ordered). Rust delivers them in sequence order.
  - Both commands accept only the hidden web view's label (`team-webrtc`); `ipc_invoke` refuses that label (sender
    validation, as Electron's IPC checks). The page's window has a capability with no permissions, no navigation and no
    new windows.
- The main side is in Rust and does not know Tauri: a trait `PageHost` opens the page and gives a `PagePort`. The
  shell implements it (hidden web view); tests implement it with a fake page; the native peer implements it for the
  headless server. So the bridge, gateway, peers and file transfer are the same code on every path.
- `crates/team-webrtc` depends on `codebot-team` only (no cycle with `host` and `servers`). Port traits mirror the TS
  options (`TeamWebRtcHostGatewayOptions`, `TeamWebRtcHostPeerOptions`, `TeamWebRtcClientTransportOptions`); the
  adapters are at the wiring (SRV2's host, SRV1's servers).
- Framing and private-network rules are identical: frames from `codebot_team::framing`; the private-network filter
  stays in the page (TS); `private_network.rs` is its port for the native peer, tested against the TS function.

## Order

1. Plan (this file). Done.
2. Bridge (main side), page frame format, file transfer, host peer, host gateway; the shell page host
   (`crates/tauri-shell/src/team_webrtc.rs`, hook lines from CORE3-INT) and SRV2's host hooks. The host peer needs file
   transfer (`bodyTransferId` uploads, `sendStream` file answers), so file transfer is in this block.
3. Client transport (join a server over WebRTC); SRV1 plugs it into `client.rs`, `events.rs`, `manager.rs`.
4. File transfer details on the client side (progress, watches).
5. Native peer (webrtc-rs) for the headless local server, cargo feature, loopback test against a local fake Signal.

## Tests (plan)

- TS recordings replayed in Rust: recorders under `crates/team-webrtc/tests/ts/` drive the real TS classes with a fake
  bridge (EventEmitter), a fake account, a seeded team file and a local fake Team API; Rust replays the same inputs
  and compares outputs (frames, HTTP requests and headers, error texts, events). Only the host nonce, session tokens
  and UUIDs are placeholders.
- Bridge message decoding against zod `bridgeMessageSchema` (recorded: accepted messages give the same event, a bad
  field drops the message).
- Timeouts with paused tokio time. JS length rules (UTF-16 units) with a non-BMP case.
- One loopback test of the Rust host peer against SRV2's real `LoopbackTeamApi` (remote session bearer,
  `X-CodeBot-WebRTC-Session`, `/v1/events` with `codebot-token.<token>`).
- Loopback only, a local fake Signal; data folders under `$OBC/data/team-rtc/`. No real Signal, TURN or account.

## Not in scope here (list, not done)

- Browser egress host and client (`browser-egress-host.ts`, `browser-egress-client.ts`): they use the bridge's egress
  commands; the Rust mux exists (`codebot_team::egress_link`).
- Server safe mode gateway (`server-safe-mode.ts`).

## Status

Done: plan.
Not verified: a hidden WKWebView runs WebRTC like Chromium (timers while hidden, mDNS candidates,
`sctp.maxMessageSize`, `getStats`, `onicecandidateerror`); WebKitGTK WebRTC on Linux is probably off by default.
Next: crate skeleton (page frame format, bridge messages, bridge).
