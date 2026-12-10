//! `WebhookRelay` (`src/main/webhook-relay.ts`): the public webhook routes of this host on the signal service. A route
//! is registered with the account (the host's machine token), and its public address is the signal service's
//! `/v1/webhooks/<routeId>` (the origin of the host's signal ticket). The deliveries come over the signal ingress.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use codebot_app_services::AppServices;

use super::ports::WebhookIngress;
use crate::error::HostError;
use crate::service::{HostService, from_service};

/// `WEBHOOK_EVENTS_PATH` (`signal-protocol/webhook-route.ts`).
pub const WEBHOOK_EVENTS_PATH: &str = "/v1/webhooks";

/// A failed route registration: `WebhookRouteConflict` (another host holds the route id) or the account's failure.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteFailure {
    Conflict,
    Failed(HostError),
}

/// `HostWebhookRelay` (`host-events-service.ts`).
#[async_trait]
pub trait HostWebhookRelay: Send + Sync {
    /// `connected()`.
    fn connected(&self) -> bool;
    /// `setEnabled(enabled)`.
    fn set_enabled(&self, enabled: bool);
    /// `setAccountActive(active)`.
    fn set_account_active(&self, active: bool);
    /// `refresh()`.
    fn refresh(&self);
    /// `ensureHost()`: never fails.
    async fn ensure_host(&self);
    /// `registerRoute(routeId)`: the public address of the route.
    async fn register_route(&self, route_id: &str) -> Result<String, RouteFailure>;
    /// `revokeRoute(routeId)`.
    async fn revoke_route(&self, route_id: &str) -> Result<(), HostError>;
}

struct State {
    release: Option<Box<dyn FnOnce() + Send>>,
    /// `#publicOrigin`: `{ hostId, url }`.
    public_origin: Option<(String, String)>,
}

/// The relay of the app: the account of the shared services, the host's identity and registration, and the signal
/// ingress.
pub struct WebhookRelay {
    services: AppServices,
    host: Arc<HostService>,
    ingress: Arc<dyn WebhookIngress>,
    state: Mutex<State>,
}

/// `isRouteConflict`: the `AuthApiError` code `webhook_route_conflict` (the account's reference
/// `http/<status>/webhook_route_conflict`).
fn is_route_conflict(error: &HostError) -> bool {
    error.code.as_deref() == Some("webhook_route_conflict")
}

impl WebhookRelay {
    pub fn new(services: AppServices, host: Arc<HostService>, ingress: Arc<dyn WebhookIngress>) -> Self {
        Self { services, host, ingress, state: Mutex::new(State { release: None, public_origin: None }) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `hostId()`: the server id of the team identity.
    fn host_id(&self) -> Option<String> {
        self.host.store().lock().identity().map(|identity| identity.server_id)
    }

    /// `#host()`: the host id, else `error.backend.webhookRouteUnavailable`.
    fn require_host(&self) -> Result<String, HostError> {
        self.host_id().ok_or_else(|| HostError::text("error.backend.webhookRouteUnavailable"))
    }

    /// `stop()`: lets the webhook route go and drops the delivery handler.
    pub fn stop(&self) {
        self.set_enabled(false);
        self.ingress.handle_webhooks(None);
    }

    /// `signalIngress.reconnect()`: the signal ingress socket opens again (a new host credential).
    pub fn reconnect_ingress(&self) {
        self.ingress.reconnect();
    }

    /// The public address of the webhook routes from a signal ticket's `signalUrl` (`ws:` becomes `http:`, any other
    /// scheme `https:`; path `/v1/webhooks`; no query or fragment), as WHATWG `URL` writes it.
    pub fn public_origin(signal_url: &str) -> Result<String, HostError> {
        let mut url = url::Url::parse(signal_url).map_err(|_| HostError::type_error("Invalid URL"))?;
        let scheme = if url.scheme() == "ws" { "http" } else { "https" };
        // As `url.protocol = ...`, a change that the URL rules refuse (a non-special scheme) keeps the old scheme.
        let _ = url.set_scheme(scheme);
        url.set_path(WEBHOOK_EVENTS_PATH);
        url.set_query(None);
        url.set_fragment(None);
        Ok(url.to_string())
    }
}

/// `encodeURIComponent`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[async_trait]
impl HostWebhookRelay for WebhookRelay {
    fn connected(&self) -> bool {
        self.ingress.webhook_ready()
    }

    fn set_enabled(&self, enabled: bool) {
        let mut state = self.state();
        if enabled && state.release.is_none() {
            state.release = Some(self.ingress.acquire_webhooks());
        } else if !enabled && let Some(release) = state.release.take() {
            drop(state);
            release();
        }
    }

    fn set_account_active(&self, active: bool) {
        if self.state().release.is_some() {
            self.ingress.reconnect();
        }
        if !active {
            self.set_enabled(false);
        }
    }

    fn refresh(&self) {
        if self.state().release.is_some() {
            self.ingress.reconnect();
        }
    }

    /// `ensureHost` of `application-services.ts`: a host with an identity and a machine token is ready; else
    /// `host.register()`, whose failure is only logged.
    async fn ensure_host(&self) {
        if let Some(host_id) = self.host_id()
            && self.services.account().host_site_credential(&host_id).await.is_some()
        {
            return;
        }
        if let Err(error) = self.host.register().await {
            tracing::warn!(error = %error, "This host could not be registered for webhooks.");
        }
    }

    async fn register_route(&self, route_id: &str) -> Result<String, RouteFailure> {
        let host_id = self.require_host().map_err(RouteFailure::Failed)?;
        let account = self.services.account();
        account.register_webhook_route(&host_id, route_id).await.map_err(|error| {
            let error = from_service(error);
            if is_route_conflict(&error) { RouteFailure::Conflict } else { RouteFailure::Failed(error) }
        })?;
        let known = self.state().public_origin.as_ref().is_some_and(|(id, _)| *id == host_id);
        if !known {
            let ticket = account
                .issue_remote_host_ticket(&host_id, None)
                .await
                .map_err(|error| RouteFailure::Failed(from_service(error)))?;
            let signal_url = ticket.get("signalUrl").and_then(|url| url.as_str()).unwrap_or_default();
            let origin = Self::public_origin(signal_url).map_err(RouteFailure::Failed)?;
            self.state().public_origin = Some((host_id, origin));
        }
        let origin = self.state().public_origin.as_ref().map(|(_, url)| url.clone()).unwrap_or_default();
        Ok(format!("{origin}/{}", encode_uri_component(route_id)))
    }

    async fn revoke_route(&self, route_id: &str) -> Result<(), HostError> {
        let host_id = self.require_host()?;
        self.services.account().revoke_webhook_route(&host_id, route_id).await.map_err(from_service)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_origin_is_the_signal_address_on_http() {
        assert_eq!(
            WebhookRelay::public_origin("wss://signal.example.com/v2/signal?ticket=x#y").unwrap(),
            "https://signal.example.com/v1/webhooks"
        );
        assert_eq!(
            WebhookRelay::public_origin("ws://127.0.0.1:8787/signal").unwrap(),
            "http://127.0.0.1:8787/v1/webhooks"
        );
        assert_eq!(WebhookRelay::public_origin("not a url").unwrap_err().message, "Invalid URL");
        assert_eq!(encode_uri_component("a b/c-d_e.f"), "a%20b%2Fc-d_e.f");
    }
}
