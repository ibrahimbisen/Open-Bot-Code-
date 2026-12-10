//! `MessagingDirectPort` of the TypeScript service (src/backend/messaging/messaging-service.ts): direct mode, the
//! user's own bots. In the Electron app it is the Rust core over the bridge (src/main/rust-bridge/messaging-direct.ts:
//! `messaging:direct.probe`, `.save`, `.forget`); here it is the core's messaging host in this process.
use async_trait::async_trait;
use codebot_messaging::direct::{DirectError, DirectProbe, DirectTokens};
use codebot_messaging::host::MessagingHost;
use codebot_messaging::types::Platform;
use std::sync::Arc;

#[async_trait]
pub(crate) trait DirectPort: Send + Sync {
    /// `probe`: what the platform says about the tokens.
    async fn probe(&self, platform: Platform, tokens: &DirectTokens, place: Option<&str>)
    -> Result<DirectProbe, DirectError>;
    /// `save`: the tokens go to the system key store.
    async fn save(&self, connection_id: &str, platform: Platform, tokens: &DirectTokens) -> Result<(), DirectError>;
    /// `forget`: the connection closes and its tokens leave the key store. True when a token was deleted.
    async fn forget(&self, connection_id: &str) -> Result<bool, DirectError>;
}

/// The direct mode of the core's messaging host.
pub(crate) struct HostDirect(pub(crate) Arc<MessagingHost>);

#[async_trait]
impl DirectPort for HostDirect {
    async fn probe(
        &self,
        platform: Platform,
        tokens: &DirectTokens,
        place: Option<&str>,
    ) -> Result<DirectProbe, DirectError> {
        // `...(place ? { place } : {})` of the bridge: an empty place is no place.
        self.0.probe_direct(platform, tokens, place.filter(|place| !place.is_empty())).await
    }

    async fn save(&self, connection_id: &str, platform: Platform, tokens: &DirectTokens) -> Result<(), DirectError> {
        self.0.save_direct(connection_id, platform, tokens).await
    }

    async fn forget(&self, connection_id: &str) -> Result<bool, DirectError> {
        self.0.forget_direct(connection_id).await
    }
}
