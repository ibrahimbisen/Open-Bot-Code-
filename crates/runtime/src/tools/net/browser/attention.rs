//! [`BrowserAttention`] over the RT-A2 attention registry (`attention_approvals::registry`): the takeovers
//! (`surfaceBrowserTakeover`), the Vault flows and the Vault card fill approvals.
//!
//! The registry is synchronous over its ports, and the wiring owns it: the [`AttentionCell`] lends the registry and its
//! ports for one step at a time. A takeover that waits for the user is a queued call ([`TakeoverAnswer::Waiting`]); a
//! held card fill approval is decided later. Whoever drives the registry (answers, timers, releases) hands the ended
//! takeover calls (`take_takeover_results`) and the decided approvals (`take_decisions`) to
//! [`RegistryAttention::deliver_takeover_results`] and [`RegistryAttention::deliver_decisions`]; the steps of this
//! module hand over their own. A dropped takeover wait (the call was interrupted) runs `interrupt_takeover_call`.
//!
//! Order: the TS resumes a held card fill inside the decision (`ApprovalPorts::tool_decided`); here the approval of the
//! card fill (`vaultItems.approveCardFill`) is recorded when the decision is delivered, after the answer step.
use super::router::{BrowserAttention, CardVault, RequestedByPerson};
use crate::attention_approvals::registry::{AttentionPorts, AttentionRegistry, TakeoverAnswer};
use crate::attention_approvals::vault::{CardFillStart, card_fill_approve_finish};
use crate::attention_approvals::{ApprovalFailure, Decision};
use crate::attention_prompts::browser_takeover_error;
use crate::tools::ToolError;
use crate::tools::net::BoxFuture;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Where the wiring keeps the attention registry and its ports.
pub trait AttentionCell: Send + Sync {
    /// Runs `f` once with the registry and its ports, one caller at a time.
    fn with_registry(&self, f: &mut dyn FnMut(&mut AttentionRegistry, &mut dyn AttentionPorts));
}

/// The Vault reads of a card fill (`vaultItems.cardSecret`, `vaultItems.cardFillApproved`).
pub trait VaultCards: Send + Sync {
    fn card_secret(&self, card_id: &str, agent_id: &str) -> Option<Value>;
    fn card_fill_approved(&self, card_id: &str, page: &str, frames: &[String]) -> bool;
}

fn failure(error: ApprovalFailure) -> ToolError {
    // Every attention failure is an `Error` (or wraps one) in the TS: `String(cause)` is `Error: <message>`.
    ToolError::failed(error.message())
}

/// The calls that wait for the registry: takeover calls by call id, card fill approvals by request id. A result that
/// comes before its waiter is kept for it.
#[derive(Default)]
pub struct Waiters {
    takeovers: Mutex<WaitMap<u64, Value>>,
    approvals: Mutex<WaitMap<String, String>>,
}

struct WaitMap<K, V> {
    waiting: HashMap<K, oneshot::Sender<V>>,
    early: HashMap<K, V>,
}

impl<K, V> Default for WaitMap<K, V> {
    fn default() -> Self {
        Self {
            waiting: HashMap::new(),
            early: HashMap::new(),
        }
    }
}

impl<K: std::hash::Hash + Eq, V> WaitMap<K, V> {
    fn wait(&mut self, key: K) -> oneshot::Receiver<V> {
        let (sender, receiver) = oneshot::channel();
        match self.early.remove(&key) {
            Some(value) => {
                let _ = sender.send(value);
            }
            None => {
                self.waiting.insert(key, sender);
            }
        }
        receiver
    }

    fn deliver(&mut self, key: K, value: V) {
        match self.waiting.remove(&key) {
            Some(sender) => {
                let _ = sender.send(value);
            }
            None => {
                self.early.insert(key, value);
            }
        }
    }

    fn forget(&mut self, key: &K) {
        self.waiting.remove(key);
        self.early.remove(key);
    }
}

impl Waiters {
    /// Waits for the result of a takeover call.
    pub fn takeover(&self, call_id: u64) -> oneshot::Receiver<Value> {
        lock(&self.takeovers).wait(call_id)
    }

    pub fn deliver_takeover(&self, call_id: u64, result: Value) {
        lock(&self.takeovers).deliver(call_id, result);
    }

    fn forget_takeover(&self, call_id: u64) {
        lock(&self.takeovers).forget(&call_id);
    }

    /// Waits for the decision of the held approval of this request.
    pub fn approval(&self, request_id: &Value) -> oneshot::Receiver<String> {
        lock(&self.approvals).wait(request_id.to_string())
    }

    /// Hands a decision to a card fill that waits for it; the decisions of other approvals are left alone.
    pub fn deliver_decision(&self, decision: &Decision) {
        let mut approvals = lock(&self.approvals);
        let key = decision.request_id.to_string();
        if let Some(sender) = approvals.waiting.remove(&key) {
            let _ = sender.send(decision.decision.clone());
        }
    }

    fn forget_approval(&self, request_id: &Value) {
        lock(&self.approvals).forget(&request_id.to_string());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// [`BrowserAttention`] over the registry of an [`AttentionCell`].
pub struct RegistryAttention {
    cell: Arc<dyn AttentionCell>,
    vault: Option<Arc<dyn VaultCards>>,
    waiters: Arc<Waiters>,
}

impl RegistryAttention {
    /// `vault` is `None` when the app has no Vault (`vaultItems` is null: no card fills).
    pub fn new(cell: Arc<dyn AttentionCell>, vault: Option<Arc<dyn VaultCards>>) -> Self {
        Self {
            cell,
            vault,
            waiters: Arc::new(Waiters::default()),
        }
    }

    /// The ended takeover calls of `registry.take_takeover_results()`.
    pub fn deliver_takeover_results(&self, results: Vec<(u64, Value)>) {
        for (call_id, result) in results {
            self.waiters.deliver_takeover(call_id, result);
        }
    }

    /// The decided approvals of `registry.take_decisions()` (the ones that no card fill waits for are ignored).
    pub fn deliver_decisions(&self, decisions: &[Decision]) {
        for decision in decisions {
            self.waiters.deliver_decision(decision);
        }
    }

    /// One registry step; the takeover calls that it ended are delivered.
    fn step<R>(
        &self,
        mut f: impl FnMut(&mut AttentionRegistry, &mut dyn AttentionPorts) -> R,
    ) -> Option<R> {
        let mut out = None;
        let mut ended = Vec::new();
        self.cell.with_registry(&mut |registry, ports| {
            out = Some(f(registry, ports));
            ended = registry.take_takeover_results();
        });
        self.deliver_takeover_results(ended);
        out
    }

    fn defect() -> ToolError {
        ToolError::failed("The attention registry is unavailable.")
    }
}

/// Runs `interrupt_takeover_call` when a takeover wait is dropped before its result.
struct TakeoverGuard<'a> {
    attention: &'a RegistryAttention,
    call_id: u64,
    armed: bool,
}

impl Drop for TakeoverGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.attention.waiters.forget_takeover(self.call_id);
            let call_id = self.call_id;
            self.attention
                .step(|registry, ports| registry.interrupt_takeover_call(ports, call_id));
        }
    }
}

impl BrowserAttention for RegistryAttention {
    fn browser_takeover_blocks(
        &self,
        agent_id: &str,
        thread_id: &str,
        tab_id: Option<&str>,
    ) -> bool {
        self.step(|registry, _| registry.browser_takeover_blocks(agent_id, thread_id, tab_id))
            .unwrap_or(false)
    }

    fn surface_browser_takeover<'a>(
        &'a self,
        client: &'a str,
        request: &'a Value,
    ) -> BoxFuture<'a, Value> {
        Box::pin(async move {
            match self
                .step(|registry, ports| registry.surface_browser_takeover(ports, client, request))
            {
                Some(TakeoverAnswer::Done(result)) => result,
                Some(TakeoverAnswer::Waiting(call_id)) => {
                    let receiver = self.waiters.takeover(call_id);
                    let mut guard = TakeoverGuard {
                        attention: self,
                        call_id,
                        armed: true,
                    };
                    let result = receiver.await;
                    guard.armed = false;
                    result.unwrap_or_else(|_| browser_takeover_error(None))
                }
                None => browser_takeover_error(None),
            }
        })
    }

    fn request_vault_item<'a>(
        &'a self,
        client: &'a str,
        request: &'a Value,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<Option<Value>, ToolError>> {
        Box::pin(async move {
            self.step(|registry, ports| registry.request_vault_item(ports, client, request, params))
                .ok_or_else(Self::defect)?
                .map_err(failure)
        })
    }

    fn list_vault_logins<'a>(
        &'a self,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            self.step(|registry, ports| registry.list_vault_logins(ports, params))
                .ok_or_else(Self::defect)?
                .map_err(failure)
        })
    }

    fn list_vault_items<'a>(
        &'a self,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            self.step(|registry, ports| registry.list_vault_items(ports, params))
                .ok_or_else(Self::defect)?
                .map_err(failure)
        })
    }

    fn save_vault_item<'a>(
        &'a self,
        params: &'a Value,
        requested_by_person: RequestedByPerson<'a>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            self.step(|registry, ports| {
                registry.save_vault_item(ports, params, &mut || requested_by_person())
            })
            .ok_or_else(Self::defect)?
            .map_err(failure)
        })
    }

    fn delete_vault_item<'a>(
        &'a self,
        params: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            self.step(|registry, ports| registry.delete_vault_item(ports, params))
                .ok_or_else(Self::defect)?
                .map_err(failure)
        })
    }

    fn card_vault(
        &self,
        client: &str,
        request: &Value,
        params: &Value,
        cancel: &CancellationToken,
    ) -> Option<Arc<dyn CardVault>> {
        let vault = self.vault.clone()?;
        let agent_id = params
            .get("ownerAgentId")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty())?
            .to_string();
        Some(Arc::new(RegistryCardVault {
            cell: self.cell.clone(),
            waiters: self.waiters.clone(),
            vault,
            agent_id,
            client: client.to_string(),
            request: request.clone(),
            params: params.clone(),
            cancel: cancel.clone(),
        }))
    }
}

/// `cardVault(client, request, params)` of the registry.
struct RegistryCardVault {
    cell: Arc<dyn AttentionCell>,
    waiters: Arc<Waiters>,
    vault: Arc<dyn VaultCards>,
    agent_id: String,
    client: String,
    request: Value,
    params: Value,
    cancel: CancellationToken,
}

impl RegistryCardVault {
    fn finish(
        &self,
        decision: &str,
        card_id: &str,
        page: &str,
        frames: &[String],
    ) -> Result<bool, ToolError> {
        let mut out = None;
        self.cell.with_registry(&mut |_, ports| {
            out = Some(card_fill_approve_finish(
                ports, decision, card_id, page, frames,
            ))
        });
        out.ok_or_else(RegistryAttention::defect)?
            .map_err(|error| ToolError::failed(error.message))
    }
}

/// Forgets the approval wait of a dropped `approve`.
struct ApprovalGuard<'a> {
    waiters: &'a Waiters,
    request_id: &'a Value,
    armed: bool,
}

impl Drop for ApprovalGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.waiters.forget_approval(self.request_id);
        }
    }
}

impl CardVault for RegistryCardVault {
    fn secret(&self, card_id: &str) -> Option<Value> {
        self.vault.card_secret(card_id, &self.agent_id)
    }

    fn approved(&self, card_id: &str, page: &str, frames: &[String]) -> bool {
        self.vault.card_fill_approved(card_id, page, frames)
    }

    fn approve<'a>(
        &'a self,
        card_id: &'a str,
        page: &'a str,
        frames: &'a [String],
    ) -> BoxFuture<'a, Result<bool, ToolError>> {
        Box::pin(async move {
            let request_id = &self.request["id"];
            // Wait first, so that a decision that comes within the start step is not lost.
            let receiver = self.waiters.approval(request_id);
            let mut guard = ApprovalGuard {
                waiters: &self.waiters,
                request_id,
                armed: true,
            };
            let mut start = None;
            let aborted = self.cancel.is_cancelled();
            self.cell.with_registry(&mut |registry, ports| {
                start = Some(registry.card_fill_approve_start(
                    ports,
                    &self.client,
                    &self.request,
                    aborted,
                    &self.params,
                    card_id,
                    page,
                    frames,
                ));
            });
            let decision = match start
                .ok_or_else(RegistryAttention::defect)?
                .map_err(failure)?
            {
                CardFillStart::NoVault | CardFillStart::Refused => return Ok(false),
                CardFillStart::Decided(decision) => decision,
                CardFillStart::Waiting => match receiver.await {
                    Ok(decision) => decision,
                    Err(_) => return Ok(false),
                },
            };
            guard.armed = false;
            self.waiters.forget_approval(request_id);
            self.finish(&decision, card_id, page, frames)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn takeover_results_reach_their_waiters_in_any_order() {
        let waiters = Waiters::default();
        waiters.deliver_takeover(2, json!("early"));
        let first = waiters.takeover(1);
        let second = waiters.takeover(2);
        waiters.deliver_takeover(1, json!("late"));
        assert_eq!(first.await.unwrap(), json!("late"));
        assert_eq!(second.await.unwrap(), json!("early"));
        let dropped = waiters.takeover(3);
        waiters.forget_takeover(3);
        assert!(dropped.await.is_err());
    }

    #[tokio::test]
    async fn decisions_go_only_to_waiting_card_fills() {
        let waiters = Waiters::default();
        let decision = |id: Value, text: &str| Decision {
            request_id: id,
            decision: text.into(),
            phone: None,
        };
        // Nobody waits: the decision is not kept (another approval of the registry).
        waiters.deliver_decision(&decision(json!(7), "accept"));
        let waiting = waiters.approval(&json!("r-1"));
        waiters.deliver_decision(&decision(json!(7), "decline"));
        waiters.deliver_decision(&decision(json!("r-1"), "accept"));
        assert_eq!(waiting.await.unwrap(), "accept");
        let other = waiters.approval(&json!(7));
        waiters.forget_approval(&json!(7));
        assert!(other.await.is_err());
    }
}
