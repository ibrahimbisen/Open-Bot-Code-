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
    async fn server_id(&self) -> Option<String>;
    /// `host.getStatus().configured`.
    async fn configured(&self) -> bool;
    /// `host.getMobileConnectHost()`.
    async fn mobile_connect_host(&self) -> Option<HostBinding>;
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
    async fn server_id(&self) -> Option<String> {
        None
    }
    async fn configured(&self) -> bool {
        false
    }
    async fn mobile_connect_host(&self) -> Option<HostBinding> {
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

/// The host of the shared services (`AppServices::host`, SRV2's `HostService`), read at each call.
pub struct ServicesHost(pub codebot_app_services::AppServices);

fn reported(error: codebot_app_services::ServiceError) -> AuthError {
    AuthError::Reported { message: error.message, reference: error.reference }
}

#[async_trait]
impl AccountHost for ServicesHost {
    async fn server_id(&self) -> Option<String> {
        let status = self.0.host().get_status().await.ok()?;
        status.get("serverId").and_then(serde_json::Value::as_str).map(str::to_owned)
    }
    async fn configured(&self) -> bool {
        let status = self.0.host().get_status().await;
        status.is_ok_and(|status| status.get("configured") == Some(&serde_json::Value::Bool(true)))
    }
    async fn mobile_connect_host(&self) -> Option<HostBinding> {
        HostBinding::from_value(&self.0.host().get_mobile_connect_host().await?)
    }
    async fn configure(&self, server_name: &str) -> Result<(), AuthError> {
        let input = serde_json::json!({ "serverName": server_name });
        self.0.host().configure(input, false).await.map(|_| ()).map_err(reported)
    }
    async fn start(&self) -> Result<HostStartStatus, AuthError> {
        let status = self.0.host().start(false).await.map_err(reported)?;
        let text = |name: &str| status.get(name).and_then(serde_json::Value::as_str).map(str::to_owned);
        Ok(HostStartStatus {
            server_id: text("serverId"),
            phase: text("phase").unwrap_or_default(),
            api_online: status.get("apiOnline") == Some(&serde_json::Value::Bool(true)),
            api_url: text("apiUrl"),
            message: text("message"),
        })
    }
    async fn refresh_registration(&self) -> Result<(), AuthError> {
        self.0.host().refresh_registration().await.map_err(reported)
    }
}

/// The browser of the shared services: `shell.openExternal(url)` (`AppServices::shell`, read at each call).
pub struct ServicesBrowser(pub codebot_app_services::AppServices);

#[async_trait]
impl SignInBrowser for ServicesBrowser {
    async fn open(&self, url: &str) -> Result<(), String> {
        self.0.shell().open_external(url).await.map_err(|error| error.message)
    }
}
