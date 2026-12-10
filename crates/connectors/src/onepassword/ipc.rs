use super::MAX_TOKEN_LENGTH;
use crate::Connectors;
use crate::error::ConnError;
use crate::ipc::{on, on_scoped, string_payload};
use codebot_bridge::server::Registry;
use serde_json::Value;
use std::sync::Arc;

const IDENTIFIER_LIMIT: usize = 128;

pub fn decode_connect_input(value: &Value) -> Result<Option<String>, ConnError> {
    let Some(input) = value.as_object() else {
        return Err(ConnError::new("Invalid 1Password connect input."));
    };
    match input.get("accountId") {
        Some(Value::Null) => Ok(None),
        other => string_payload(other.unwrap_or(&Value::Null), "accountId", IDENTIFIER_LIMIT).map(Some),
    }
}

pub fn decode_host_connect_input(value: &Value) -> Result<String, ConnError> {
    let Some(input) = value.as_object() else {
        return Err(ConnError::new("Invalid 1Password connect input."));
    };
    let token = string_payload(input.get("token").unwrap_or(&Value::Null), "token", MAX_TOKEN_LENGTH)?;
    crate::redact::register_secret(codebot_catalog::skills::js_trim(&token));
    Ok(token)
}

async fn open_app(connectors: Arc<Connectors>) -> Result<Value, ConnError> {
    let effects = connectors.effects();
    let open = move |url: String| effects.open_link(url);
    connectors.onepassword().open_app(&open).await?;
    Ok(Value::Null)
}

pub fn register(registry: &mut Registry, connectors: &Arc<Connectors>) {
    on(registry, connectors, "onepassword-connector:status", |connectors, _| async move { Ok(connectors.onepassword().status()) });
    on(registry, connectors, "onepassword-connector:check-setup", |connectors, _| async move { Ok(connectors.onepassword().check_setup().await) });
    on(registry, connectors, "onepassword-connector:install-cli", |connectors, _| async move { Ok(connectors.onepassword().install_cli().await) });
    on(registry, connectors, "onepassword-connector:open-app", |connectors, _| open_app(connectors));
    on(registry, connectors, "onepassword-connector:connect", |connectors, payload| async move {
        let account = decode_connect_input(&payload)?;
        Ok(connectors.onepassword().connect(account).await)
    });
    on(registry, connectors, "onepassword-connector:connect-with-token", |connectors, payload| async move {
        let token = string_payload(&payload, "token", MAX_TOKEN_LENGTH)?;
        Ok(connectors.onepassword().connect_with_token(&token).await)
    });
    on(registry, connectors, "onepassword-connector:cancel", |connectors, _| async move { Ok(connectors.onepassword().cancel()) });
    on(registry, connectors, "onepassword-connector:disconnect", |connectors, _| async move { connectors.onepassword().disconnect().await });
    on_scoped(registry, connectors, "onepassword-connector:host-status", |connectors, _| async move { Ok(connectors.onepassword().status()) });
    on_scoped(registry, connectors, "onepassword-connector:host-connect-with-token", |connectors, payload| async move {
        let token = decode_host_connect_input(&payload)?;
        Ok(connectors.onepassword().connect_with_token(&token).await)
    });
    on_scoped(registry, connectors, "onepassword-connector:host-disconnect", |connectors, _| async move { connectors.onepassword().disconnect().await });
}
