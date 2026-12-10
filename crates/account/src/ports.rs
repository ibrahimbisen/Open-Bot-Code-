//! What the account needs from other parts of the app. Each port is set late (`Account::set_*`); until then the
//! account answers as the Electron app does when that part is not ready.
use async_trait::async_trait;

use crate::errors::AuthError;
use crate::mobile_connect::HostBinding;

/// `host.start()` as `mobile-connect-host.ts` reads it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostStartStatus {
    pub server_id: Option<String>,
    pub phase: String,
    pub api_online: bool,
    pub api_url: Option<String>,
    pub message: Option<String>,
}

/// `Pick<HostService, "configure" | "getStatus" | "start" | "getMobileConnectHost" | "refreshRegistration">` of
/// `account-handlers.ts`. The host service (SRV2) implements it. Failures are the error the renderer gets.
#[async_trait]
pub trait AccountHost: Send + Sync {
    /// `host.getStatus().serverId`.
    fn server_id(&self) -> Option<String>;
    /// `host.getStatus().configured`.
    fn configured(&self) -> bool;
    /// `host.getMobileConnectHost()`.
    fn mobile_connect_host(&self) -> Option<HostBinding>;
    /// `host.configure({ serverName })`.
    async fn configure(&self, server_name: &str) -> Result<(), AuthError>;
    /// `host.start()`.
    async fn start(&self) -> Result<HostStartStatus, AuthError>;
    /// `host.refreshRegistration()`.
    async fn refresh_registration(&self) -> Result<(), AuthError>;
}

/// The browser of the sign-in pages (`CompanySignInBrowser.open`: Electron `shell.openExternal`).
#[async_trait]
pub trait SignInBrowser: Send + Sync {
    async fn open(&self, url: &str) -> Result<(), String>;
}

/// The host before the host service is set: not configured, no server; configure and start fail as the app does
/// before it is ready.
pub struct NoHost;

#[async_trait]
impl AccountHost for NoHost {
    fn server_id(&self) -> Option<String> {
        None
    }
    fn configured(&self) -> bool {
        false
    }
    fn mobile_connect_host(&self) -> Option<HostBinding> {
        None
    }
    async fn configure(&self, _server_name: &str) -> Result<(), AuthError> {
        Err(AuthError::message(crate::texts::APP_NOT_READY))
    }
    async fn start(&self) -> Result<HostStartStatus, AuthError> {
        Err(AuthError::message(crate::texts::APP_NOT_READY))
    }
    async fn refresh_registration(&self) -> Result<(), AuthError> {
        Err(AuthError::message(crate::texts::APP_NOT_READY))
    }
}
