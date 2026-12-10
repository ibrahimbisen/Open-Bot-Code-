//! The account of the relay socket (`SignalIngress` options in `application-services.ts`, `relayAccount()` of
//! `signal-ingress.ts`): the host, its tickets and routes from the account, the ingress queue key from the app data
//! folder, and the proxy.
use async_trait::async_trait;
use codebot_messaging::relay::account::{Bootstrap, HostAccess, RelayAccount, RouteTicket};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};
use tokio::sync::OnceCell;

use crate::bindings::Bindings;
use crate::credentials::{SecretSink, SharedCipher};
use crate::error::AppError;
use crate::github::GitHubRelay;
use crate::queue_key::{self, INGRESS_QUEUE_KEY_FILE, QueueKey};

pub(crate) struct AppRelayAccount {
    bindings: Arc<Bindings>,
    key_path: PathBuf,
    cipher: SharedCipher,
    secrets: Option<SecretSink>,
    /// `Effect.cached(options.queueKey())`: loaded (or made) once.
    queue_key: OnceCell<Option<QueueKey>>,
    /// `issueGitHubRoute: (hostId) => githubRelay.issueRoute(hostId)` (set once the relay exists).
    github: Arc<OnceLock<Weak<GitHubRelay>>>,
}

fn text(error: AppError) -> String {
    error.message
}

/// `decodeLinkedRoute`: `{ ticket, ids }` (`ids` absent or null: every id is linked).
fn route_ticket(value: Value) -> Result<RouteTicket, String> {
    serde_json::from_value(value).map_err(|error| format!("Invalid route ticket: {error}"))
}

fn ticket_text(value: Value) -> Result<String, String> {
    match value {
        Value::String(ticket) => Ok(ticket),
        Value::Object(record) => match record.get("ticket") {
            Some(Value::String(ticket)) => Ok(ticket.clone()),
            _ => Err("Invalid route ticket: ticket must be a string.".to_owned()),
        },
        _ => Err("Invalid route ticket.".to_owned()),
    }
}

impl AppRelayAccount {
    pub(crate) fn new(
        bindings: Arc<Bindings>,
        user_data: PathBuf,
        cipher: SharedCipher,
        secrets: Option<SecretSink>,
        github: Arc<OnceLock<Weak<GitHubRelay>>>,
    ) -> Self {
        Self {
            bindings,
            key_path: user_data.join(INGRESS_QUEUE_KEY_FILE),
            cipher,
            secrets,
            queue_key: OnceCell::new(),
            github,
        }
    }

    async fn key(&self) -> Option<&QueueKey> {
        self.queue_key
            .get_or_init(|| async {
                let path = self.key_path.clone();
                let cipher = Arc::clone(&self.cipher);
                let secrets = self.secrets.clone();
                tokio::task::spawn_blocking(move || queue_key::load(&path, &cipher, &secrets)).await.ok().flatten()
            })
            .await
            .as_ref()
    }
}

#[async_trait]
impl RelayAccount for AppRelayAccount {
    async fn host(&self) -> Result<HostAccess, String> {
        Ok(HostAccess { host_id: self.bindings.host_id().await, signed_in: self.bindings.signed_in().await })
    }

    async fn ticket(&self, host_id: &str) -> Result<Bootstrap, String> {
        let ticket = self.bindings.remote_host_ticket(host_id).await.map_err(text)?;
        serde_json::from_value(ticket).map_err(|error| format!("Invalid remote host ticket: {error}"))
    }

    async fn slack_route(&self, host_id: &str) -> Result<RouteTicket, String> {
        route_ticket(self.bindings.route("slack", host_id).await.map_err(text)?)
    }

    async fn discord_route(&self, host_id: &str) -> Result<String, String> {
        ticket_text(self.bindings.route("discord", host_id).await.map_err(text)?)
    }

    async fn webhook_route(&self, host_id: &str) -> Result<String, String> {
        ticket_text(self.bindings.route("webhook", host_id).await.map_err(text)?)
    }

    async fn github_route(&self, host_id: &str) -> Result<String, String> {
        let Some(github) = self.github.get().and_then(Weak::upgrade) else {
            return Err(crate::github::GITHUB_NOT_CONNECTED.to_owned());
        };
        github.issue_route(host_id).await.map_err(text)
    }

    async fn telegram_route(&self, host_id: &str) -> Option<RouteTicket> {
        match self.bindings.route("telegram", host_id).await.map_err(text).and_then(route_ticket) {
            Ok(route) => Some(route),
            Err(_) => {
                tracing::warn!("The Telegram route ticket is not available. The socket opens again later for Telegram.");
                None
            }
        }
    }

    async fn queue_key(&self) -> Option<String> {
        self.key().await.map(|key| key.public_key.clone())
    }

    async fn open_queued(&self, host_id: &str, sealed: &str) -> Option<Value> {
        self.key().await?.open(host_id, sealed)
    }

    /// Electron's `session.resolveProxy`: the app without Chromium has no proxy rules, so the socket goes `DIRECT`
    /// (what the TypeScript ingress uses when it cannot read them).
    async fn resolve_proxy(&self, _url: &str) -> String {
        "DIRECT".to_owned()
    }
}
