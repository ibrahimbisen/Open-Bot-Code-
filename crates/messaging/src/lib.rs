//! Messaging connectors (Slack, Discord, Telegram) for CodeBot, ported from `src/backend/messaging/`, and the
//! messaging service loop (`service`). WhatsApp is ported in its own crate (`codebot-whatsapp`, decision D4: rewrite);
//! its driver registers itself with [`service::drivers::DriverRegistry`] (`MessagingHost::register_driver`).
pub mod backoff;
pub mod chunks;
#[cfg(feature = "db")]
pub mod db_store;
pub mod direct;
pub mod discord;
pub mod dispatch;
pub mod history;
pub mod host;
pub mod http;
pub mod ingress;
pub mod js;
pub mod mentions;
pub mod relay;
pub mod rx;
pub mod service;
pub mod slack;
pub mod store;
pub mod telegram;
pub mod types;
pub mod ws;
