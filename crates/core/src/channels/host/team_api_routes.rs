//! The services of the Team API route groups of the Rust host (`codebot_host::api_routes`, owner SRV3): the
//! `TeamApiOptions` that `host-service.ts` passes to `TeamApiServer`, made from the app's Rust services. The host's
//! `app_host` installs them on its Team API ([`install`]); each port advertises its capabilities once installed.
//! A child module of `channels/host.rs` (`codebot_core::channels::host::team_api_routes`).
use std::sync::Arc;

use codebot_app_services::AppServices;
use codebot_connectors::error::ConnError;
use codebot_connectors::vault::inputs::{decode_save_input, decode_secret_request};
use codebot_connectors::vault::service::VaultService;
use codebot_host::api_routes::host_identity::TeamApiHostIdentity;
use codebot_host::api_routes::host_settings::{HostSetting, TeamApiHostSettings};
use codebot_host::api_routes::vault::TeamApiVault;
use codebot_host_admin::HostAdmin;
use codebot_host_admin::fail::Failure;
use codebot_host::api_routes::{RouteServices, ServiceFailure};
use codebot_host::ports::BoxFuture;
use serde_json::{Value, json};

use crate::channels::Context;

/// Installs the route services of the app on the host's Team API (`options.vault`, ...).
pub fn install(context: &Context, routes: &RouteServices) {
    routes.set_vault(Arc::new(VaultRoutes(Arc::clone(crate::channels::vault::connectors(context).vault()))));
    let voice_model = context.local_server_child.is_some();
    routes.set_host_settings(Arc::new(HostSettingsRoutes { admin: crate::channels::host_admin::host_admin(context), voice_model }));
    routes.set_host_identity(Arc::new(HostIdentityRoutes(context.services.clone())));
}

/// `options.vault` (`VaultService`).
pub struct VaultRoutes(pub Arc<VaultService>);

fn failed(error: ConnError) -> ServiceFailure {
    ServiceFailure::Failed(error.message)
}

/// `parse(() => decode...(body))`: the text of the refusal.
fn input(error: ConnError) -> ServiceFailure {
    ServiceFailure::Input(error.message)
}

impl TeamApiVault for VaultRoutes {
    fn state(&self) -> Value {
        self.0.state()
    }

    fn reload(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move { Ok(self.0.reload().await) })
    }

    fn save(&self, body: Value) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move {
            let save = decode_save_input(&body).map_err(input)?;
            self.0.save(save).await.map_err(failed)
        })
    }

    fn delete(&self, id: String) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move { self.0.delete(id).await.map_err(failed) })
    }

    fn reveal(&self, body: Value) -> Result<String, ServiceFailure> {
        let request = decode_secret_request(&body).map_err(input)?;
        self.0.reveal(&request).map_err(failed)
    }

    fn reset(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move { self.0.reset().await.map_err(failed) })
    }

    fn codes(&self) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move { Ok(self.0.codes()) })
    }

    fn import_csv(&self, csv: String) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        Box::pin(async move { self.0.import_csv(csv).await.map_err(failed) })
    }
}

/// `admin.timezone`, `admin.personality`, `admin.turnLimits`, `admin.voiceModel`, `admin.signalHome`: the local
/// branches of the `host-admin:*` channels (the same stores and services, the same parsers).
pub struct HostSettingsRoutes {
    pub admin: Arc<HostAdmin>,
    /// `voiceModel` is passed only in server mode or by a local server child (`application-services.ts`).
    pub voice_model: bool,
}

impl HostSettingsRoutes {
    async fn local(&self, channel: &str, payload: Option<Value>) -> Result<Value, ServiceFailure> {
        let mut params = json!({ "serverId": codebot_host_admin::LOCAL_SERVER_ID });
        if let Some(payload) = payload {
            params["payload"] = payload;
        }
        self.admin.call(channel, &params).await.map_err(|failure: Failure| {
            if failure.invalid { ServiceFailure::Input(failure.message) } else { ServiceFailure::Failed(failure.message) }
        })
    }
}

impl TeamApiHostSettings for HostSettingsRoutes {
    fn has(&self, setting: HostSetting) -> bool {
        setting != HostSetting::VoiceModel || self.voice_model
    }

    fn get(&self, setting: HostSetting) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        let channel = match setting {
            HostSetting::Timezone => "host-admin:get-timezone",
            HostSetting::Personality => "host-admin:get-personality",
            HostSetting::TurnLimits => "host-admin:get-turn-limits",
            HostSetting::VoiceModel => "host-admin:get-voice-model",
            HostSetting::SignalHome => "host-admin:get-signal-home",
        };
        Box::pin(self.local(channel, None))
    }

    fn set(&self, setting: HostSetting, input: Option<Value>) -> BoxFuture<'_, Result<Value, ServiceFailure>> {
        let channel = match setting {
            HostSetting::Timezone => "host-admin:set-timezone",
            HostSetting::Personality => "host-admin:set-personality",
            HostSetting::TurnLimits => "host-admin:set-turn-limits",
            HostSetting::VoiceModel => "host-admin:change-voice-model",
            HostSetting::SignalHome => "host-admin:set-signal-home",
        };
        Box::pin(async move {
            match self.local(channel, input).await {
                // `SignalHomeUnknownError` is answered as a refused choice (400).
                Err(ServiceFailure::Failed(message)) if message == codebot_host_admin::texts::SIGNAL_HOME_UNKNOWN => {
                    Err(ServiceFailure::Input(message))
                }
                answer => answer,
            }
        })
    }
}


/// `admin.identity`: `updateIdentity` of the app's host (`parseHostIdentity` of the IPC inputs first).
pub struct HostIdentityRoutes(pub AppServices);

impl TeamApiHostIdentity for HostIdentityRoutes {
    fn update_identity(&self, input: Value) -> BoxFuture<'_, Result<(), ServiceFailure>> {
        Box::pin(async move {
            let parsed = codebot_host_admin::identity::parse_host_identity(Some(&input))
                .map_err(|failure| ServiceFailure::Input(failure.message))?;
            self.0.host().update_identity(parsed.to_host()).await.map_err(|error| ServiceFailure::Failed(error.message))?;
            Ok(())
        })
    }
}
