//! OAuth discovery of the MCP SDK (`discoverOAuthProtectedResourceMetadata`, `discoverAuthorizationServerMetadata`
//! of `@modelcontextprotocol/sdk/client/auth.js`) and CodeBot's `namesAuthorizationServer` (`mcp-oauth-provider.ts`;
//! its `normalizeResource` is [`crate::probe::normalize_resource`]): enough for the probe's `offersSignIn`, the start
//! of the OAuth port. The metadata checks are the zod schemas of `shared/auth.js` (a document passes or fails; the
//! parsed copy is not needed here).
use crate::Failure;
use crate::fetch::{FetchRequest, FetchResponse, SharedFetch};
use crate::http::fetch_within_origin;
use crate::texts::text;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex, PoisonError};

/// The SDK's `LATEST_PROTOCOL_VERSION`, sent as `MCP-Protocol-Version` with each discovery request.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";

/// `fetchWithCorsRetry(url, headers, fetchFn)`: a network failure (`TypeError`) is tried again without the headers,
/// and a second one gives no response.
async fn fetch_with_cors_retry(
    fetch: &SharedFetch,
    url: &str,
    headers: Vec<(String, String)>,
) -> Result<Option<FetchResponse>, Failure> {
    let mut headers = Some(headers);
    loop {
        let mut request = FetchRequest::get(url);
        request.headers = headers.clone().unwrap_or_default();
        match fetch_within_origin(fetch, request).await {
            Ok(response) => return Ok(Some(response)),
            Err(failure) if failure.is("TypeError") => {
                if headers.take().is_none() {
                    return Ok(None);
                }
            }
            Err(failure) => return Err(failure),
        }
    }
}

fn protocol_header() -> Vec<(String, String)> {
    vec![("MCP-Protocol-Version".to_owned(), LATEST_PROTOCOL_VERSION.to_owned())]
}

/// `discoverMetadataWithFallback(serverUrl, "oauth-protected-resource", fetchFn)`.
async fn protected_resource_response(server_url: &str, fetch: &SharedFetch) -> Result<Option<FetchResponse>, Failure> {
    let issuer = url::Url::parse(server_url).map_err(|_| Failure::type_error("Invalid URL"))?;
    let pathname = issuer.path().strip_suffix('/').unwrap_or(issuer.path());
    let mut url = issuer
        .join(&format!("/.well-known/oauth-protected-resource{pathname}"))
        .map_err(|_| Failure::type_error("Invalid URL"))?;
    url.set_query(issuer.query());
    let response = fetch_with_cors_retry(fetch, url.as_str(), protocol_header()).await?;
    let fallback =
        response.as_ref().is_none_or(|response| !response.ok() && response.status < 500 && issuer.path() != "/");
    if !fallback {
        return Ok(response);
    }
    let root = issuer.join("/.well-known/oauth-protected-resource").map_err(|_| Failure::type_error("Invalid URL"))?;
    fetch_with_cors_retry(fetch, root.as_str(), protocol_header()).await
}

/// `discoverOAuthProtectedResourceMetadata(serverUrl, undefined, fetchFn)`: the document, checked.
pub async fn discover_protected_resource(server_url: &str, fetch: &SharedFetch) -> Result<Value, Failure> {
    let response = protected_resource_response(server_url, fetch).await?;
    let mut response = match response {
        Some(response) if response.status != 404 => response,
        _ => {
            return Err(Failure::error("Resource server does not implement OAuth 2.0 Protected Resource Metadata."));
        }
    };
    if !response.ok() {
        response.cancel_body();
        return Err(Failure::error(format!(
            "HTTP {} trying to load well-known OAuth protected resource metadata.",
            response.status
        )));
    }
    let metadata = response.json().await?;
    if !is_protected_resource_metadata(&metadata) {
        return Err(Failure::of("ZodError", "ZodError", "The protected resource metadata is out of shape."));
    }
    Ok(metadata)
}

/// `buildDiscoveryUrls(authorizationServerUrl)`: the addresses with `true` for the OAuth ones.
fn discovery_urls(server: &url::Url) -> Vec<(String, bool)> {
    let origin = server.origin().ascii_serialization();
    if server.path() == "/" {
        return vec![
            (format!("{origin}/.well-known/oauth-authorization-server"), true),
            (format!("{origin}/.well-known/openid-configuration"), false),
        ];
    }
    let pathname = server.path().strip_suffix('/').unwrap_or(server.path());
    vec![
        (format!("{origin}/.well-known/oauth-authorization-server{pathname}"), true),
        (format!("{origin}/.well-known/openid-configuration{pathname}"), false),
        (format!("{origin}{pathname}/.well-known/openid-configuration"), false),
    ]
}

/// `discoverAuthorizationServerMetadata(authorizationServerUrl, { fetchFn })`: the first document that fits the
/// OAuth or the OpenID schema; `None` when no address has one.
pub async fn discover_authorization_server(server_url: &str, fetch: &SharedFetch) -> Result<Option<Value>, Failure> {
    let server = url::Url::parse(server_url).map_err(|_| Failure::type_error("Invalid URL"))?;
    let mut headers = protocol_header();
    headers.push(("Accept".to_owned(), "application/json".to_owned()));
    let mut schema_error = false;
    for (url, oauth) in discovery_urls(&server) {
        let Some(mut response) = fetch_with_cors_retry(fetch, &url, headers.clone()).await? else { continue };
        if !response.ok() {
            response.cancel_body();
            if response.status < 500 {
                continue;
            }
            let kind = if oauth { "OAuth" } else { "OpenID provider" };
            return Err(Failure::error(format!("HTTP {} trying to load {kind} metadata from {url}", response.status)));
        }
        let metadata = response.json().await?;
        if is_oauth_metadata(&metadata) || is_openid_metadata(&metadata) {
            return Ok(Some(metadata));
        }
        schema_error = true;
    }
    if schema_error {
        return Err(Failure::of("ZodError", "ZodError", "The authorization server metadata is out of shape."));
    }
    Ok(None)
}

/// A fetch that keeps the status of the last response it gave (`metadataFetch` of `namesAuthorizationServer`).
struct StatusFetch {
    inner: SharedFetch,
    status: Arc<Mutex<Option<u16>>>,
}

impl crate::fetch::Fetch for StatusFetch {
    fn fetch(&self, request: FetchRequest) -> crate::BoxFuture<'_, Result<FetchResponse, Failure>> {
        Box::pin(async move {
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = None;
            let response = self.inner.fetch(request).await?;
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Some(response.status);
            Ok(response)
        })
    }
}

/// `namesAuthorizationServer(resource, fetchFn)`: the first authorization server of the protected resource metadata,
/// else the origin when it publishes authorization server metadata, else `None`. Metadata that cannot be read for a
/// reason other than a missing or refused document (a server error, 408, 429, a network failure) fails.
pub async fn names_authorization_server(resource: &str, fetch: &SharedFetch) -> Result<Option<String>, Failure> {
    let status = Arc::new(Mutex::new(None));
    let metadata_fetch: SharedFetch = Arc::new(StatusFetch { inner: Arc::clone(fetch), status: Arc::clone(&status) });
    let metadata = match discover_protected_resource(resource, &metadata_fetch).await {
        Ok(metadata) => Some(metadata),
        Err(_) => {
            let last = *status.lock().unwrap_or_else(PoisonError::into_inner);
            match last {
                Some(code) if code < 500 && code != 408 && code != 429 => None,
                _ => return Err(Failure::error(text("error.backend.mcpSignInMetadataUnreadable"))),
            }
        }
    };
    if let Some(metadata) = metadata {
        let first = metadata.get("authorization_servers").and_then(Value::as_array).and_then(|servers| servers.first());
        return Ok(first.and_then(Value::as_str).map(str::to_owned));
    }
    let origin = url::Url::parse(resource)
        .and_then(|url| url.join("/"))
        .map_err(|_| Failure::type_error("Invalid URL"))?
        .to_string();
    match discover_authorization_server(&origin, fetch).await {
        Ok(Some(_)) => Ok(Some(origin)),
        _ => Ok(None),
    }
}

// ---------- the zod schemas of `shared/auth.js` ----------

fn is_url(value: &Value) -> bool {
    value.as_str().is_some_and(|text| url::Url::parse(text).is_ok())
}

/// `SafeUrlSchema`: a URL that is not `javascript:`, `data:` or `vbscript:`.
fn is_safe_url(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|text| url::Url::parse(text).ok())
        .is_some_and(|url| !matches!(url.scheme(), "javascript" | "data" | "vbscript"))
}

fn is_string_array(value: &Value) -> bool {
    value.as_array().is_some_and(|items| items.iter().all(Value::is_string))
}

/// An optional field (`undefined` or the check; `null` fails as in zod).
fn optional(object: &Map<String, Value>, key: &str, check: fn(&Value) -> bool) -> bool {
    object.get(key).is_none_or(check)
}

fn required(object: &Map<String, Value>, key: &str, check: fn(&Value) -> bool) -> bool {
    object.get(key).is_some_and(check)
}

/// `OAuthProtectedResourceMetadataSchema`.
pub fn is_protected_resource_metadata(value: &Value) -> bool {
    let Some(object) = value.as_object() else { return false };
    required(object, "resource", is_url)
        && optional(object, "authorization_servers", |servers| {
            servers.as_array().is_some_and(|servers| servers.iter().all(is_safe_url))
        })
        && ["jwks_uri", "resource_policy_uri", "resource_tos_uri"].iter().all(|key| optional(object, key, is_url))
        && [
            "scopes_supported",
            "bearer_methods_supported",
            "resource_signing_alg_values_supported",
            "authorization_details_types_supported",
            "dpop_signing_alg_values_supported",
        ]
        .iter()
        .all(|key| optional(object, key, is_string_array))
        && ["resource_name", "resource_documentation"].iter().all(|key| optional(object, key, Value::is_string))
        && ["tls_client_certificate_bound_access_tokens", "dpop_bound_access_tokens_required"]
            .iter()
            .all(|key| optional(object, key, Value::is_boolean))
}

/// `OAuthMetadataSchema`.
pub fn is_oauth_metadata(value: &Value) -> bool {
    let Some(object) = value.as_object() else { return false };
    required(object, "issuer", Value::is_string)
        && required(object, "authorization_endpoint", is_safe_url)
        && required(object, "token_endpoint", is_safe_url)
        && required(object, "response_types_supported", is_string_array)
        && ["registration_endpoint", "service_documentation", "revocation_endpoint"]
            .iter()
            .all(|key| optional(object, key, is_safe_url))
        && optional(object, "introspection_endpoint", Value::is_string)
        && optional(object, "client_id_metadata_document_supported", Value::is_boolean)
        && [
            "scopes_supported",
            "response_modes_supported",
            "grant_types_supported",
            "token_endpoint_auth_methods_supported",
            "token_endpoint_auth_signing_alg_values_supported",
            "revocation_endpoint_auth_methods_supported",
            "revocation_endpoint_auth_signing_alg_values_supported",
            "introspection_endpoint_auth_methods_supported",
            "introspection_endpoint_auth_signing_alg_values_supported",
            "code_challenge_methods_supported",
        ]
        .iter()
        .all(|key| optional(object, key, is_string_array))
}

/// `OpenIdProviderDiscoveryMetadataSchema`.
pub fn is_openid_metadata(value: &Value) -> bool {
    let Some(object) = value.as_object() else { return false };
    required(object, "issuer", Value::is_string)
        && ["authorization_endpoint", "token_endpoint", "jwks_uri"].iter().all(|key| required(object, key, is_safe_url))
        && ["response_types_supported", "subject_types_supported", "id_token_signing_alg_values_supported"]
            .iter()
            .all(|key| required(object, key, is_string_array))
        && ["userinfo_endpoint", "registration_endpoint", "op_policy_uri", "op_tos_uri"]
            .iter()
            .all(|key| optional(object, key, is_safe_url))
        && optional(object, "service_documentation", Value::is_string)
        && [
            "claims_parameter_supported",
            "request_parameter_supported",
            "request_uri_parameter_supported",
            "require_request_uri_registration",
            "client_id_metadata_document_supported",
        ]
        .iter()
        .all(|key| optional(object, key, Value::is_boolean))
        && [
            "scopes_supported",
            "response_modes_supported",
            "grant_types_supported",
            "acr_values_supported",
            "id_token_encryption_alg_values_supported",
            "id_token_encryption_enc_values_supported",
            "userinfo_signing_alg_values_supported",
            "userinfo_encryption_alg_values_supported",
            "userinfo_encryption_enc_values_supported",
            "request_object_signing_alg_values_supported",
            "request_object_encryption_alg_values_supported",
            "request_object_encryption_enc_values_supported",
            "token_endpoint_auth_methods_supported",
            "token_endpoint_auth_signing_alg_values_supported",
            "display_values_supported",
            "claim_types_supported",
            "claims_supported",
            "claims_locales_supported",
            "ui_locales_supported",
            "code_challenge_methods_supported",
        ]
        .iter()
        .all(|key| optional(object, key, is_string_array))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_metadata_as_the_sdk_schemas() {
        assert!(is_protected_resource_metadata(&json!({ "resource": "https://a.test/mcp" })));
        assert!(!is_protected_resource_metadata(&json!({ "resource": "a.test" })));
        assert!(!is_protected_resource_metadata(
            &json!({ "resource": "https://a.test", "authorization_servers": ["javascript:alert(1)"] })
        ));
        let oauth = json!({
            "issuer": "https://auth.test",
            "authorization_endpoint": "https://auth.test/authorize",
            "token_endpoint": "https://auth.test/token",
            "response_types_supported": ["code"],
        });
        assert!(is_oauth_metadata(&oauth));
        assert!(!is_openid_metadata(&oauth));
        let mut no_types = oauth.clone();
        no_types.as_object_mut().unwrap().remove("response_types_supported");
        assert!(!is_oauth_metadata(&no_types));
    }
}
