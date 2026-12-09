//! Slack (`src/backend/messaging/slack/`).
pub mod adapter;
pub mod events;
pub mod render;
pub mod socket_mode;
pub mod transport;
pub mod web_api;

use crate::ingress::Ingress;
use crate::types::{
    AdapterError, ConnectionIdentity, DriverOptions, MessagingAdapter, MessagingDriver,
    MessagingTransport, Platform,
};
use std::collections::HashMap;
use std::sync::Arc;

/// `slackDriver`: the only credential is `botToken`. The transport needs an ingress (the relay, or the Socket Mode client).
pub struct SlackDriver {
    origin: Option<String>,
    ingress: Option<Arc<dyn Ingress>>,
}

impl SlackDriver {
    pub fn new(origin: Option<String>, ingress: Option<Arc<dyn Ingress>>) -> Self {
        Self { origin, ingress }
    }
}

impl MessagingDriver for SlackDriver {
    fn platform(&self) -> Platform {
        Platform::Slack
    }

    fn required_credential(&self) -> &'static str {
        "botToken"
    }

    fn create_adapter(
        &self,
        credentials: &HashMap<String, String>,
        options: DriverOptions,
    ) -> Result<Arc<dyn MessagingAdapter>, AdapterError> {
        let token = credentials.get("botToken").map_or("", String::as_str);
        let api = web_api::SlackWebApi::new(token, self.origin.as_deref(), options.rate_limited);
        Ok(Arc::new(adapter::SlackAdapter::new(api)))
    }

    fn create_transport(
        &self,
        _credentials: &HashMap<String, String>,
        identity: &ConnectionIdentity,
    ) -> Result<Arc<dyn MessagingTransport>, AdapterError> {
        let ingress = self
            .ingress
            .clone()
            .ok_or_else(|| AdapterError::other("Slack is not supported on this computer."))?;
        Ok(Arc::new(transport::SlackEventsTransport::new(
            identity.clone(),
            ingress,
        )))
    }
}
