//! The remote branches of the `vault:host-*` channels (src/main/ipc/vault-handlers.ts: `post`, `hostState`,
//! `remoteReveal`, `remoteImportCsv`, `hostCodes`) and the host decoders of `@codebot/contracts/ipc` (`ipc-vault.ts`).
use super::csv::parse_login_csv;
use super::inputs::{SaveInput, SaveItem, SecretField, SecretRequest, VAULT_AGENT_SCOPE_LIMIT};
use super::totp::two_step_key_secret;
use crate::Connectors;
use crate::effects::Decoder;
use crate::error::ConnError;
use crate::remote::{nullable_string, record, required_boolean, required_number, required_string, request, supports};
use codebot_runtime::redaction::{register_secret_value, register_secret_values};
use serde_json::{Map, Value, json};

pub const VAULT_CAPABILITY: &str = "vault-v1";
pub const VAULT_V2_CAPABILITY: &str = "vault-v2";
pub const VAULT_V3_CAPABILITY: &str = "vault-v3";
pub const VAULT_V4_CAPABILITY: &str = "vault-v4";
pub const VAULT_IMPORT_CAPABILITY: &str = "vault-import-v1";
pub const VAULT_IMPORT_ROUTE: &str = "/v1/admin/vault/import";
pub const VAULT_IMPORT_CSV_LIMIT: usize = 256 * 1024;
pub const VAULT_V3_CODES_ROUTE: &str = "/v1/admin/vault/v3/codes";

/// `VAULT_ROUTES`, `VAULT_V2_ROUTES`, `VAULT_V3_ROUTES`, `VAULT_V4_ROUTES` (`team-protocol/vault-v*.ts`).
pub struct Routes {
    pub list: &'static str,
    pub save: &'static str,
    pub delete: &'static str,
    pub reveal: &'static str,
    pub reset: &'static str,
}

macro_rules! routes {
    ($base:literal) => {
        Routes {
            list: concat!($base, "/list"),
            save: concat!($base, "/save"),
            delete: concat!($base, "/delete"),
            reveal: concat!($base, "/reveal"),
            reset: concat!($base, "/reset"),
        }
    };
}

pub const V1_ROUTES: Routes = routes!("/v1/admin/vault");
pub const V2_ROUTES: Routes = routes!("/v1/admin/vault/v2");
pub const V3_ROUTES: Routes = routes!("/v1/admin/vault/v3");
pub const V4_ROUTES: Routes = routes!("/v1/admin/vault/v4");

const STATUSES: [&str; 3] = ["ready", "unavailable", "unreadable"];
const SECRET_KEYS: [&str; 5] = ["password", "number", "securityCode", "key", "twoStepKey"];
const CARD_BRANDS: [&str; 4] = ["visa", "mastercard", "amex", "discover"];
const INVALID: &str = "Invalid Vault response.";

fn invalid() -> String {
    INVALID.to_owned()
}

fn added_by(item: &Map<String, Value>, out: &mut Map<String, Value>) -> Result<(), String> {
    match item.get("addedBy") {
        None => Ok(()),
        Some(Value::String(name)) => {
            out.insert("addedBy".into(), json!(name));
            Ok(())
        }
        Some(_) => Err(invalid()),
    }
}

fn item_fields(item: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    if SECRET_KEYS.iter().any(|key| item.contains_key(*key)) {
        return Err(invalid());
    }
    let id = required_string(item, "id")?;
    let mut out = Map::new();
    out.insert("id".into(), id);
    added_by(item, &mut out)?;
    let copy = |out: &mut Map<String, Value>, field: &str, read: fn(&Map<String, Value>, &str) -> Result<Value, String>| {
        read(item, field).map(|value| {
            out.insert(field.to_owned(), value);
        })
    };
    match item.get("kind").and_then(Value::as_str) {
        Some("login") => {
            out.insert("kind".into(), json!("login"));
            for field in ["website", "username", "notes"] {
                copy(&mut out, field, required_string)?;
            }
            copy(&mut out, "hasPassword", required_boolean)?;
            let two_step = if item.get("hasTwoStep").is_none() { json!(false) } else { required_boolean(item, "hasTwoStep")? };
            out.insert("hasTwoStep".into(), two_step);
        }
        Some("card") => {
            let brand = item.get("brand").ok_or_else(invalid)?;
            if !brand.is_null() && !brand.as_str().is_some_and(|brand| CARD_BRANDS.contains(&brand)) {
                return Err(invalid());
            }
            let last4 = required_string(item, "last4")?;
            if !last4.as_str().is_some_and(|text| text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit())) {
                return Err(invalid());
            }
            let sites = item.get("fillSites").and_then(Value::as_array).filter(|sites| sites.iter().all(Value::is_string)).ok_or_else(invalid)?;
            out.insert("kind".into(), json!("card"));
            copy(&mut out, "label", required_string)?;
            copy(&mut out, "nameOnCard", required_string)?;
            out.insert("brand".into(), brand.clone());
            out.insert("last4".into(), last4);
            copy(&mut out, "expMonth", required_number)?;
            copy(&mut out, "expYear", required_number)?;
            copy(&mut out, "billingContactId", nullable_string)?;
            out.insert("fillSites".into(), Value::Array(sites.clone()));
        }
        Some("contact") => {
            out.insert("kind".into(), json!("contact"));
            for field in ["label", "fullName", "address", "address2", "city", "region", "postalCode", "country", "phone", "email"] {
                copy(&mut out, field, required_string)?;
            }
        }
        Some("apiKey") => {
            out.insert("kind".into(), json!("apiKey"));
            copy(&mut out, "name", required_string)?;
            copy(&mut out, "notes", required_string)?;
            copy(&mut out, "hasKey", required_boolean)?;
        }
        _ => return Err(invalid()),
    }
    Ok(out)
}

fn host_item(item: &Map<String, Value>) -> Result<Value, String> {
    let mut out = item_fields(item)?;
    if let Some(agents) = item.get("agents") {
        let list = agents.as_array().filter(|list| list.len() <= VAULT_AGENT_SCOPE_LIMIT && list.iter().all(Value::is_string)).ok_or_else(invalid)?;
        out.insert("agents".into(), Value::Array(list.clone()));
    }
    Ok(Value::Object(out))
}

fn host_state(value: &Value, agent_scope: bool) -> Result<Value, String> {
    let state = record(value, "Vault response")?;
    let status = state.get("status").filter(|status| status.as_str().is_some_and(|status| STATUSES.contains(&status))).ok_or_else(invalid)?;
    let items = state.get("items").and_then(Value::as_array).ok_or_else(|| "Invalid Vault item.".to_owned())?;
    let items = items.iter().map(|item| host_item(record(item, "Vault item")?)).collect::<Result<Vec<_>, _>>()?;
    let mut out = Map::new();
    out.insert("status".into(), status.clone());
    out.insert("items".into(), Value::Array(items));
    if agent_scope {
        out.insert("agentScope".into(), json!(true));
    }
    Ok(Value::Object(out))
}

/// `decodeHostVaultState(value)`.
pub fn decode_host_state(value: &Value) -> Result<Value, String> {
    host_state(value, false)
}

/// `decodeHostVaultState(value, true)`: a `vault-v4` server scopes its items to agents.
pub fn decode_host_state_scoped(value: &Value) -> Result<Value, String> {
    host_state(value, true)
}

/// `decodeHostVaultImport(value)`.
pub fn decode_host_import(value: &Value) -> Result<Value, String> {
    let answer = record(value, "Vault import response")?;
    Ok(json!({ "imported": required_number(answer, "imported")?, "skipped": required_number(answer, "skipped")? }))
}

fn host_code(item: &Map<String, Value>) -> Result<Value, String> {
    let code = required_string(item, "code")?;
    if !code.as_str().is_some_and(|code| (6..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit())) {
        return Err(invalid());
    }
    Ok(json!({
        "id": required_string(item, "id")?,
        "code": code,
        "period": required_number(item, "period")?,
        "remainingMs": required_number(item, "remainingMs")?,
    }))
}

/// `decodeHostVaultCodes(value)`.
pub fn decode_host_codes(value: &Value) -> Result<Value, String> {
    let answer = record(value, "Vault response")?;
    let codes = answer.get("codes").and_then(Value::as_array).ok_or_else(|| "Invalid Vault code.".to_owned())?;
    let codes = codes.iter().map(|item| host_code(record(item, "Vault code")?)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "codes": codes }))
}

/// `decodeHostVaultSecret(value)`.
pub fn decode_host_secret(value: &Value) -> Result<Value, String> {
    required_string(record(value, "Vault response")?, "value")
}

/// The newest Vault routes that the server has (`post` of vault-handlers.ts), else `error.team.vaultUnsupported`.
async fn routes(connectors: &Connectors, server: &str) -> Result<(&'static Routes, bool), ConnError> {
    for (capability, routes) in [(VAULT_V4_CAPABILITY, &V4_ROUTES), (VAULT_V3_CAPABILITY, &V3_ROUTES), (VAULT_V2_CAPABILITY, &V2_ROUTES), (VAULT_CAPABILITY, &V1_ROUTES)] {
        if supports(connectors, server, capability).await {
            return Ok((routes, capability == VAULT_V4_CAPABILITY));
        }
    }
    Err(ConnError::text("error.team.vaultUnsupported"))
}

fn state_decoder(scoped: bool) -> Decoder {
    if scoped { decode_host_state_scoped } else { decode_host_state }
}

async fn post_state(connectors: &Connectors, server: &str, route: fn(&Routes) -> &'static str, body: Value) -> Result<Value, ConnError> {
    let (routes, scoped) = self::routes(connectors, server).await?;
    request(connectors, server, route(routes), body, state_decoder(scoped)).await
}

pub async fn list(connectors: &Connectors, server: &str) -> Result<Value, ConnError> {
    post_state(connectors, server, |routes| routes.list, json!({})).await
}

pub async fn save(connectors: &Connectors, server: &str, input: &SaveInput) -> Result<Value, ConnError> {
    match &input.item {
        SaveItem::Login { password, two_step_key, .. } => {
            if let Some(password) = password {
                register_secret_value(password, true);
            }
            if let Some(secret) = two_step_key.as_deref().filter(|key| !key.is_empty()).and_then(two_step_key_secret) {
                register_secret_value(&secret, false);
            }
        }
        SaveItem::Card { number: Some(number), .. } => register_secret_value(number, false),
        SaveItem::ApiKey { key: Some(key), .. } => register_secret_value(key, true),
        _ => {}
    }
    post_state(connectors, server, |routes| routes.save, input.to_value()).await
}

pub async fn delete(connectors: &Connectors, server: &str, id: &str) -> Result<Value, ConnError> {
    post_state(connectors, server, |routes| routes.delete, json!({ "id": id })).await
}

pub async fn reset(connectors: &Connectors, server: &str) -> Result<Value, ConnError> {
    post_state(connectors, server, |routes| routes.reset, json!({})).await
}

/// `remoteReveal`: the secret of another server, given to the redaction (all but the security code).
pub async fn reveal(connectors: &Connectors, server: &str, secret: &SecretRequest) -> Result<String, ConnError> {
    let (routes, _) = self::routes(connectors, server).await?;
    let answer = request(connectors, server, routes.reveal, secret.to_value(), decode_host_secret).await?;
    let value = answer.as_str().unwrap_or_default().to_owned();
    if secret.field != SecretField::SecurityCode {
        register_secret_value(&value, matches!(secret.field, SecretField::Password | SecretField::Key));
    }
    Ok(value)
}

/// `hostCodes` remote: a server without `vault-v3` has no codes.
pub async fn codes(connectors: &Connectors, server: &str) -> Result<Value, ConnError> {
    if !supports(connectors, server, VAULT_V3_CAPABILITY).await {
        return Ok(json!({ "codes": [] }));
    }
    request(connectors, server, VAULT_V3_CODES_ROUTE, json!({}), decode_host_codes).await
}

/// `remoteImportCsv` without the file choice: the CSV goes to the server and the new state is read.
pub async fn import_csv(connectors: &Connectors, server: &str, csv: String) -> Result<Value, ConnError> {
    if codebot_services::js_len(&csv) > VAULT_IMPORT_CSV_LIMIT {
        return Err(ConnError::text("error.vault.csvTooLarge"));
    }
    let parsed = parse_login_csv(&csv)?;
    register_secret_values(parsed.logins.iter().map(|login| login.password.as_str()), true);
    let keys: Vec<String> =
        parsed.logins.iter().flat_map(|login| [login.two_step_key.clone(), two_step_key_secret(&login.two_step_key).unwrap_or_default()]).collect();
    register_secret_values(keys.iter().map(String::as_str), false);
    let counts = request(connectors, server, VAULT_IMPORT_ROUTE, json!({ "csv": csv }), decode_host_import).await?;
    let state = list(connectors, server).await?;
    Ok(json!({ "imported": counts["imported"], "skipped": counts["skipped"], "state": state }))
}
