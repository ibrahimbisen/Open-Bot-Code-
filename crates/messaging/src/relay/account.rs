//! What the relay ingress needs from the signed-in account (`SignalIngressOptions` of `signal-ingress.ts`). The
//! account, its tickets, the ingress queue key and the proxy settings stay in the app (TypeScript): the app answers
//! these over the bridge (`service::bridge::BridgePorts`).
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The host this computer is, and whether somebody is signed in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostAccess {
    pub host_id: Option<String>,
    pub signed_in: bool,
}

/// The ticket that opens the socket, and the socket's address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub ticket: String,
    pub signal_url: String,
}

/// A route ticket with the ids it links (`None`: the account sent no list, so every id is linked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTicket {
    pub ticket: String,
    #[serde(default)]
    pub ids: Option<Vec<String>>,
}

/// The account calls of the ingress. Errors are texts for the log; the ingress only needs to know a call failed.
#[async_trait]
pub trait RelayAccount: Send + Sync {
    /// `hostId()` and `signedIn()`.
    async fn host(&self) -> Result<HostAccess, String>;
    /// `issueTicket`.
    async fn ticket(&self, host_id: &str) -> Result<Bootstrap, String>;
    /// `issueSlackRoute`.
    async fn slack_route(&self, host_id: &str) -> Result<RouteTicket, String>;
    /// `issueDiscordRoute`.
    async fn discord_route(&self, host_id: &str) -> Result<String, String>;
    /// `issueWebhookRoute`: the ticket of this host's webhook routes.
    async fn webhook_route(&self, host_id: &str) -> Result<String, String>;
    /// `issueGitHubRoute`: the ticket of the GitHub repositories this host follows.
    async fn github_route(&self, host_id: &str) -> Result<String, String>;
    /// `issueTelegramRoute`. `None` when the account has none now: the socket opens without Telegram and tries
    /// again later.
    async fn telegram_route(&self, host_id: &str) -> Option<RouteTicket>;
    /// The public half of the ingress queue key (`queueKey().publicKey`), when the app has one.
    async fn queue_key(&self) -> Option<String>;
    /// Opens a sealed queued delivery with the private half of the queue key (`openQueuedDelivery`). `None` when it
    /// cannot be opened. The answer is the delivery frame, checked again by the ingress.
    async fn open_queued(&self, host_id: &str, sealed: &str) -> Option<Value>;
    /// Chromium's proxy rules for an `http(s)` address (`resolveProxy`); `DIRECT` when unknown.
    async fn resolve_proxy(&self, url: &str) -> String;
}
