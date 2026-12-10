//! The host of the app (an app without a TypeScript main process): the one `TeamStore` of the data folder, the host
//! service with the ports the Tauri app has today, the shared service slot (`AppServices::install_host`), and the
//! account hooks of Electron main (`application-services.ts` at the start, `forwardCentralAuth` of `index.ts` on each
//! account change).
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use codebot_app_services::{AppServices, ServiceError};
use codebot_team::store::{LEGACY_TEAM_STORE_FILE, SharedTeamStore, TEAM_STORE_FILE, TeamStore};
use serde_json::Value;

use crate::error::HostError;
use crate::ports::{IdleRemoteScreen, LocalTeamApi, NoBrowser, NoMemberStores, NoRuntimeLockedAccess, app_platform};
use crate::service::{HostConfig, HostOptions, HostPorts, HostService, StatusListener, central_user};

/// A host error as the shared services give it: the text and the reference the renderer reads.
pub fn service_error(error: HostError) -> ServiceError {
    match error.ipc_reference() {
        Some(reference) => ServiceError::with_reference(error.message, reference),
        None => ServiceError::new(error.message),
    }
}

/// The host and its account hooks.
pub struct HostApp {
    pub service: Arc<HostService>,
    services: AppServices,
    /// `remoteAccountGate`: one account change at a time.
    gate: tokio::sync::Mutex<()>,
    /// `centralAuthGeneration`.
    generation: AtomicU64,
}

/// `new TeamStore(join(userData, TEAM_STORE_FILE), join(userData, LEGACY_TEAM_STORE_FILE))` and `initialize()`.
/// Electron does not start when the file cannot be read; here the host stays without a team (logged).
pub fn open_team_store(user_data: &Path) -> SharedTeamStore {
    let mut store =
        TeamStore::open_app(user_data.join(TEAM_STORE_FILE), Some(user_data.join(LEGACY_TEAM_STORE_FILE)));
    if let Err(error) = store.initialize() {
        tracing::error!(error = %error, "The team file of this computer did not load");
    }
    SharedTeamStore::new(store)
}

impl HostApp {
    /// The host of the data folder with the ports of the Tauri app: no remote desktop runtime, the Team API without a
    /// socket, no WebRTC gateway, no browser control holder, no locked screen runtime, no per member stores.
    pub fn new(user_data: &Path, services: AppServices, on_status: Option<StatusListener>) -> Arc<Self> {
        let platform = app_platform();
        let locked: Arc<dyn crate::ports::LockedScreenAccess> =
            Arc::new(NoRuntimeLockedAccess { platform: platform.to_string() });
        let ports = HostPorts {
            screen: Arc::new(IdleRemoteScreen::new(platform, false, false, Some(Arc::clone(&locked)))),
            api: Arc::new(LocalTeamApi::default()),
            webrtc: None,
            browser: Arc::new(NoBrowser),
            locked: Some(locked),
            members: Arc::new(NoMemberStores),
        };
        let service = HostService::new(HostConfig {
            store: open_team_store(user_data),
            services: services.clone(),
            policy: Some(crate::remote_control::policy_store(user_data)),
            ports,
            options: HostOptions::default(),
            on_status,
        });
        Arc::new(Self {
            service,
            services,
            gate: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
        })
    }

    /// Installs the host in the shared services and hangs it on the account: the start (`applySignedInAccount` with
    /// the account state, then the automatic start of a host enabled on launch) and every account change.
    pub fn bind(self: &Arc<Self>) {
        self.services.install_host(Arc::new(SharedHost(Arc::clone(&self.service))));
        let this = Arc::clone(self);
        self.services
            .account_events()
            .subscribe(move |name, args| {
                if name != "changed" {
                    return;
                }
                let state = args.get(0).cloned().unwrap_or(Value::Null);
                this.account_changed(state);
            })
            .keep();
        let this = Arc::clone(self);
        tokio::spawn(async move { this.startup().await });
    }

    /// `application-services.ts`: `applySignedInAccount` with the state at the start, then `host.start(true)` when
    /// the host is configured and enabled on launch (`shouldAutoStartHost`).
    async fn startup(self: Arc<Self>) {
        let _gate = self.gate.lock().await;
        let state = self.services.account().get_state().await.unwrap_or(Value::Null);
        let applied = match state.get("status").and_then(Value::as_str) {
            Some("signed_in") => {
                let user = state.get("user").and_then(central_user);
                self.service.apply_signed_in_account(user).await
            }
            Some("signed_out") => self.service.apply_signed_in_account(None).await,
            _ => Ok(()),
        };
        if let Err(error) = applied {
            tracing::error!(error = %error.message, "Unable to apply the account to the host");
        }
        let status = self.service.get_status();
        if status.configured && status.enabled_on_launch {
            drop(_gate);
            if let Err(error) = self.service.start(true).await {
                tracing::error!(error = %error.message, "Unable to republish this CodeBot");
            }
        }
    }

    /// The host part of `forwardCentralAuth(state)`.
    fn account_changed(self: &Arc<Self>, state: Value) {
        let status = state.get("status").and_then(Value::as_str).map(str::to_string);
        let user = if status.as_deref() == Some("signed_in") { state.get("user").and_then(central_user) } else { None };
        self.service.unbind_changed_account(user.as_ref().map(|user| user.id.as_str()));
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let _gate = this.gate.lock().await;
            if generation != this.generation.load(Ordering::SeqCst) {
                return;
            }
            let service = &this.service;
            if status.as_deref() != Some("signed_in") {
                if status.as_deref() == Some("signed_out") {
                    if let Err(error) = service.stop(false).await {
                        tracing::error!(error = %error.message, "Unable to stop the host while signing out");
                    }
                    if let Err(error) = service.apply_signed_in_account(None).await {
                        tracing::error!(error = %error.message, "Unable to synchronize the signed-in account");
                    }
                }
                return;
            }
            if let Err(error) = service.apply_signed_in_account(user).await {
                tracing::error!(error = %error.message, "Unable to synchronize the signed-in account");
                return;
            }
            if generation != this.generation.load(Ordering::SeqCst) {
                service.unbind_changed_account(None);
                return;
            }
            let host = service.get_status();
            if host.configured && host.enabled_on_launch {
                drop(_gate);
                if let Err(error) = service.start(true).await {
                    tracing::error!(error = %error.message, "Unable to synchronize the signed-in account");
                }
            }
        });
    }

    /// `host.shutdown()` (`TEARDOWN_ORDER.host`).
    pub async fn shutdown(&self) {
        if let Err(error) = self.service.shutdown().await {
            tracing::warn!(error = %error.message, "The host did not stop cleanly");
        }
    }
}

/// The host as the other groups use it (`codebot_app_services::HostService`).
pub struct SharedHost(pub Arc<HostService>);

#[async_trait]
impl codebot_app_services::HostService for SharedHost {
    async fn get_status(&self) -> Result<Value, ServiceError> {
        Ok(self.0.get_status().to_value())
    }

    async fn configure(&self, input: Value, background: bool) -> Result<Value, ServiceError> {
        let input = crate::rpc::parse_host_config(&input).map_err(service_error)?;
        self.0.configure(&input.server_name, input.logo, background).await.map_err(service_error)
    }

    async fn start(&self, automatic: bool) -> Result<Value, ServiceError> {
        self.0.start(automatic).await.map_err(service_error)
    }

    async fn get_mobile_connect_host(&self) -> Option<Value> {
        self.0.get_mobile_connect_host()
    }

    async fn conversation_sender(&self) -> Option<Value> {
        self.0.conversation_sender().await
    }

    async fn refresh_registration(&self) -> Result<(), ServiceError> {
        self.0.refresh_registration().await.map_err(service_error)
    }

    async fn update_identity(&self, input: Value) -> Result<Value, ServiceError> {
        let input = crate::rpc::parse_host_identity(&input).map_err(service_error)?;
        self.0.update_identity(input.server_name, input.logo, input.appearance).await.map_err(service_error)
    }

    async fn rotate_identity_key(&self) -> Result<Value, ServiceError> {
        self.0.rotate_identity_key().await.map_err(service_error)
    }

    async fn apply_account_directory(&self, members: Vec<Value>) -> Result<(), ServiceError> {
        self.0.apply_account_directory(&members).await.map_err(service_error)
    }

    async fn team_server_id(&self) -> Option<String> {
        self.0.store().lock().identity().map(|identity| identity.server_id)
    }

    async fn team_members(&self) -> Vec<Value> {
        self.0.team_members()
    }

    async fn api_online(&self) -> bool {
        self.0.api_online()
    }
}
