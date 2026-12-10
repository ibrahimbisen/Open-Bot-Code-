//! The Team host of the app (`src/main/host-service.ts`) and the host events (`src/main/host-events-service.ts`), with
//! their app channels (`host:*`, `events:*`). Status: `docs/rust-migration/status/srv2.md` (owner: SRV2).
pub mod error;
pub mod events;
pub mod ports;
pub mod preference;
pub mod remote_control;
pub mod status;
pub mod texts;
pub mod service;
pub mod rpc;
pub mod chat;
pub mod app;
pub mod api_server;
