//! The remote branches of the `password-managers:host-*` channels (src/main/ipc/password-managers-handlers.ts) and the
//! host decoders of `@codebot/contracts/ipc` (`ipc-password-managers.ts`).
use super::{MANAGER_IDS, decode_manager};
use crate::Connectors;
use crate::error::ConnError;
use serde_json::{Value, json};
use std::sync::Arc;

pub const CAPABILITY: &str = "password-managers-v1";
pub const LIST_ROUTE: &str = "/v1/admin/password-managers/list";
pub const CONNECT_ROUTE: &str = "/v1/admin/password-managers/connect";
pub const CANCEL_ROUTE: &str = "/v1/admin/password-managers/cancel";
pub const DISCONNECT_ROUTE: &str = "/v1/admin/password-managers/disconnect";

const STATES: [&str; 4] = ["disconnected", "signing-in", "connected", "failed"];
const STEPS: [&str; 3] = ["browser", "extra-password", "setup"];
const METHODS: [&str; 2] = ["browser", "key"];
const ERROR_CODES: [&str; 3] = ["plan", "expired", "extra-password"];
const INVALID_STATUS: &str = "Invalid password manager status.";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

fn nullable_string(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null | Value::String(_)))
}

/// `value === null || (Number.isSafeInteger(value) && value >= 0)`.
fn nullable_count(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Null) => true,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|count| count.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&count)),
        _ => false,
    }
}

fn known(choices: &[&str], value: Option<&Value>) -> Value {
    match value.and_then(Value::as_str) {
        Some(text) if choices.contains(&text) => json!(text),
        _ => Value::Null,
    }
}

/// `decodePasswordManagerStatus(value)`: `None` for a manager that this app does not know.
pub fn decode_status(value: &Value) -> Result<Option<Value>, String> {
    let invalid = || INVALID_STATUS.to_owned();
    let status = value.as_object().ok_or_else(invalid)?;
    let field = |name: &str| status.get(name);
    let names = field("vaultNames").and_then(Value::as_array).filter(|names| names.iter().all(Value::is_string));
    let valid = field("manager").is_some_and(Value::is_string)
        && field("state").is_some_and(Value::is_string)
        && nullable_string(field("step"))
        && field("methods").is_some_and(Value::is_array)
        && nullable_string(field("signInUrl"))
        && names.is_some()
        && nullable_count(field("loginCount"))
        && nullable_count(field("expiresAt"))
        && nullable_string(field("error"))
        && nullable_string(field("errorCode"));
    if !valid {
        return Err(invalid());
    }
    let manager = field("manager").and_then(Value::as_str).unwrap_or_default();
    if !MANAGER_IDS.contains(&manager) {
        return Ok(None);
    }
    let state = match known(&STATES, field("state")) {
        Value::Null => json!("disconnected"),
        state => state,
    };
    let signing_in = state == "signing-in";
    let methods: Vec<Value> = field("methods").and_then(Value::as_array).into_iter().flatten().map(|method| known(&METHODS, Some(method))).filter(|method| !method.is_null()).collect();
    Ok(Some(json!({
        "manager": manager,
        "state": state,
        "step": if signing_in { known(&STEPS, field("step")) } else { Value::Null },
        "methods": methods,
        "signInUrl": if signing_in { field("signInUrl").cloned().unwrap_or(Value::Null) } else { Value::Null },
        "vaultNames": names.cloned().unwrap_or_default(),
        "loginCount": field("loginCount").cloned().unwrap_or(Value::Null),
        "expiresAt": field("expiresAt").cloned().unwrap_or(Value::Null),
        "error": field("error").cloned().unwrap_or(Value::Null),
        "errorCode": known(&ERROR_CODES, field("errorCode")),
    })))
}

/// `decodeHostPasswordManagerList(value)`.
pub fn decode_host_list(value: &Value) -> Result<Value, String> {
    let invalid = || "Invalid password manager list.".to_owned();
    let list = value.as_object().ok_or_else(invalid)?.get("managers").and_then(Value::as_array).ok_or_else(invalid)?;
    let mut statuses = Vec::new();
    for status in list {
        if let Some(status) = decode_status(status)? {
            statuses.push(status);
        }
    }
    Ok(Value::Array(statuses))
}

/// `decodeHostPasswordManagerStatus(value)`.
pub fn decode_host_status(value: &Value) -> Result<Value, String> {
    decode_status(value)?.ok_or_else(|| INVALID_STATUS.to_owned())
}

pub async fn list(connectors: &Connectors, server: &str) -> Result<Value, ConnError> {
    crate::remote::post(connectors, server, CAPABILITY, LIST_ROUTE, json!({}), decode_host_list).await
}

pub async fn post_status(connectors: &Connectors, server: &str, path: &'static str, body: Value) -> Result<Value, ConnError> {
    crate::remote::post(connectors, server, CAPABILITY, path, body, decode_host_status).await
}

/// `hostOpenSignIn` remote: the sign-in page of the server's own status of this manager.
pub async fn open_sign_in(connectors: Arc<Connectors>, server: String, payload: Value) -> Result<Value, ConnError> {
    let manager = decode_manager(&payload)?;
    let managers = list(&connectors, &server).await?;
    let status = managers.as_array().into_iter().flatten().find(|status| status["manager"] == manager.as_str());
    let Some(page) = status.and_then(|status| connectors.password_managers().sign_in_page_of(&manager, status)) else {
        return Err(ConnError::text("error.connector.passwordManagerNoSignIn"));
    };
    connectors.effects().open_link(page).await?;
    Ok(Value::Null)
}
