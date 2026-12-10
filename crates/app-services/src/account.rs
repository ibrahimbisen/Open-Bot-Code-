//! The account (`CentralAuthManager` of `src/main/central-auth-manager.ts`) as the other channel groups use it.
//!
//! Owner: AUTH (`auth`, `cloudSync`, `livePages`, `livePageShares`, `instanceTransfer`; `crates/account`). The
//! `auth:*` channels are the owner's own. The methods here are those that other groups call: the marketplaces of
//! CATALOG (`skill-marketplace-service.ts`, `agent-marketplace-service.ts`, `agent-template-service.ts`), the host
//! (SRV2), the remote servers (SRV1) and the connectors (CONN). The host and team calls of `application-services.ts`
//! (`issueRemoteHostTicket`, `createTeamAuthTicket`, `listRemoteHosts`, ...) are added by SRV1 and SRV2 when they port
//! them, with the signed-out default.
//!
//! Signed out (the defaults, [`SignedOutAccount`]): the state is `{ "status": "signed_out" }`, there is no session and
//! no host credential, and every call that needs the account fails with [`ServiceError::sign_in_first`] (the
//! `AuthApiError(401, "unauthorized")` of `getSignedInUser`, reference `http/401/unauthorized`).
use crate::ServiceError;
use async_trait::async_trait;
use serde_json::{Value, json};

/// The account service address when none is configured (`ACCOUNT_SERVICE_PLACEHOLDER_URL` of
/// `src/main/account-service-access.ts`); the owner's service uses the configured one.
pub const PLACEHOLDER_API_URL: &str = "http://account-service.invalid";

/// `new URL(path, base)`: an absolute `path` stays, a path is resolved on `base` (WHATWG rules, as in TS).
pub fn resolve_url(base: &str, path: &str) -> Result<String, ServiceError> {
    url::Url::parse(base)
        .and_then(|base| base.join(path))
        .map(String::from)
        .map_err(|_| ServiceError::new("Invalid URL"))
}

/// The machine credential of a host site (`hostSiteCredential(hostId): { hostId, machineToken } | null`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSiteCredential {
    pub host_id: String,
    pub machine_token: String,
}

/// The `init` of `requestAuthorized(path, init, decoder, timeoutMs?)`: the fetch request without the account's
/// `Authorization` header (the account adds it). `body` is the request text (`JSON.stringify(...)` in TS).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthRequest {
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl AuthRequest {
    pub fn get() -> Self {
        Self { method: "GET".to_owned(), ..Self::default() }
    }

    /// A request with a JSON body (`content-type: application/json`).
    pub fn json(method: &str, body: &Value) -> Self {
        Self {
            method: method.to_owned(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Some(body.to_string()),
        }
    }
}

fn signed_out<T>() -> Result<T, ServiceError> {
    Err(ServiceError::sign_in_first())
}

#[async_trait]
#[allow(unused_variables)]
pub trait CentralAuth: Send + Sync {
    /// `getState(): CentralAuthState` (`packages/contracts/src/ipc-app-auth.ts`). Signed out: `{ status: "signed_out" }`.
    async fn get_state(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "status": "signed_out" }))
    }

    /// `hasSession(): boolean`. Signed out: false.
    async fn has_session(&self) -> bool {
        false
    }

    /// `getSignedInUser(): CentralAuthUser`. Signed out: fails with `error.auth.signInFirst`.
    async fn get_signed_in_user(&self) -> Result<Value, ServiceError> {
        signed_out()
    }

    /// `hostSiteCredential(hostId): { hostId, machineToken } | null`. Signed out: none.
    async fn host_site_credential(&self, host_id: &str) -> Option<HostSiteCredential> {
        None
    }

    /// `resolveApiUrl(path): string` (`new URL(path, apiUrl)`, see [`resolve_url`]). Not configured: on
    /// [`PLACEHOLDER_API_URL`] (it works signed out too).
    async fn resolve_api_url(&self, path: &str) -> Result<String, ServiceError> {
        resolve_url(PLACEHOLDER_API_URL, path)
    }

    /// `requestAuthorized(path, init, decoder, timeoutMs?)`: a request with the account's session; the answer is the
    /// JSON body (the caller decodes it, as the TS `decoder` does). Signed out: fails with `error.auth.signInFirst`.
    async fn request_authorized(
        &self,
        path: &str,
        init: AuthRequest,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ServiceError> {
        signed_out()
    }

    /// `downloadAuthorized(path, timeoutMs?): Uint8Array`. Signed out: fails with `error.auth.signInFirst`.
    async fn download_authorized(&self, path: &str, timeout_ms: Option<u64>) -> Result<Vec<u8>, ServiceError> {
        signed_out()
    }
}

/// The account before its owner installs it: nobody is signed in.
pub struct SignedOutAccount;

impl CentralAuth for SignedOutAccount {}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_signed_out_account_resolves_addresses_and_refuses_the_rest() {
        let account = SignedOutAccount;
        assert_eq!(account.resolve_api_url("/").await.as_deref(), Ok("http://account-service.invalid/"));
        assert_eq!(
            account.resolve_api_url("/v2/skills").await.as_deref(),
            Ok("http://account-service.invalid/v2/skills")
        );
        let avatar = "https://cdn.example.com/a.png";
        assert_eq!(account.resolve_api_url(avatar).await.as_deref(), Ok(avatar));
        assert_eq!(resolve_url("http://h.test/api/", "v2/x").as_deref(), Ok("http://h.test/api/v2/x"));
        assert_eq!(resolve_url("http://h.test/api/", "/v2/x").as_deref(), Ok("http://h.test/v2/x"));
        assert_eq!(account.download_authorized("/v2/file", Some(1000)).await, Err(ServiceError::sign_in_first()));
        assert_eq!(AuthRequest::json("POST", &json!({ "a": 1 })).body.as_deref(), Some(r#"{"a":1}"#));
    }

    #[test]
    fn the_placeholder_address_is_that_of_the_app() {
        let source =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/account-service-access.ts"))
                .unwrap();
        assert!(source.contains(&format!("const ACCOUNT_SERVICE_PLACEHOLDER_URL = \"{PLACEHOLDER_API_URL}\";")));
        let auth =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/main/central-auth-manager.ts"))
                .unwrap();
        assert!(auth.contains("return new URL(path, this.#apiUrl).toString();"));
    }
}
