//! What the host events need from the rest of the app, as `HostEventsServiceOptions` and `WebhookRelayOptions` give
//! it in Electron (`application-services.ts`): the webhook routes of the database, the app's secret cipher, the
//! webhook part of the signal ingress, and the workflow webhooks. The routine records and the agent's API keys are
//! methods of the shared agent service (`codebot_app_services::AgentService`), the account's webhook routes methods
//! of the shared account (`CentralAuth`).
use std::sync::Arc;

use async_trait::async_trait;
use codebot_db::endpoints::MainDb;
use serde_json::{Value, json};

use crate::error::HostError;
use crate::ports::BoxFuture;

/// The app's secret cipher (`SecretCipher` of `provider-credential-store.ts`; `safeStorageCipher` with the text
/// `error.app.secretStorageUnavailable`).
pub trait SecretCipher: Send + Sync {
    /// `encrypt(text): Buffer`.
    fn encrypt(&self, plain: &str) -> Result<Vec<u8>, HostError>;
    /// `decrypt(Buffer): string`.
    fn decrypt(&self, sealed: &[u8]) -> Result<String, HostError>;
    /// `registerSecretValue(secret)` of `@codebot/logging`: every log line of the process hides the secret from now on
    /// (RP-017). The app's cipher registers it in the process-wide redaction list.
    fn register_secret(&self, _secret: &str) {}
}

/// `WebhookRouteStore` (`webhook-route-store.ts`): the webhook routes of agent routines, channel routines and
/// workflow triggers, the revoked routes, and the received deliveries. Every call is a synchronous store call in
/// Electron; a failure is the thrown error.
pub trait WebhookRoutes: Send + Sync {
    /// `find(routeId): WebhookRoute | null`.
    fn find(&self, route_id: &str) -> Result<Option<Value>, HostError>;
    /// `list(): WebhookRoute[]` (by route id).
    fn list(&self) -> Result<Vec<Value>, HostError>;
    /// `setUrl(routeId, url)`.
    fn set_url(&self, route_id: &str, url: Option<&str>) -> Result<(), HostError>;
    /// `replaceRouteId(routeId)`: the new route id (a random UUID), or none when no table has the route.
    fn replace_route_id(&self, route_id: &str) -> Result<Option<String>, HostError>;
    /// `rotateSecret(owner, routineId, secretCiphertext)` (`error.backend.routineGone` when no route changed).
    fn rotate_secret(&self, owner: &Value, routine_id: &str, secret_ciphertext: &str) -> Result<(), HostError>;
    /// `hasWorkflowRoute(workflowId, nodeId)`.
    fn has_workflow_route(&self, workflow_id: &str, node_id: &str) -> Result<bool, HostError>;
    /// `rotateWorkflowSecret(workflowId, nodeId, secretCiphertext)`: false when the node is no webhook trigger.
    fn rotate_workflow_secret(&self, workflow_id: &str, node_id: &str, secret_ciphertext: &str)
    -> Result<bool, HostError>;
    /// `pendingRevocations(): string[]`.
    fn pending_revocations(&self) -> Result<Vec<String>, HostError>;
    /// `clearRevocation(routeId)`.
    fn clear_revocation(&self, route_id: &str) -> Result<(), HostError>;
    /// `listReceipts(ownerKind, routineId, limit): EventActivity[]`.
    fn list_receipts(&self, owner_kind: &str, routine_id: &str, limit: u32) -> Result<Vec<Value>, HostError>;
}

/// The routes of the app's database (`codebot.db`): the `db:routines.route*` endpoints of [`MainDb`], which Electron
/// calls when the routines live in Rust (`routinesGoToRust`), with the ids and times that the TypeScript store adds.
pub struct DbWebhookRoutes {
    db: Arc<MainDb>,
}

impl DbWebhookRoutes {
    pub fn new(db: Arc<MainDb>) -> Self {
        Self { db }
    }

    fn call(&self, method: &str, input: Value) -> Result<Value, HostError> {
        self.db.call(&format!("db:routines.{method}"), &input).map_err(|error| HostError::plain(error.message))
    }
}

fn now_iso() -> String {
    crate::service::iso_of(now_ms()).unwrap_or_default()
}

/// `Date.now()`.
pub fn now_ms() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}

fn strings(value: Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.into_iter().filter_map(|item| item.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

fn values(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        _ => Vec::new(),
    }
}

impl WebhookRoutes for DbWebhookRoutes {
    fn find(&self, route_id: &str) -> Result<Option<Value>, HostError> {
        let found = self.call("routeFind", json!({ "routeId": route_id }))?;
        Ok(if found.is_null() { None } else { Some(found) })
    }

    fn list(&self) -> Result<Vec<Value>, HostError> {
        self.call("routeList", json!({})).map(values)
    }

    fn set_url(&self, route_id: &str, url: Option<&str>) -> Result<(), HostError> {
        self.call("routeSetUrl", json!({ "routeId": route_id, "url": url })).map(drop)
    }

    fn replace_route_id(&self, route_id: &str) -> Result<Option<String>, HostError> {
        let replacement = uuid::Uuid::new_v4().to_string();
        let replaced =
            self.call("routeReplaceId", json!({ "routeId": route_id, "replacement": replacement, "now": now_iso() }))?;
        Ok(replaced.as_str().map(str::to_string))
    }

    fn rotate_secret(&self, owner: &Value, routine_id: &str, secret_ciphertext: &str) -> Result<(), HostError> {
        self.call(
            "routeRotateSecret",
            json!({
                "kind": owner["kind"],
                "ownerId": owner["id"],
                "routineId": routine_id,
                "secretCiphertext": secret_ciphertext,
                "now": now_iso(),
            }),
        )
        .map(drop)
    }

    fn has_workflow_route(&self, workflow_id: &str, node_id: &str) -> Result<bool, HostError> {
        let known = self.call("routeHasWorkflow", json!({ "workflowId": workflow_id, "nodeId": node_id }))?;
        Ok(known.as_bool() == Some(true))
    }

    fn rotate_workflow_secret(
        &self,
        workflow_id: &str,
        node_id: &str,
        secret_ciphertext: &str,
    ) -> Result<bool, HostError> {
        let written = self.call(
            "routeRotateWorkflowSecret",
            json!({
                "workflowId": workflow_id,
                "nodeId": node_id,
                "routeId": uuid::Uuid::new_v4().to_string(),
                "secretCiphertext": secret_ciphertext,
                "now": now_iso(),
            }),
        )?;
        Ok(written.as_bool() == Some(true))
    }

    fn pending_revocations(&self) -> Result<Vec<String>, HostError> {
        self.call("routePendingRevocations", json!({})).map(strings)
    }

    fn clear_revocation(&self, route_id: &str) -> Result<(), HostError> {
        self.call("routeClearRevocation", json!({ "routeId": route_id })).map(drop)
    }

    fn list_receipts(&self, owner_kind: &str, routine_id: &str, limit: u32) -> Result<Vec<Value>, HostError> {
        self.call("routeListReceipts", json!({ "ownerKind": owner_kind, "routineId": routine_id, "limit": limit }))
            .map(values)
    }
}

/// A webhook delivery of the signal service (`WebhookIngressDelivery` of `signal-ingress.ts`).
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookDelivery {
    pub route_id: String,
    pub delivery_id: String,
    pub timestamp: String,
    pub signature: String,
    pub body: Vec<u8>,
    /// `standard-webhooks` when the relay sent that format (`STANDARD_WEBHOOKS_FORMAT`).
    pub format: Option<String>,
}

/// Takes the webhook deliveries (`handleWebhooks`): the answer is the HTTP status for the relay.
pub type WebhookHandler = Arc<dyn Fn(WebhookDelivery) -> BoxFuture<'static, u16> + Send + Sync>;

/// The webhook part of the app's signal ingress (`SignalIngress` of `signal-ingress.ts`).
pub trait WebhookIngress: Send + Sync {
    /// `webhookReady()`: the webhook route of the socket is ready.
    fn webhook_ready(&self) -> bool;
    /// `acquireWebhooks()`: holds the webhook route open; the returned release lets it go.
    fn acquire_webhooks(&self) -> Box<dyn FnOnce() + Send>;
    /// `reconnect()`.
    fn reconnect(&self);
    /// `handleWebhooks(handler | null)`.
    fn handle_webhooks(&self, handler: Option<WebhookHandler>);
}

/// An app without a signal ingress: the webhook route is never ready.
pub struct NoIngress;

impl WebhookIngress for NoIngress {
    fn webhook_ready(&self) -> bool {
        false
    }
    fn acquire_webhooks(&self) -> Box<dyn FnOnce() + Send> {
        Box::new(|| {})
    }
    fn reconnect(&self) {}
    fn handle_webhooks(&self, _handler: Option<WebhookHandler>) {}
}

/// A webhook delivery of a workflow trigger (`WorkflowWebhookDelivery`): `{ workflowId, nodeId, event }`.
/// The workflows (`HostWorkflowWebhooks`: `workflowRuntime.receiveWebhook`, `service.notifyWorkflowsChanged`).
#[async_trait]
pub trait WorkflowWebhooks: Send + Sync {
    /// `receive(delivery): WorkflowWebhookResult` (`{ kind: "started" | "ignored" | "duplicate" | "gone" | ... }`).
    async fn receive(&self, delivery: Value) -> Result<Value, HostError>;
    /// `changed(workflowId)`.
    fn changed(&self, workflow_id: &str);
}
