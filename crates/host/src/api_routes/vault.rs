//! `route-vault.ts` (`routeVault`, the four wire versions of `/v1/admin/vault`) and `route-vault-import.ts`
//! (`routeVaultImport`), over the app's Vault (`TeamApiVault = VaultService`).
use codebot_team::error::HttpError;
use codebot_team::host::{require_admin, string_field};
use serde_json::{Map, Value, json};
use std::sync::Arc;

use super::{RouteAnswer, RouteRequest, ServiceFailure, js_slice};
use crate::ports::BoxFuture;
use crate::texts::text;

/// `VAULT_CAPABILITY` .. `VAULT_V4_CAPABILITY`, `VAULT_IMPORT_CAPABILITY`: what `#servedCapabilities` lists with
/// `options.vault`. Not here: `browser-secret-vault-v1` and `vault-member-save-v1`, which TS also turns on with
/// `options.vault` but whose routes are in `route-agents.ts` (the agents group).
pub const CAPABILITIES: [&str; 5] = ["vault-v1", "vault-v2", "vault-v3", "vault-v4", "vault-import-v1"];
pub const IMPORT_CAPABILITY: &str = "vault-import-v1";
/// `VAULT_IMPORT_ROUTES.import`.
pub const IMPORT_ROUTE: &str = "/v1/admin/vault/import";
/// `VAULT_IMPORT_CSV_LIMIT`.
pub const IMPORT_CSV_LIMIT: usize = 256 * 1024;
/// `VAULT_WIRE_ITEM_LIMIT` (the same in every version).
const ITEM_LIMIT: usize = 5_000;
/// `VAULT_WIRE_NAME_LIMIT` (the same in every version).
const NAME_LIMIT: usize = 512;

/// The Vault of the app (`VaultService`), as JSON. The adapter decodes the inputs with the decoders of the service
/// (`decodeVaultSaveInput`, `decodeVaultSecretRequest`): a refused input is [`ServiceFailure::Input`].
pub trait TeamApiVault: Send + Sync {
    /// `vault.state()`: `{ status, items, ... }`.
    fn state(&self) -> Value;
    /// `vault.reload()`: the state.
    fn reload(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `vault.save(decodeVaultSaveInput(body))`: the state.
    fn save(&self, body: Value) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `vault.delete(id)`: the state.
    fn delete(&self, id: String) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `vault.reveal(decodeVaultSecretRequest(body))`: the secret.
    fn reveal(&self, body: Value) -> Result<String, ServiceFailure>;
    /// `vault.reset()`: the state.
    fn reset(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `vault.codes()`: `{ codes }`.
    fn codes(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `vault.importCsv(csv)`: `{ imported, skipped, ... }`.
    fn import_csv(&self, csv: String) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Version {
    V1 = 1,
    V2,
    V3,
    V4,
}

impl Version {
    fn base(self) -> &'static str {
        match self {
            Self::V1 => "/v1/admin/vault",
            Self::V2 => "/v1/admin/vault/v2",
            Self::V3 => "/v1/admin/vault/v3",
            Self::V4 => "/v1/admin/vault/v4",
        }
    }

    fn capability(self) -> &'static str {
        CAPABILITIES[self as usize - 1]
    }

    /// The route names of `VAULT_ROUTES` .. `VAULT_V4_ROUTES` (`codes` from v3).
    fn names(self) -> &'static [&'static str] {
        if self >= Self::V3 {
            &["list", "save", "delete", "reveal", "reset", "codes"]
        } else {
            &["list", "save", "delete", "reveal", "reset"]
        }
    }
}

/// `wireVersion(path)` and the route name.
fn wire_route(path: &str) -> Option<(Version, &str)> {
    [Version::V4, Version::V3, Version::V2, Version::V1].into_iter().find_map(|version| {
        let name = path.strip_prefix(version.base())?.strip_prefix('/')?;
        version.names().iter().find(|known| **known == name).map(|known| (version, *known))
    })
}

/// `wireItem(item, version)`.
fn wire_item(item: &Value, version: Version) -> Value {
    let Value::Object(item) = item else { return item.clone() };
    let mut named: Map<String, Value> = item.clone();
    if let Some(Value::String(added_by)) = item.get("addedBy") {
        named.insert("addedBy".into(), json!(js_slice(added_by, NAME_LIMIT)));
    }
    if version == Version::V4 {
        return Value::Object(named);
    }
    named.remove("agents");
    if named.get("kind").and_then(Value::as_str) != Some("login") || version == Version::V3 {
        return Value::Object(named);
    }
    named.remove("hasTwoStep");
    Value::Object(named)
}

/// `wireState(state, version)`: `{ status, items }`.
fn wire_state(state: &Value, version: Version) -> Value {
    let items: Vec<Value> = state
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|item| version > Version::V1 || item.get("kind").and_then(Value::as_str) != Some("apiKey"))
        .take(ITEM_LIMIT)
        .map(|item| wire_item(item, version))
        .collect();
    json!({ "status": state.get("status").cloned().unwrap_or(Value::Null), "items": items })
}

fn unsupported() -> HttpError {
    HttpError::new(400, text("error.team.vaultUnsupported"))
}

/// `routeVault(context, vault)`.
pub async fn route_vault(
    request: &RouteRequest<'_>,
    vault: Option<&Arc<dyn TeamApiVault>>,
) -> Result<Option<RouteAnswer>, HttpError> {
    if request.method != "POST" {
        return Ok(None);
    }
    let Some((version, name)) = wire_route(request.path) else { return Ok(None) };
    let Some(vault) = vault.filter(|_| request.has(version.capability())) else { return Err(unsupported()) };
    require_admin(request.member)?;
    let body = request.body()?;
    let answer = |state: Value| Some(RouteAnswer::Json(200, wire_state(&state, version)));
    let failed = ServiceFailure::into_http;
    match name {
        "save" => Ok(answer(vault.save(Value::Object(body)).await.map_err(failed)?)),
        "delete" => {
            let id = string_field(&body, "id", false, 64)?;
            let is_api_key = |item: &Value| {
                item.get("id").and_then(Value::as_str) == Some(id.as_str())
                    && item.get("kind").and_then(Value::as_str) == Some("apiKey")
            };
            let state = vault.state();
            if version == Version::V1
                && state.get("items").and_then(Value::as_array).is_some_and(|items| items.iter().any(is_api_key))
            {
                return Err(HttpError::new(400, text("error.vault.itemMissing")));
            }
            Ok(answer(vault.delete(id).await.map_err(failed)?))
        }
        "reveal" => {
            let value = vault.reveal(Value::Object(body)).map_err(failed)?;
            Ok(Some(RouteAnswer::Json(200, json!({ "value": value }))))
        }
        "reset" => {
            if vault.state().get("status").and_then(Value::as_str) != Some("unreadable") {
                return Err(HttpError::new(409, text("error.team.vaultResetReadable")));
            }
            Ok(answer(vault.reset().await.map_err(failed)?))
        }
        "codes" => Ok(Some(RouteAnswer::Json(200, vault.codes().await.map_err(failed)?))),
        _ => Ok(answer(vault.reload().await.map_err(failed)?)),
    }
}

/// `routeVaultImport(context, vault)`.
pub async fn route_vault_import(
    request: &RouteRequest<'_>,
    vault: Option<&Arc<dyn TeamApiVault>>,
) -> Result<Option<RouteAnswer>, HttpError> {
    if request.method != "POST" || request.path != IMPORT_ROUTE {
        return Ok(None);
    }
    let Some(vault) = vault.filter(|_| request.has(IMPORT_CAPABILITY)) else { return Err(unsupported()) };
    require_admin(request.member)?;
    let body = request.body()?;
    let csv = string_field(&body, "csv", false, IMPORT_CSV_LIMIT)?;
    let result = vault.import_csv(csv).await.map_err(ServiceFailure::into_http)?;
    let count = |name: &str| result.get(name).cloned().unwrap_or(Value::Null);
    Ok(Some(RouteAnswer::Json(200, json!({ "imported": count("imported"), "skipped": count("skipped") }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_routes_of_each_wire_version() {
        assert!(wire_route("/v1/admin/vault/list").is_some_and(|(v, n)| v == Version::V1 && n == "list"));
        assert!(wire_route("/v1/admin/vault/v4/codes").is_some_and(|(v, n)| v == Version::V4 && n == "codes"));
        assert!(wire_route("/v1/admin/vault/v3/codes").is_some_and(|(v, _)| v == Version::V3));
        assert!(wire_route("/v1/admin/vault/codes").is_none(), "no codes before v3");
        assert!(wire_route("/v1/admin/vault/v2/codes").is_none());
        assert!(wire_route("/v1/admin/vault/import").is_none());
        assert!(wire_route("/v1/admin/vault/v5/list").is_none());
    }

    #[test]
    fn the_wire_state_of_each_version() {
        let state = json!({
            "status": "ready",
            "agentScope": true,
            "items": [
                { "id": "a", "addedBy": "x".repeat(600), "agents": ["one"], "kind": "login", "hasTwoStep": true },
                { "id": "b", "kind": "apiKey", "agents": [] },
                { "id": "c", "kind": "card" },
            ],
        });
        let v1 = wire_state(&state, Version::V1);
        assert_eq!(v1["items"].as_array().map(Vec::len), Some(2), "no API keys in v1");
        assert_eq!(v1["items"][0].get("hasTwoStep"), None);
        assert_eq!(v1["items"][0].get("agents"), None);
        assert_eq!(v1["items"][0]["addedBy"].as_str().map(str::len), Some(512));
        assert_eq!(v1.get("agentScope"), None);
        let v3 = wire_state(&state, Version::V3);
        assert_eq!(v3["items"][0]["hasTwoStep"], json!(true));
        assert_eq!(v3["items"][1].get("agents"), None);
        let v4 = wire_state(&state, Version::V4);
        assert_eq!(v4["items"][0]["agents"], json!(["one"]));
    }
}
