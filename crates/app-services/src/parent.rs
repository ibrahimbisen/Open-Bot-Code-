//! The local server child (`src/main/local-server-child.ts`): this process runs as a server of the desktop app that
//! started it, and some account calls go to that app through the control lines.
//!
//! Owner: HEADLESS (`crates/local-server`, lib `codebot_local_server`), which installs the [`ParentApp`] of the child.
//!
//! - [`LocalServerChild`]: the child's settings (`LocalServerChildEnvironment` without the owner secret). A group makes
//!   Electron's `localServerChild` branches with it (the agent root, the runtime root, the server options).
//! - [`ParentApp`]: the desktop app as the child reaches it: the account reads of `LocalServerMarketplace`
//!   (`requestAuthorized`, `downloadAuthorized`) and the account directory of `LocalServerMembers` (`list`).
//! - [`MarketplaceAccount`] and [`marketplace_account`]: the account of the marketplace reads. TypeScript gives
//!   `localServerChild ? localServerMarketplace : centralAuth` to the skills (`SkillMarketplaceService`), the marketplace
//!   agents (`AgentMarketplaceService`), the template catalog (`AgentTemplateService`'s `catalog`) and the messaging
//!   service (`accountSession`: the Slack and Discord authorize requests). Those services use only `requestAuthorized`,
//!   `downloadAuthorized` and `resolveApiUrl` of it (their `Pick<CentralAuthManager, ...>` types), so the trait has only
//!   these three: a new account method can never fall back to a default here by mistake.
use crate::{AuthRequest, CentralAuth, ServiceError};
use async_trait::async_trait;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// `LocalServerChildEnvironment` of `local-server-child.ts` without `ownerSecret` (only the child's start uses it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServerChild {
    /// `agentRoot` (`CODEBOT_LOCAL_SERVER_ROOT`, trimmed, absolute): the root folder of the child's agents (Electron
    /// gives it to the agent service in place of the CodeBot folder of the home folder).
    pub agent_root: PathBuf,
    /// `serverName` (`CODEBOT_LOCAL_SERVER_NAME`, trimmed, not empty): the name the team gets at the first start.
    pub server_name: String,
    /// `runtimeRoot` (`CODEBOT_LOCAL_SERVER_RUNTIMES`, trimmed): the provider runtimes folder of the desktop app, which
    /// the child uses in place of its own; `None` when the value is not an absolute path.
    pub runtime_root: Option<PathBuf>,
}

/// The desktop app that started this process as a local server child, reached through the control lines.
#[async_trait]
#[allow(unused_variables)]
pub trait ParentApp: Send + Sync {
    /// `LocalServerMarketplace.requestAuthorized(path, init, decoder)`: the desktop app makes the request with its
    /// account when the path is one it allows; the answer is the JSON value (the caller decodes it, as the TS `decoder`
    /// does). Errors: `error.team.requestFailed` (refused, no answer within 60 s, a method other than GET and POST) or
    /// the desktop app's error text. Not ready: fails.
    async fn request_authorized(&self, path: &str, init: AuthRequest) -> Result<Value, ServiceError> {
        Err(ServiceError::not_ready())
    }

    /// `LocalServerMarketplace.downloadAuthorized(path)`: the bytes the desktop app downloaded with its account. Not
    /// ready: fails.
    async fn download_authorized(&self, path: &str) -> Result<Vec<u8>, ServiceError> {
        Err(ServiceError::not_ready())
    }

    /// `LocalServerMembers.list()`: the account directory of this server (`RemoteMemberRecord[]`), read by the desktop
    /// app. The host's `listRemoteMembers` in the child. Error: "The desktop app did not read the account directory."
    /// (no answer within 30 s, or the desktop app has none). Not ready: fails.
    async fn list_members(&self) -> Result<Vec<Value>, ServiceError> {
        Err(ServiceError::not_ready())
    }
}

/// The account of the marketplace reads (`Pick<CentralAuthManager, "requestAuthorized" | "downloadAuthorized" |
/// "resolveApiUrl">`): the account itself, or in the local server child the desktop app's account.
#[async_trait]
pub trait MarketplaceAccount: Send + Sync {
    /// `resolveApiUrl(path): string`.
    async fn resolve_api_url(&self, path: &str) -> Result<String, ServiceError>;

    /// `requestAuthorized(path, init, decoder, timeoutMs?)`. The child's relay has its own time limit (60 s) and does
    /// not read `timeout_ms`, as `LocalServerMarketplace.requestAuthorized` has no such parameter.
    async fn request_authorized(
        &self,
        path: &str,
        init: AuthRequest,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ServiceError>;

    /// `downloadAuthorized(path, timeoutMs?): Uint8Array`. The child's relay does not read `timeout_ms` either.
    async fn download_authorized(&self, path: &str, timeout_ms: Option<u64>) -> Result<Vec<u8>, ServiceError>;
}

/// The account itself as the account of the marketplace reads (`centralAuth`, outside the child).
pub struct AccountSession(pub Arc<dyn CentralAuth>);

#[async_trait]
impl MarketplaceAccount for AccountSession {
    async fn resolve_api_url(&self, path: &str) -> Result<String, ServiceError> {
        self.0.resolve_api_url(path).await
    }

    async fn request_authorized(
        &self,
        path: &str,
        init: AuthRequest,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ServiceError> {
        self.0.request_authorized(path, init, timeout_ms).await
    }

    async fn download_authorized(&self, path: &str, timeout_ms: Option<u64>) -> Result<Vec<u8>, ServiceError> {
        self.0.download_authorized(path, timeout_ms).await
    }
}

/// `LocalServerMarketplace`: the reads go to the desktop app; `resolveApiUrl` is the child's own account
/// (`new LocalServerMarketplace(write, (path) => centralAuth.resolveApiUrl(path))`).
pub struct ParentSession {
    pub parent: Arc<dyn ParentApp>,
    pub account: Arc<dyn CentralAuth>,
}

#[async_trait]
impl MarketplaceAccount for ParentSession {
    async fn resolve_api_url(&self, path: &str) -> Result<String, ServiceError> {
        self.account.resolve_api_url(path).await
    }

    async fn request_authorized(
        &self,
        path: &str,
        init: AuthRequest,
        _timeout_ms: Option<u64>,
    ) -> Result<Value, ServiceError> {
        self.parent.request_authorized(path, init).await
    }

    async fn download_authorized(&self, path: &str, _timeout_ms: Option<u64>) -> Result<Vec<u8>, ServiceError> {
        self.parent.download_authorized(path).await
    }
}

/// `localServerChild ? localServerMarketplace : centralAuth`: the relay when this process is a local server child (a
/// [`ParentApp`] is installed), else the account.
pub fn marketplace_account(
    parent: Option<Arc<dyn ParentApp>>,
    account: Arc<dyn CentralAuth>,
) -> Arc<dyn MarketplaceAccount> {
    match parent {
        Some(parent) => Arc::new(ParentSession { parent, account }),
        None => Arc::new(AccountSession(account)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignedOutAccount;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Parent {
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ParentApp for Parent {
        async fn request_authorized(&self, path: &str, init: AuthRequest) -> Result<Value, ServiceError> {
            self.calls.lock().unwrap().push(format!("request {} {path} {:?}", init.method, init.body));
            Ok(json!({ "receiptId": "r1" }))
        }

        async fn download_authorized(&self, path: &str) -> Result<Vec<u8>, ServiceError> {
            self.calls.lock().unwrap().push(format!("download {path}"));
            Ok(vec![1, 2, 3])
        }
    }

    #[tokio::test]
    async fn outside_the_child_the_marketplace_reads_use_the_account() {
        let session = marketplace_account(None, Arc::new(SignedOutAccount));
        assert_eq!(
            session.request_authorized("/v1/skills/s1", AuthRequest::get(), Some(5_000)).await,
            Err(ServiceError::sign_in_first())
        );
        assert_eq!(session.download_authorized("/v1/skills/s1/content", None).await, Err(ServiceError::sign_in_first()));
        assert_eq!(
            session.resolve_api_url("/v1/skills").await.as_deref(),
            Ok("http://account-service.invalid/v1/skills")
        );
    }

    #[tokio::test]
    async fn in_the_child_the_reads_go_to_the_desktop_app_and_the_address_is_the_childs() {
        let parent = Arc::new(Parent::default());
        let session = marketplace_account(Some(parent.clone()), Arc::new(SignedOutAccount));
        let install = AuthRequest::json("POST", &json!({ "receiptId": "r1" }));
        assert_eq!(
            session.request_authorized("/v1/skills/s1/install", install, Some(1)).await,
            Ok(json!({ "receiptId": "r1" }))
        );
        assert_eq!(session.download_authorized("/v1/skills/s1/content", Some(1)).await, Ok(vec![1, 2, 3]));
        assert_eq!(
            session.resolve_api_url("/v1/skills").await.as_deref(),
            Ok("http://account-service.invalid/v1/skills")
        );
        assert_eq!(
            *parent.calls.lock().unwrap(),
            [
                r#"request POST /v1/skills/s1/install Some("{\"receiptId\":\"r1\"}")"#,
                "download /v1/skills/s1/content"
            ]
        );
    }

    #[tokio::test]
    async fn a_parent_that_does_not_answer_is_not_ready() {
        struct Silent;
        impl ParentApp for Silent {}
        assert_eq!(Silent.list_members().await, Err(ServiceError::not_ready()));
        assert_eq!(Silent.request_authorized("/v1/skills/s1", AuthRequest::get()).await, Err(ServiceError::not_ready()));
        assert_eq!(Silent.download_authorized("/v1/skills/s1/content").await, Err(ServiceError::not_ready()));
    }

    #[test]
    fn the_marketplace_services_use_only_the_three_methods() {
        let read = |file: &str| {
            std::fs::read_to_string(format!("{}/../../src/main/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()
        };
        assert!(read("skill-marketplace-service.ts").contains(
            r#"private readonly auth: Pick<CentralAuthManager, "requestAuthorized" | "downloadAuthorized" | "resolveApiUrl">"#
        ));
        assert!(
            read("agent-template-service.ts")
                .contains(r#"type AgentTemplateCatalog = Pick<AgentTemplateAuth, "requestAuthorized" | "downloadAuthorized">;"#)
        );
        let services = read("application-services.ts");
        assert!(services.contains("const marketplaceAuth = localServerChild ? localServerMarketplace : centralAuth;"));
        assert!(services.contains("accountSession: localServerChild ? localServerMarketplace : centralAuth,"));
        assert!(services.contains("accountSession: Pick<CentralAuthManager, \"requestAuthorized\">;"));
    }
}
