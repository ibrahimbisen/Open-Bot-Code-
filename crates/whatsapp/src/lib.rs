//! WhatsApp connector in Rust: the multi-device client protocol (a port of the MIT Baileys fork in
//! `packages/whatsapp/vendor/baileys`), CodeBot's clean-room Signal code, the encrypted device store, and the
//! messaging adapter and transport. Off by default: the app uses it only with `CODEBOT_RUST_WHATSAPP=1`.
pub mod app;
pub mod binary;
pub mod client;
pub mod compose;
pub mod creds;
pub mod crypto;
pub mod host;
pub mod media;
pub mod message;
pub mod noise;
pub mod pairing;
pub mod payload;
pub mod repository;
pub mod session;
pub mod signal;
pub mod socket;
pub mod store;
pub mod ws;

/// The WhatsApp protobuf types (`proto/WAProto.proto` of Baileys, MIT), generated at build time.
#[allow(clippy::all, clippy::pedantic, missing_docs, non_camel_case_types)]
pub mod proto {
    include!(concat!(env!("OUT_DIR"), "/proto.rs"));
}
