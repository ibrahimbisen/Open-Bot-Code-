//! [`BrowserAttention`] over the RT-A2 attention registry (`attention_approvals::registry`): the takeovers
//! (`surfaceBrowserTakeover`), the Vault flows and the Vault card fill approvals.
//!
//! The registry is synchronous over its ports, and the wiring owns it: the [`AttentionCell`] lends the registry and its
//! ports for one step at a time. A takeover that waits for the user is a queued call ([`TakeoverAnswer::Waiting`]):
//! whoever drives the registry (answers, timers, releases) hands the ended takeover calls (`take_takeover_results`) to
//! [`RegistryAttention::deliver_takeover_results`]; the steps of this module hand over their own. A dropped takeover
//! wait (the call was interrupted) runs `interrupt_takeover_call`.
//!
//! Card fills go on where the TS goes on: a held card fill approval resumes inside the decision (`pending.decide`),
//! before the registry ends that step. The wiring's ports keep the held fills ([`CardFills`]): their
//! `ApprovalPorts::tool_decided` runs [`CardFills::decided`], which records an accepted fill in the Vault
//! (`vaultItems.approveCardFill`) and answers a refused one right there, and their `ApprovalPorts::emit` runs
//! [`CardFills::emitted`] (a newly held approval with the request id of a held fill replaces it, as `#approvals.set`
//! does). The abort of a request is [`RegistryAttention::abort_request`]. `docs/rust-migration/status/rt-net.md` has the
//! full order and the recorded TS races (`tests/browser_card_fill.rs`).
use super::router::{
    AbortCourse, ApproveAnswer, BrowserAttention, CardVault, RequestedByPerson,
};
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

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The takeover calls that wait for the registry, by call id. A result that comes before its waiter is kept for it.
#[derive(Default)]
struct Waiters {
    takeovers: Mutex<WaitMap>,
}

#[derive(Default)]
struct WaitMap {
    waiting: HashMap<u64, oneshot::Sender<Value>>,
    early: HashMap<u64, Value>,
}

impl Waiters {
    fn takeover(&self, call_id: u64) -> oneshot::Receiver<Value> {
        let (sender, receiver) = oneshot::channel();
        let mut map = lock(&self.takeovers);
        match map.early.remove(&call_id) {
            Some(value) => {
                let _ = sender.send(value);
            }
            None => {
                map.waiting.insert(call_id, sender);
            }
        }
        receiver
    }

    fn deliver_takeover(&self, call_id: u64, result: Value) {
        let mut map = lock(&self.takeovers);
        match map.waiting.remove(&call_id) {
            Some(sender) => {
                let _ = sender.send(result);
            }
            None => {
                map.early.insert(call_id, result);
            }
        }
    }

    fn forget_takeover(&self, call_id: u64) {
        let mut map = lock(&self.takeovers);
        map.waiting.remove(&call_id);
        map.early.remove(&call_id);
    }
}

/// The wiring's registry, and the takeover calls that wait for it.
struct Shared {
    cell: Arc<dyn AttentionCell>,
    waiters: Waiters,
}

impl Shared {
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
        for (call_id, result) in ended {
            self.waiters.deliver_takeover(call_id, result);
        }
        out
    }
}

/// The held card fill approvals, by the request id of their approval (the registry keys its approvals by request id
/// alone, as the TS `#approvals` map does). The wiring's ports keep a clone of the one given to
/// [`RegistryAttention::new`], and run:
/// - [`CardFills::decided`] in `ApprovalPorts::tool_decided`;
/// - [`CardFills::emitted`] in `ApprovalPorts::emit`.
#[derive(Clone, Default)]
pub struct CardFills(Arc<Mutex<HashMap<String, HeldFill>>>);

/// A card fill whose approval waits for the owner.
struct HeldFill {
    card_id: String,
    page: String,
    frames: Vec<String>,
    approval: Arc<FillApproval>,
    /// The caller's answer (`approve_then`), taken by whoever gives it first.
    answer: Arc<Mutex<Option<ApproveAnswer>>>,
    /// Wakes the waiting `approve_then` with the outcome.
    outcome: oneshot::Sender<Result<bool, ToolError>>,
}

fn fill_key(request_id: &Value) -> String {
    // The JSON text keeps `7` and `"7"` apart, as the registry's `Value` keys do.
    request_id.to_string()
}

impl CardFills {
    /// For `ApprovalPorts::tool_decided`: the held approval of a card fill was decided (or cancelled). As the TS
    /// `approve` does once its approval resumes, an accepted fill records the approval (`vaultItems.approveCardFill`)
    /// right here, before the registry ends the step; a refused fill (another decision, or a failure of the Vault) is
    /// answered right here, where the TS fill fails. The decisions of other approvals are left alone.
    pub fn decided(&self, ports: &mut dyn AttentionPorts, decision: &Decision) {
        let held = lock(&self.0).remove(&fill_key(&decision.request_id));
        let Some(held) = held else {
            return;
        };
        let outcome = card_fill_approve_finish(
            ports,
            &decision.decision,
            &held.card_id,
            &held.page,
            &held.frames,
        )
        .map_err(|error| ToolError::failed(error.message));
        held.approval.settle(&outcome);
        if outcome != Ok(true) {
            let answer = lock(&held.answer).take();
            if let Some(answer) = answer {
                answer(outcome.clone());
            }
        }
        let _ = held.outcome.send(outcome);
    }

    /// For `ApprovalPorts::emit`: an `approval` event holds a new approval. One with the request id of a held card fill
    /// replaced the fill's approval (`#approvals.set`): the TS never resumes that fill, and no decision reaches it.
    pub fn emitted(&self, event: &Value) {
        if event.get("type").and_then(Value::as_str) != Some("approval") {
            return;
        }
        let Some(request_id) = event.get("approval").and_then(|a| a.get("requestId")) else {
            return;
        };
        // Dropping the hold drops its sender: the fill waits until it is interrupted.
        let replaced = lock(&self.0).remove(&fill_key(request_id));
        drop(replaced);
    }

    /// Holds a fill. One held with the same request id was replaced: it never goes on.
    fn hold(&self, request_id: &Value, held: HeldFill) {
        let replaced = lock(&self.0).insert(fill_key(request_id), held);
        drop(replaced);
    }

    /// Forgets the hold of an interrupted fill, unless another fill holds the request id now.
    fn forget(&self, request_id: &Value, approval: &Arc<FillApproval>) {
        let key = fill_key(request_id);
        let forgotten = {
            let mut fills = lock(&self.0);
            match fills.get(&key) {
                Some(held) if Arc::ptr_eq(&held.approval, approval) => fills.remove(&key),
                _ => None,
            }
        };
        drop(forgotten);
    }
}

/// How the card fill approval of one call ended, for an abort of the call.
struct FillApproval {
    /// `Some(aborted)`: the approval ended without a fill (refused, cancelled, or the Vault failed), and `aborted` is
    /// whether the request was aborted then.
    refused: Mutex<Option<bool>>,
    /// The request's token (`request.signal`).
    cancel: CancellationToken,
}

impl FillApproval {
    fn new(cancel: &CancellationToken) -> Self {
        Self {
            refused: Mutex::new(None),
            cancel: cancel.clone(),
        }
    }

    fn settle(&self, outcome: &Result<bool, ToolError>) {
        *lock(&self.refused) = (outcome != &Ok(true)).then(|| self.cancel.is_cancelled());
    }

    fn course(&self) -> AbortCourse {
        match *lock(&self.refused) {
            // `cancelRequest` (the abort) resumed the fill, which failed before the race saw the abort; or the fill
            // failed before the abort, and the TS answered then.
            Some(aborted) => AbortCourse::Finish { reply: !aborted },
            // No approval, an approval that waits (the abort's `cancelRequest` would have decided one of this call),
            // or an accepted fill: the abort interrupts the operation.
            None => AbortCourse::Interrupt,
        }
    }
}

/// [`BrowserAttention`] over the registry of an [`AttentionCell`].
pub struct RegistryAttention {
    shared: Arc<Shared>,
    vault: Option<Arc<dyn VaultCards>>,
    fills: CardFills,
}

impl RegistryAttention {
    /// `vault` is `None` when the app has no Vault (`vaultItems` is null: no card fills). `fills` are the held card
    /// fills of the wiring's ports (see [`CardFills`]).
    pub fn new(
        cell: Arc<dyn AttentionCell>,
        vault: Option<Arc<dyn VaultCards>>,
        fills: CardFills,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                cell,
                waiters: Waiters::default(),
            }),
            vault,
            fills,
        }
    }

    /// The ended takeover calls of `registry.take_takeover_results()`.
    pub fn deliver_takeover_results(&self, results: Vec<(u64, Value)>) {
        for (call_id, result) in results {
            self.shared.waiters.deliver_takeover(call_id, result);
        }
    }

    /// The abort of a request: `request.signal` aborts, and the TS `handle` runs its listener
    /// `attention.cancelRequest(client, request.id, providerStoppedWaiting)`. In one registry step, this cancels the
    /// request's token `cancel` (the TS sets `signal.aborted` before the listeners run), then cancels the request.
    /// Cancel the token of a running call only here: a held card fill approval that this step decides sees the abort,
    /// and a router that sees the abort finds its `cancelRequest` done.
    pub fn abort_request(
        &self,
        client: &str,
        request_id: &Value,
        cancel: &CancellationToken,
        provider_stopped_waiting: bool,
    ) {
        self.shared.step(|registry, ports| {
            cancel.cancel();
            registry.cancel_request(ports, client, request_id, provider_stopped_waiting);
        });
    }

    /// One registry step; the takeover calls that it ended are delivered.
    fn step<R>(
        &self,
        f: impl FnMut(&mut AttentionRegistry, &mut dyn AttentionPorts) -> R,
    ) -> Option<R> {
        self.shared.step(f)
    }

    fn defect() -> ToolError {
        ToolError::failed("The attention registry is unavailable.")
    }
}

/// Runs `interrupt_takeover_call` when a takeover wait is dropped before its result.
struct TakeoverGuard<'a> {
    shared: &'a Shared,
    call_id: u64,
    armed: bool,
}

impl Drop for TakeoverGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.shared.waiters.forget_takeover(self.call_id);
            let call_id = self.call_id;
            self.shared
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
                    let receiver = self.shared.waiters.takeover(call_id);
                    let mut guard = TakeoverGuard {
                        shared: &self.shared,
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
            shared: self.shared.clone(),
            fills: self.fills.clone(),
            vault,
            agent_id,
            client: client.to_string(),
            request: request.clone(),
            params: params.clone(),
            approval: Arc::new(FillApproval::new(cancel)),
        }))
    }
}

/// `cardVault(client, request, params)` of the registry.
struct RegistryCardVault {
    shared: Arc<Shared>,
    fills: CardFills,
    vault: Arc<dyn VaultCards>,
    agent_id: String,
    client: String,
    request: Value,
    params: Value,
    approval: Arc<FillApproval>,
}

/// The first step of an approval.
enum Started {
    Done(Result<bool, ToolError>),
    Waiting(oneshot::Receiver<Result<bool, ToolError>>),
}

/// Forgets the hold of a dropped `approve_then` (the call was interrupted while the approval waited).
struct ForgetGuard<'a> {
    fills: &'a CardFills,
    request_id: &'a Value,
    approval: &'a Arc<FillApproval>,
}

impl Drop for ForgetGuard<'_> {
    fn drop(&mut self) {
        self.fills.forget(self.request_id, self.approval);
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
            let (sender, receiver) = oneshot::channel();
            let answer: ApproveAnswer = Box::new(move |outcome| {
                let _ = sender.send(outcome);
            });
            self.approve_then(card_id, page, frames, answer).await;
            // `approve_then` ended: the answer was given.
            receiver
                .await
                .unwrap_or_else(|_| Err(RegistryAttention::defect()))
        })
    }

    fn approve_then<'a>(
        &'a self,
        card_id: &'a str,
        page: &'a str,
        frames: &'a [String],
        answer: ApproveAnswer,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let request_id = &self.request["id"];
            let answer = Arc::new(Mutex::new(Some(answer)));
            let started = self.shared.step(|registry, ports| {
                // `request.signal?.aborted`, read in the step: an abort is a registry step too (`abort_request`).
                let aborted = self.approval.cancel.is_cancelled();
                *lock(&self.approval.refused) = None;
                let start = registry.card_fill_approve_start(
                    ports,
                    &self.client,
                    &self.request,
                    aborted,
                    &self.params,
                    card_id,
                    page,
                    frames,
                );
                match start {
                    Err(error) => Started::Done(Err(failure(error))),
                    Ok(CardFillStart::NoVault | CardFillStart::Refused) => Started::Done(Ok(false)),
                    // Decided without asking (the request was aborted): the TS goes on at once.
                    Ok(CardFillStart::Decided(decision)) => Started::Done(
                        card_fill_approve_finish(ports, &decision, card_id, page, frames)
                            .map_err(|error| ToolError::failed(error.message)),
                    ),
                    Ok(CardFillStart::Waiting) => {
                        let (outcome, receiver) = oneshot::channel();
                        self.fills.hold(
                            request_id,
                            HeldFill {
                                card_id: card_id.to_string(),
                                page: page.to_string(),
                                frames: frames.to_vec(),
                                approval: self.approval.clone(),
                                answer: answer.clone(),
                                outcome,
                            },
                        );
                        Started::Waiting(receiver)
                    }
                }
            });
            let outcome = match started {
                None => Err(RegistryAttention::defect()),
                Some(Started::Done(outcome)) => outcome,
                Some(Started::Waiting(receiver)) => {
                    let _forget = ForgetGuard {
                        fills: &self.fills,
                        request_id,
                        approval: &self.approval,
                    };
                    match receiver.await {
                        Ok(outcome) => outcome,
                        // Another approval with this request id replaced the held one: the TS never resumes it.
                        Err(_) => std::future::pending::<Result<bool, ToolError>>().await,
                    }
                }
            };
            // An accepted fill (or one answered at once); a refused fill was answered in its decision.
            let answer = lock(&answer).take();
            if let Some(answer) = answer {
                answer(outcome);
            }
        })
    }

    fn on_abort(&self) -> AbortCourse {
        // In a registry step: the step of the abort (`abort_request`) has ended, and it decided a held approval of
        // this call.
        let mut course = AbortCourse::Interrupt;
        self.shared
            .cell
            .with_registry(&mut |_, _| course = self.approval.course());
        course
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

    fn held(
        approval: &Arc<FillApproval>,
    ) -> (HeldFill, oneshot::Receiver<Result<bool, ToolError>>) {
        let (outcome, receiver) = oneshot::channel();
        let fill = HeldFill {
            card_id: "card-1".into(),
            page: "https://shop.example".into(),
            frames: Vec::new(),
            approval: approval.clone(),
            answer: Arc::new(Mutex::new(None)),
            outcome,
        };
        (fill, receiver)
    }

    #[tokio::test]
    async fn held_fills_follow_the_approvals_of_the_registry() {
        let fills = CardFills::default();
        let token = CancellationToken::new();
        let count = |fills: &CardFills| lock(&fills.0).len();
        let first = Arc::new(FillApproval::new(&token));
        let second = Arc::new(FillApproval::new(&token));
        let (fill, first_outcome) = held(&first);
        fills.hold(&json!(7), fill);
        // Another fill holds the same request id: the first is never decided.
        let (fill, second_outcome) = held(&second);
        fills.hold(&json!(7), fill);
        assert!(first_outcome.await.is_err());
        // Forgetting the replaced fill leaves the one that holds the id now.
        fills.forget(&json!(7), &first);
        assert_eq!(count(&fills), 1);
        // Other events, and approvals of other request ids (`"7"` is not `7`), leave it alone.
        fills.emitted(
            &json!({ "type": "agent-input-resolved", "kind": "approval", "requestId": 7 }),
        );
        fills.emitted(&json!({ "type": "approval", "approval": { "requestId": "7" } }));
        assert_eq!(count(&fills), 1);
        // A newly held approval with its request id replaced it.
        fills.emitted(&json!({ "type": "approval", "approval": { "requestId": 7 } }));
        assert_eq!(count(&fills), 0);
        assert!(second_outcome.await.is_err());
        // Forgetting a fill that is gone is harmless.
        fills.forget(&json!(7), &second);
    }

    #[test]
    fn the_end_of_an_approval_sets_the_course_of_an_abort() {
        let token = CancellationToken::new();
        let approval = FillApproval::new(&token);
        assert_eq!(approval.course(), AbortCourse::Interrupt);
        approval.settle(&Ok(true));
        assert_eq!(approval.course(), AbortCourse::Interrupt);
        approval.settle(&Ok(false));
        assert_eq!(approval.course(), AbortCourse::Finish { reply: true });
        approval.settle(&Err(ToolError::failed("The Vault failed.")));
        assert_eq!(approval.course(), AbortCourse::Finish { reply: true });
        token.cancel();
        approval.settle(&Ok(false));
        assert_eq!(approval.course(), AbortCourse::Finish { reply: false });
    }
}
