//! Discord (`src/backend/messaging/discord/`).
pub mod adapter;
pub mod api;
pub mod events;
pub mod gateway;
pub mod normalize;
pub mod rest;
pub mod transport;

use crate::ingress::Ingress;
use crate::types::{
    AdapterError, ConnectionIdentity, DriverOptions, MessagingAdapter, MessagingDriver,
    MessagingTransport, Platform,
};
use std::collections::HashMap;
use std::sync::Arc;

/// `discordDriver`: the credentials are `guildId`, `guildName` and `appId`. Both the adapter and the transport need an ingress.
pub struct DiscordDriver {
    ingress: Option<Arc<dyn Ingress>>,
}

impl DiscordDriver {
    pub fn new(ingress: Option<Arc<dyn Ingress>>) -> Self {
        Self { ingress }
    }

    fn require_ingress(&self) -> Result<Arc<dyn Ingress>, AdapterError> {
        self.ingress
            .clone()
            .ok_or_else(|| AdapterError::other("Discord is not supported on this computer."))
    }
}

impl MessagingDriver for DiscordDriver {
    fn platform(&self) -> Platform {
        Platform::Discord
    }

    fn required_credential(&self) -> &'static str {
        "guildId"
    }

    fn create_adapter(
        &self,
        credentials: &HashMap<String, String>,
        options: DriverOptions,
    ) -> Result<Arc<dyn MessagingAdapter>, AdapterError> {
        let ingress = self.require_ingress()?;
        let value = |key: &str| credentials.get(key).map_or("", String::as_str);
        Ok(Arc::new(adapter::DiscordAdapter::new(
            &ingress,
            value("guildId"),
            value("guildName"),
            value("appId"),
            options.rate_limited,
        )))
    }

    fn create_transport(
        &self,
        _credentials: &HashMap<String, String>,
        identity: &ConnectionIdentity,
    ) -> Result<Arc<dyn MessagingTransport>, AdapterError> {
        Ok(Arc::new(transport::DiscordTransport::new(
            self.require_ingress()?,
            &identity.workspace_id,
        )))
    }
}
