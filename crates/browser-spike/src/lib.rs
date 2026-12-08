//! WP5 browser spike: downloaded Chrome for Testing + CDP from Rust.
//! Measurement code only, not production code.
#![allow(clippy::too_many_arguments)]

pub mod cdp;
pub mod download;
pub mod launch;
pub mod ops;
pub mod proxy;
pub mod snapshot;

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(msg.into().into())
}
