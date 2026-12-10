//! The remote branches of the scoped channels (`remoteServers.supportsCapability` and `remoteServers.request` of the
//! TypeScript handlers): another server answers through the shell's server client (`services.servers()`).
use crate::Connectors;
use crate::effects::Decoder;
use crate::error::ConnError;
use serde_json::{Map, Value};

/// `remoteServers.supportsCapability(serverId, capability)`.
pub async fn supports(connectors: &Connectors, server_id: &str, capability: &'static str) -> bool {
    connectors.effects().remote_supports(server_id.to_owned(), capability).await
}

/// `runCauseEffect(remoteServers.request(serverId, path, decode, { method: "POST", body }))`.
pub async fn request(connectors: &Connectors, server_id: &str, path: &'static str, body: Value, decode: Decoder) -> Result<Value, ConnError> {
    connectors.effects().remote_post(server_id.to_owned(), path, body, decode).await
}

/// The `post` helper of the connector handlers: the server must have `capability`, else
/// `error.team.connectorsUnsupported`.
pub async fn post(connectors: &Connectors, server_id: &str, capability: &'static str, path: &'static str, body: Value, decode: Decoder) -> Result<Value, ConnError> {
    if !supports(connectors, server_id, capability).await {
        return Err(ConnError::text("error.team.connectorsUnsupported"));
    }
    request(connectors, server_id, path, body, decode).await
}

/// `decodeRecord(value, label)`.
pub fn record<'a>(value: &'a Value, label: &str) -> Result<&'a Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("Invalid {label}."))
}

/// `requiredString(record, field)`.
pub fn required_string(record: &Map<String, Value>, field: &str) -> Result<Value, String> {
    record.get(field).filter(|value| value.is_string()).cloned().ok_or_else(|| format!("Invalid {field}."))
}

/// `requiredNumber(record, field)`.
pub fn required_number(record: &Map<String, Value>, field: &str) -> Result<Value, String> {
    record.get(field).filter(|value| value.is_number()).cloned().ok_or_else(|| format!("Invalid {field}."))
}

/// `requiredBoolean(record, field)`.
pub fn required_boolean(record: &Map<String, Value>, field: &str) -> Result<Value, String> {
    record.get(field).filter(|value| value.is_boolean()).cloned().ok_or_else(|| format!("Invalid {field}."))
}

/// `nullableString(record, field)`.
pub fn nullable_string(record: &Map<String, Value>, field: &str) -> Result<Value, String> {
    record.get(field).filter(|value| value.is_null() || value.is_string()).cloned().ok_or_else(|| format!("Invalid {field}."))
}

/// `value === null || isString(value)` of a field that may be missing (a missing field is `undefined`, not null).
pub fn is_nullable_string(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null | Value::String(_)))
}
