//! The branches of another server of the `providerAdmin` channels (`remote` in provider-admin-handlers.ts).
use crate::admin::ProviderAdmin;
use crate::failure::Result;
use crate::handlers::Input;
use codebot_app_services::ServiceError;
use serde_json::Value;
use std::sync::Arc;

/// A `providerAdmin` call for another server.
pub async fn provider_admin(admin: &Arc<ProviderAdmin>, channel: &str, input: Input, server: &str) -> Result<Value> {
    let _ = (admin, channel, input, server);
    Err(ServiceError::server_not_found().into())
}
