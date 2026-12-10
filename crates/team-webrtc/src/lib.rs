//! The team WebRTC transport of the app (`src/main/team-webrtc-*.ts`), behind `CODEBOT_RUST_TEAM_WEBRTC` (off).
//! Plan and status: `docs/rust-migration/status/team-rtc.md`.
pub mod bridge;
pub mod caps;
pub mod codec;
pub mod error;
pub mod files;
pub mod hooks;
pub mod host_gateway;
pub mod host_peer;
pub mod js;
pub mod messages;
pub mod page;
pub mod texts;

/// `CODEBOT_RUST_TEAM_WEBRTC=1`: the Rust app uses this transport (off by default).
pub fn enabled() -> bool {
    std::env::var("CODEBOT_RUST_TEAM_WEBRTC").is_ok_and(|value| value == "1")
}
