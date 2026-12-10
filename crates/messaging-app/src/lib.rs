//! Messaging for the app without a TypeScript main process (the Tauri shell): the TypeScript `MessagingService`
//! (src/backend/messaging/messaging-service.ts) and the `messaging` channels of src/main/ipc/messaging-handlers.ts, over
//! the Rust service loop, direct mode and relay of `codebot-messaging` and the WhatsApp connector of
//! `codebot-whatsapp`.
pub mod credentials;
pub mod error;
pub mod grant;
pub mod queue_key;
pub mod texts;

/// The renderer channels this crate answers (filled as their handlers are registered).
pub const RENDERER_METHODS: &[&str] = &[];
