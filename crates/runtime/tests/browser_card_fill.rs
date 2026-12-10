//! The races of a held card fill approval against the TypeScript: `tests/fixtures/browser-card-fill.json` is recorded by
//! `tools/record-card-fill-race.ts` from the real `CodeBotToolRouter.handle` (the `codebot_browser` branch, with its
//! abort listener `cancelRequest` and its race with the abort) over the real `AttentionRegistry`. Here the same steps
//! run on [`BrowserRouter`] and [`RegistryAttention`] over the RT-A2 registry, wired as `rt-net.md` asks: the ports keep
//! the held fills (`CardFills::decided` in `tool_decided`, `CardFills::emitted` in `emit`), and an abort is
//! `RegistryAttention::abort_request`.
//!
//! A step runs its actions back to back (one tick of the TS), then lets every task settle. Its log (every call of the
//! fakes, in call order), the approved fills of the Vault, the held approval and whether the call ended must be the
//! TS ones. The browser host is a fake with the shape of the TS host's `fill_card` (the TS host stays the browser host
//! of the Rust runtime): it serves the approval with `approve_then`, and its part after the approval runs where the
//! answer comes, as a TS host that gets the answer over the bridge would run it; when a page crash interrupts the
//! approval, it waits for `CardVault::interrupt` first, as the TS race waits for its loser. The Vault has the timing of
//! `VaultService.#change`: a failed check fails inside the decision, the write ends after the step (`vaultWritten`),
//! and the rest of `#change` (`vaultChanged`) runs there unless the call was interrupted. The answers to the provider
//! are compared on their own: the TS answers inside the step that ended the fill, the wiring once the call ended (see
//! "Card fill approvals" in `rt-net.md`).

use codebot_runtime::attention_approvals::registry::{
    AttentionOptions, AttentionPorts, AttentionRegistry, PortError, PreparedSecret,
};
use codebot_runtime::attention_approvals::{ApprovalPorts, Decision, Responder};
use codebot_runtime::tool_catalog::browser_tools_primer;
use codebot_runtime::tools::ToolError;
use codebot_runtime::tools::net::browser::attention::{
    AttentionCell, CardFills, RegistryAttention, VaultCards, VaultWriteEnd,
};
use codebot_runtime::tools::net::browser::router::{
    ApproveAnswer, BrowserHostPort, BrowserPrimer, BrowserRouter, BrowserToolsHost, CardVault,
    ChannelBrowser, DynamicToolHooks, KnownAgent, TurnDelivery,
};
use codebot_runtime::tools::net::browser::schema::{
    parse_browser_tool_call_json, repair_browser_tool_input_json,
};
use codebot_runtime::tools::net::{BoxFuture, NetOutcome};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

const NOT_APPROVED: &str =
    "The owner did not approve this card fill. Ask the user, or use request_takeover.";
const NO_CARD: &str = "No saved card has this id. Call list_vault_items.";
const PAGE_CHANGED: &str = "The card page changed during the approval. Take a fresh snapshot.";
const CRASHED: &str = "The page crashed.";

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/browser-card-fill.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture JSON")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Everything the fakes share: the log, the Vault, the client, the page.
struct World {
    log: Mutex<Vec<Value>>,
    page: String,
    frames: Vec<String>,
    approved: Mutex<Vec<Value>>,
    approve_fails: bool,
    write_fails: bool,
    running: Mutex<bool>,
    done: Mutex<bool>,
    fill_done: CancellationToken,
    crash: CancellationToken,
}

impl World {
    fn note(&self, name: &str, value: Option<Value>) {
        lock(&self.log).push(match value {
            Some(value) => json!([name, value]),
            None => json!([name]),
        });
    }

    /// A remembered fill approval covers a fill of the same card on the same page whose frames it all has.
    fn covers(&self, card_id: &str, page: &str, frames: &[String]) -> bool {
        lock(&self.approved).iter().any(|a| {
            a["cardId"] == json!(card_id)
                && a["page"] == json!(page)
                && frames.iter().all(|f| {
                    a["frames"]
                        .as_array()
                        .is_some_and(|known| known.contains(&json!(f)))
                })
        })
    }
}

fn card() -> Value {
    json!({ "id": "card-1", "label": "", "last4": "4242" })
}

/// The registry's ports, logging as the TS fakes do (`logged`: `{ args, ret }`), with the held card fills.
struct Ports {
    world: Arc<World>,
    fills: CardFills,
}

impl Ports {
    fn logged(&self, name: &str, args: Value, ret: Value) -> Value {
        self.world
            .note(name, Some(json!({ "args": args, "ret": ret.clone() })));
        ret
    }
}

impl ApprovalPorts for Ports {
    fn agent_for_thread(&mut self, thread_id: &str) -> Option<String> {
        let ret = if thread_id == "thread-1" {
            json!("agent-1")
        } else {
            Value::Null
        };
        self.logged("agentForThread", json!([thread_id]), ret)
            .as_str()
            .map(str::to_string)
    }
    fn public_thread_id(&mut self, agent_id: &str, thread_id: &str) -> String {
        let ret = json!(format!("pub-{thread_id}"));
        self.logged("publicThreadId", json!([agent_id, thread_id]), ret)
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
    fn approval_chat_thread(&mut self, agent_id: &str, thread_id: &str) -> String {
        self.world.note(
            "approvalChatThread",
            Some(json!({ "agentId": agent_id, "threadId": thread_id })),
        );
        format!("chat-{thread_id}")
    }
    fn workspace_sandboxed(&mut self, agent_id: &str) -> bool {
        self.logged("workspaceSandboxed", json!([agent_id]), json!(false))
            .as_bool()
            .unwrap_or_default()
    }
    fn confined_writes_allowed(&mut self, agent_id: &str, paths: &[String]) -> bool {
        self.logged(
            "confinedWritesAllowed",
            json!([agent_id, paths]),
            json!(false),
        )
        .as_bool()
        .unwrap_or_default()
    }
    fn auto_approves(&mut self, agent_id: &str) -> bool {
        self.logged("autoApproves", json!([agent_id]), json!(false))
            .as_bool()
            .unwrap_or_default()
    }
    fn mark_needs_attention(&mut self, turn_id: &str) {
        self.world.note("markNeedsAttention", Some(json!(turn_id)));
    }
    fn mark_running_for_turn(&mut self, turn_id: Option<&str>) {
        self.world.note("markRunningForTurn", Some(json!(turn_id)));
    }
    fn emit(&mut self, event: &Value) {
        self.fills.emitted(event);
        self.world.note("emit", Some(event.clone()));
    }
    fn emit_error(&mut self, code: &str, error: &str, agent_id: Option<&str>) {
        self.world.note(
            "emitError",
            Some(json!({ "code": code, "error": error, "agentId": agent_id })),
        );
    }
    fn emit_runtime_snapshot(&mut self) {
        self.world.note("emitRuntimeSnapshot", None);
    }
    fn client_respond(
        &mut self,
        client: &str,
        request_id: &Value,
        reply: &Value,
    ) -> Result<(), String> {
        match client {
            "client-2" => self.world.note(
                "client2.respond",
                Some(json!({ "id": request_id, "result": reply })),
            ),
            _ => self.world.note("reply", Some(reply.clone())),
        }
        Ok(())
    }
    fn client_running(&mut self, client: &str) -> bool {
        client != "client-1" || *lock(&self.world.running)
    }
    fn new_handle(&mut self) -> String {
        "handle-1".into()
    }
    fn tool_decided(&mut self, decision: &Decision) {
        self.fills.decided(decision);
    }
}

impl AttentionPorts for Ports {
    fn ensure_snapshot(&mut self, agent_id: &str, thread_id: &str) -> Value {
        let ret = json!({ "agentId": agent_id, "threadId": thread_id, "messages": [] });
        self.logged("ensureSnapshot", json!([agent_id, thread_id]), ret)
    }
    fn emit_conversation(
        &mut self,
        agent_id: &str,
        thread_id: &str,
        snapshot: &Value,
        reason: Option<&str>,
        details: Option<&Value>,
    ) -> Result<(), String> {
        self.logged(
            "emitConversation",
            json!([agent_id, thread_id, snapshot, reason, details]),
            Value::Null,
        );
        Ok(())
    }
    fn messaging_thread(&mut self, thread_id: &str) -> bool {
        self.logged("messagingThread", json!([thread_id]), json!(false))
            .as_bool()
            .unwrap_or_default()
    }
    fn messaging_request_turn(&mut self, agent_id: &str, turn_id: &str) -> bool {
        self.logged(
            "messagingRequestTurn",
            json!([agent_id, turn_id]),
            json!(false),
        )
        .as_bool()
        .unwrap_or_default()
    }
    fn runs_turn(&mut self, turn_id: &str) -> bool {
        self.logged("runsTurn", json!([turn_id]), json!(false))
            .as_bool()
            .unwrap_or_default()
    }
    fn codex_subagent_parent(&mut self, child_thread_id: &str) -> Option<Value> {
        self.logged("codexSubagentParent", json!([child_thread_id]), Value::Null);
        None
    }
    fn late_answer_target(&mut self, agent_id: &str, public_thread_id: &str) -> Option<Value> {
        self.logged(
            "lateAnswerTarget",
            json!([agent_id, public_thread_id]),
            Value::Null,
        );
        None
    }
    fn send_late_answer(
        &mut self,
        agent_id: &str,
        target: &Value,
        text: &str,
        sender: Option<&Value>,
    ) {
        self.logged(
            "sendLateAnswer",
            json!([agent_id, target, text, sender]),
            Value::Null,
        );
    }
    fn agent_name(&mut self, agent_id: &str) -> Option<String> {
        self.logged("agentName", json!([agent_id]), json!("Ada"))
            .as_str()
            .map(str::to_string)
    }
    fn note_vault_change(&mut self, agent_id: &str, thread_id: &str, turn_id: &str, text: &str) {
        self.logged(
            "noteVaultChange",
            json!([agent_id, thread_id, turn_id, text]),
            Value::Null,
        );
    }
    fn client_user_input_note(&mut self, _client: &str) -> bool {
        false
    }
    fn client_provider(&mut self, _client: &str) -> String {
        "codex".into()
    }
    fn redact_text(&mut self, text: &str) -> String {
        text.to_string()
    }
    fn register_secret_value(&mut self, _value: &str) {}
    fn two_step_key_valid(&mut self, _text: &str) -> bool {
        false
    }
    fn two_step_key_secret(&mut self, _text: &str) -> Option<String> {
        None
    }
    fn api_keys_save(
        &mut self,
        _agent: &Value,
        _name: &str,
        _value: &str,
    ) -> Result<Value, PortError> {
        unreachable!("the TS registry has no apiKeys")
    }
    fn api_keys_remove(&mut self, _agent_id: &str, _name: &str) -> Result<(), PortError> {
        unreachable!("the TS registry has no apiKeys")
    }
    fn api_keys_list(&mut self, _agent_id: &str) -> Result<Vec<Value>, PortError> {
        unreachable!("the TS registry has no apiKeys")
    }
    fn vault_ready(&mut self) -> bool {
        self.world.note("vaultReady", None);
        true
    }
    fn vault_status(&mut self) -> String {
        self.world.note("vaultStatus", None);
        "ready".into()
    }
    fn vault_save_api_key(
        &mut self,
        _api_key: &Value,
        _agent: &Value,
        _only: bool,
    ) -> Result<Value, PortError> {
        unreachable!("vault_save_api_key")
    }
    fn vault_add_entered(&mut self, _item: &Value, _agent: &Value) -> Result<Value, PortError> {
        unreachable!("vault_add_entered")
    }
    fn vault_list_for_agent(&mut self, agent_id: &str) -> Result<Value, String> {
        self.world.note("vaultListForAgent", Some(json!(agent_id)));
        Ok(json!({ "logins": [], "cards": [card()], "contacts": [] }))
    }
    fn vault_save(&mut self, _change: &Value, _agent: &Value) -> Result<Value, PortError> {
        unreachable!("vault_save")
    }
    fn vault_save_login(&mut self, _login: &Value, _agent: &Value) -> Result<Value, PortError> {
        unreachable!("vault_save_login")
    }
    fn vault_delete(&mut self, _id: &str, _agent_id: &str) -> Result<Option<Value>, PortError> {
        unreachable!("vault_delete")
    }
    fn vault_approve_card_fill(
        &mut self,
        _card_id: &str,
        _page: &str,
        _frames: &[String],
    ) -> Result<(), PortError> {
        unreachable!("card fills write through VaultCards::approve_card_fill")
    }
    fn password_vault_connected(&mut self) -> bool {
        false
    }
    fn logins_for(
        &mut self,
        _origin: &str,
        _agent_id: Option<&str>,
    ) -> Result<Option<Vec<Value>>, PortError> {
        unreachable!("the TS registry has no passwordVault")
    }
    fn secret_for(
        &mut self,
        _l: &str,
        _o: &str,
        _k: &str,
        _a: Option<&str>,
    ) -> Result<Option<String>, PortError> {
        unreachable!("the TS registry has no passwordVault")
    }
    fn list_tabs(&mut self) -> Vec<Value> {
        self.logged("listTabs", json!([]), json!([]));
        Vec::new()
    }
    fn tool_can_use_tab(&mut self, params: &Value, tab_id: &str) -> bool {
        self.logged("toolCanUseTab", json!([params, tab_id]), json!(true))
            .as_bool()
            .unwrap_or_default()
    }
    fn begin_takeover(&mut self, tab_id: &str) -> Result<(), Option<String>> {
        self.world.note("beginTakeover", Some(json!(tab_id)));
        Ok(())
    }
    fn end_takeover(&mut self, tab_id: &str, completed: bool) {
        self.logged("endTakeover", json!([tab_id, completed]), Value::Null);
    }
    fn takeover_sign_in_arrived(&mut self, _tab_id: &str) -> Option<bool> {
        None
    }
    fn prepare_secret(&mut self, _params: &Value) -> Result<PreparedSecret, Option<String>> {
        unreachable!("the TS host has no prepareSecret")
    }
    fn secret_cancel(&mut self, _handle: &str) {
        unreachable!("secret_cancel")
    }
    fn secret_submit(
        &mut self,
        _h: &str,
        _s: &str,
        _v: bool,
        _c: Option<&str>,
    ) -> Result<String, String> {
        unreachable!("secret_submit")
    }
    fn parse_browser_tool_call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        parse_browser_tool_call_json(tool, args)
    }
    fn repair_browser_tool_input(&mut self, tool: &str, args: &Value) -> Value {
        repair_browser_tool_input_json(tool, args)
    }
}

/// The wiring's cell: the registry and its ports behind one lock.
struct Cell(Mutex<(AttentionRegistry, Ports)>);

impl AttentionCell for Cell {
    fn with_registry(&self, f: &mut dyn FnMut(&mut AttentionRegistry, &mut dyn AttentionPorts)) {
        let mut guard = lock(&self.0);
        let (registry, ports) = &mut *guard;
        f(registry, ports);
    }
}

impl Cell {
    fn with<R>(&self, f: impl FnOnce(&mut AttentionRegistry, &mut Ports) -> R) -> R {
        let mut guard = lock(&self.0);
        let (registry, ports) = &mut *guard;
        f(registry, ports)
    }
}

/// `vaultItems.cardSecret`, `cardFillApproved` and `approveCardFill`.
struct Cards(Arc<World>);

impl VaultCards for Cards {
    fn approve_card_fill(
        &self,
        card_id: &str,
        page: &str,
        frames: &[String],
        end: VaultWriteEnd,
    ) -> Result<(), ToolError> {
        let world = &self.0;
        world.note(
            "vaultApproveCardFill",
            Some(json!({
                "cardId": card_id,
                "page": page,
                "frames": frames,
                "ret": if world.approve_fails { "fail" } else { "ok" },
            })),
        );
        // As the TS fake of `VaultService.#change`: a failed check fails at once; the write ends after the step
        // (`setImmediate`), once the tasks that the step woke have run.
        if world.approve_fails {
            return Err(ToolError::failed("Card approval failed."));
        }
        let approved = json!({ "cardId": card_id, "page": page, "frames": frames });
        let world = world.clone();
        tokio::spawn(async move {
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            world.note("vaultWritten", Some(json!({ "ok": !world.write_fails })));
            if world.write_fails {
                end.written(Err(ToolError::failed(
                    "The Vault file could not be written.",
                )));
                return;
            }
            lock(&world.approved).push(approved);
            let changed = world.clone();
            end.written(Ok(Box::new(move || changed.note("vaultChanged", None))));
        });
        Ok(())
    }
    fn card_secret(&self, card_id: &str, agent_id: &str) -> Option<Value> {
        self.0.note(
            "cardSecret",
            Some(json!({ "cardId": card_id, "agentId": agent_id })),
        );
        (card_id == "card-1").then(|| {
            json!({ "number": "4242424242424242", "securityCode": "123", "expMonth": 4, "expYear": 2030, "nameOnCard": "Ada" })
        })
    }
    fn card_fill_approved(&self, card_id: &str, page: &str, frames: &[String]) -> bool {
        let ret = self.0.covers(card_id, page, frames);
        self.0.note(
            "cardFillApproved",
            Some(json!({ "cardId": card_id, "page": page, "frames": frames, "ret": ret })),
        );
        ret
    }
}

/// The reads of the router's dependencies (the TS router fakes, which log nothing).
struct Host(Arc<World>);

impl BrowserToolsHost for Host {
    fn browser_allowed(&self) -> bool {
        true
    }
    fn agent_for_thread(&self, thread_id: &str) -> Option<String> {
        (thread_id == "thread-1").then(|| "agent-1".to_string())
    }
    fn public_thread_id(&self, _agent_id: &str, thread_id: &str) -> String {
        format!("pub-{thread_id}")
    }
    fn known_agent(&self, agent_id: &str) -> Option<KnownAgent> {
        (agent_id == "agent-1").then(|| KnownAgent {
            name: "Ada".into(),
            workspace_path: "/workspace".into(),
        })
    }
    fn is_execution_thread(&self, _thread_id: &str) -> bool {
        false
    }
    fn is_person_thread(&self, _agent_id: &str, _thread_id: &str) -> bool {
        true
    }
    fn messaging_link_for_thread(&self, _thread_id: &str) -> bool {
        false
    }
    fn channel_for_thread(&self, _thread_id: &str) -> Option<String> {
        None
    }
    fn channel_browser(&self, _channel_id: &str) -> Option<ChannelBrowser> {
        None
    }
    fn channel_agent_name(&self, _agent_id: &str) -> Option<String> {
        None
    }
    fn remote_person(&self, _member_id: &str) -> bool {
        false
    }
    fn deliveries_by_turn(&self, _agent_id: &str, _turn_id: &str) -> Vec<TurnDelivery> {
        vec![TurnDelivery {
            id: "d1".into(),
            message_id: "m1".into(),
            from_user: true,
        }]
    }
    fn sender_member(&self, _message_id: &str) -> Option<String> {
        None
    }
    fn delivery_from_chrome(&self, _delivery_id: &str) -> bool {
        false
    }
    fn has_vault_items(&self) -> bool {
        true
    }
    fn reload_vault<'a>(&'a self) -> BoxFuture<'a, Result<(), ToolError>> {
        Box::pin(async move {
            self.0.note("reloadVault", None);
            Ok(())
        })
    }
}

/// The TS host's state of one call.
#[derive(Default)]
struct HostCall {
    /// The result, once the host effect ended (`host.finish` was logged).
    ended: Option<Value>,
}

/// The host effect ended: a failure is caught into a failed result (`String(error)`), then `ensuring` runs.
fn end(world: &World, call: &Mutex<HostCall>, outcome: Result<(), String>) {
    let result = match outcome {
        Ok(()) => {
            json!({ "success": true, "contentItems": [{ "type": "inputText", "text": "Card filled." }] })
        }
        Err(message) => {
            world.note("host.failed", Some(json!(message)));
            json!({ "success": false, "contentItems": [{ "type": "inputText", "text": format!("Error: {message}") }] })
        }
    };
    lock(call).ended = Some(result);
    world.note("host.finish", None);
}

/// `Effect.onInterrupt` then `Effect.ensuring` of an interrupted host effect.
struct Finally {
    world: Arc<World>,
    call: Arc<Mutex<HostCall>>,
}

impl Drop for Finally {
    fn drop(&mut self) {
        if lock(&self.call).ended.is_none() {
            self.world.note("host.interrupted", None);
            self.world.note("host.finish", None);
        }
    }
}

/// The fake `BrowserHost.handleDynamicTool` with the shape of the TS host's `fill_card`.
async fn fill_card(
    world: Arc<World>,
    params: Value,
    vault: Option<Arc<dyn CardVault>>,
) -> Result<Value, ToolError> {
    world.note(
        "host.begin",
        Some(json!({
            "tool": params["tool"],
            "threadId": params["threadId"],
            "ownerAgentId": params["ownerAgentId"],
            "cardVault": vault.is_some(),
        })),
    );
    let call = Arc::new(Mutex::new(HostCall::default()));
    let _finally = Finally {
        world: world.clone(),
        call: call.clone(),
    };
    let result = |call: &Mutex<HostCall>| Ok(lock(call).ended.clone().expect("ended"));
    let card_id = params["arguments"]["cardId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (page, frames) = (world.page.clone(), world.frames.clone());
    let Some(vault) = vault.filter(|vault| vault.secret(&card_id).is_some()) else {
        end(&world, &call, Err(NO_CARD.into()));
        return result(&call);
    };
    if vault.approved(&card_id, &page, &frames) {
        world.note("host.fill", None);
    } else {
        // The part after the approval: where the answer comes.
        let answer: ApproveAnswer = {
            let (world, call, vault) = (world.clone(), call.clone(), vault.clone());
            let (card_id, page, frames) = (card_id.clone(), page.clone(), frames.clone());
            Box::new(move |outcome| match outcome {
                Err(error) => end(&world, &call, Err(error.message())),
                Ok(false) => {
                    world.note("host.approved", Some(json!(false)));
                    end(&world, &call, Err(NOT_APPROVED.into()));
                }
                Ok(true) => {
                    world.note("host.approved", Some(json!(true)));
                    if vault.approved(&card_id, &page, &frames) {
                        world.note("host.fill", None);
                    } else {
                        end(&world, &call, Err(PAGE_CHANGED.into()));
                    }
                }
            })
        };
        let mut approve = vault.approve_then(&card_id, &page, &frames, answer);
        let crashed = tokio::select! {
            biased;
            () = &mut approve => false,
            () = world.crash.cancelled() => true,
        };
        if crashed {
            // `raceFirst` interrupts the approval, and that interruption waits for a Vault write in flight.
            vault.interrupt().await;
            drop(approve);
            end(&world, &call, Err(CRASHED.into()));
            return result(&call);
        }
    }
    if lock(&call).ended.is_none() {
        tokio::select! {
            biased;
            () = world.fill_done.cancelled() => end(&world, &call, Ok(())),
            () = world.crash.cancelled() => end(&world, &call, Err(CRASHED.into())),
        }
    }
    result(&call)
}

/// `BrowserHost` and `BrowserUploads`.
struct Browser(Arc<World>);

impl BrowserHostPort for Browser {
    fn user_control_tab_for(&self, params: &Value) -> Option<String> {
        self.0
            .note("userControlTabFor", Some(params["callId"].clone()));
        None
    }
    fn await_user_control_release<'a>(
        &'a self,
        _tab_id: &'a str,
    ) -> BoxFuture<'a, Result<(), ToolError>> {
        unreachable!("no user control")
    }
    fn handle_dynamic_tool<'a>(
        &'a self,
        params: &'a Value,
        hooks: DynamicToolHooks,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(fill_card(self.0.clone(), params.clone(), hooks.card_vault))
    }
    fn end_control(&self, thread_id: &str, turn_id: &str) {
        self.0.note(
            "endControl",
            Some(json!({ "threadId": thread_id, "turnId": turn_id })),
        );
    }
    fn upload_files<'a>(
        &'a self,
        _agent_id: &'a str,
        _params: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        unreachable!("no uploads")
    }
}

fn request() -> Value {
    json!({
        "id": 7,
        "method": "item/tool/call",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "callId": "call-1",
            "namespace": "codebot_browser",
            "tool": "fill_card",
            "arguments": { "tabId": "tab-1", "cardId": "card-1", "targets": { "number": "e1" } },
        },
    })
}

/// The answer as the recorder logs it: the browser tools primer is `"<primer>"`.
fn without_primer(value: &Value) -> Value {
    let primer = serde_json::to_string(&json!({ "browserTools": browser_tools_primer() })).unwrap();
    let text = serde_json::to_string(value)
        .unwrap()
        .replace(&serde_json::to_string(&primer).unwrap(), "\"<primer>\"");
    serde_json::from_str(&text).unwrap()
}

/// Lets every task run until nothing moves.
async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

struct Scenario {
    world: Arc<World>,
    cell: Arc<Cell>,
    attention: Arc<RegistryAttention>,
    router: Arc<BrowserRouter>,
    token: CancellationToken,
}

impl Scenario {
    fn new(fixture: &Value, setup: &Value) -> Self {
        let strings = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        let world = Arc::new(World {
            log: Mutex::new(Vec::new()),
            page: fixture["page"].as_str().expect("page").to_string(),
            frames: strings(&fixture["frames"]),
            approved: Mutex::new(setup["approved"].as_array().cloned().unwrap_or_default()),
            approve_fails: setup["approveFails"] == json!(true),
            write_fails: setup["writeFails"] == json!(true),
            running: Mutex::new(true),
            done: Mutex::new(false),
            fill_done: CancellationToken::new(),
            crash: CancellationToken::new(),
        });
        let fills = CardFills::default();
        let registry = AttentionRegistry::new(AttentionOptions {
            has_vault_items: true,
            ..AttentionOptions::default()
        });
        let cell = Arc::new(Cell(Mutex::new((
            registry,
            Ports {
                world: world.clone(),
                fills: fills.clone(),
            },
        ))));
        let attention = Arc::new(RegistryAttention::new(
            cell.clone(),
            Some(Arc::new(Cards(world.clone()))),
            fills,
        ));
        let router = Arc::new(BrowserRouter::new(
            Arc::new(Host(world.clone())),
            Arc::new(Browser(world.clone())),
            attention.clone(),
            None,
            BrowserPrimer::default(),
        ));
        Self {
            world,
            cell,
            attention,
            router,
            token: CancellationToken::new(),
        }
    }

    /// The registry answers of the owner, through the wiring.
    fn answer(&self, decision: &str) {
        let failed = self.cell.with(|registry, ports| {
            registry
                .respond_to_approval(
                    ports,
                    &json!(7),
                    decision,
                    Some(&Responder {
                        owner: true,
                        phone: None,
                    }),
                )
                .err()
        });
        if let Some(failure) = failed {
            self.world
                .note("answerFailed", Some(json!(failure.message())));
        }
    }

    fn act(&self, action: &str) {
        match action {
            "start" => {
                let (router, world, token) =
                    (self.router.clone(), self.world.clone(), self.token.clone());
                tokio::spawn(async move {
                    let outcome = router.call("client-1", &request(), &token).await;
                    // The wiring drops the answer of a client that stopped running.
                    let running = *lock(&world.running);
                    match outcome {
                        NetOutcome::Answer(result) if running => {
                            world.note("reply", Some(without_primer(&result)));
                        }
                        NetOutcome::Error(message) if running => world.note(
                            "replyError",
                            Some(json!({ "code": -32603, "message": message })),
                        ),
                        NetOutcome::NotHandled => panic!("the browser router owns fill_card"),
                        _ => {}
                    }
                    *lock(&world.done) = true;
                });
            }
            "accept" | "decline" => self.answer(action),
            "abort" => self
                .attention
                .abort_request("client-1", &json!(7), &self.token, false),
            "clearTurn" => self.cell.with(|registry, ports| {
                registry.clear_for_turn(ports, "thread-1", "turn-1", false)
            }),
            "clientStop" => {
                *lock(&self.world.running) = false;
                self.cell
                    .with(|registry, ports| registry.clear_approvals(ports, Some("client-1")));
            }
            "otherApproval" => {
                let request = json!({
                    "id": 7,
                    "method": "item/commandExecution/requestApproval",
                    "params": { "threadId": "thread-1", "turnId": "turn-2", "itemId": "item-2", "command": "ls" },
                });
                self.cell
                    .with(|registry, ports| {
                        registry.surface_approval(ports, "client-2", &request, "command")
                    })
                    .expect("surfaced");
            }
            "fillDone" => self.world.fill_done.cancel(),
            "crash" => self.world.crash.cancel(),
            other => panic!("unknown action {other}"),
        }
    }
}

/// The answers to the provider, and everything else.
fn split(log: &[Value]) -> (Vec<Value>, Vec<Value>) {
    log.iter()
        .cloned()
        .partition(|entry| matches!(entry[0].as_str(), Some("reply" | "replyError")))
}

#[tokio::test]
async fn card_fill_races_match_the_typescript() {
    let fixture = fixture();
    let scenarios = fixture["scenarios"].as_array().expect("scenarios");
    assert!(scenarios.len() >= 18, "{} scenarios", scenarios.len());
    for scenario in scenarios {
        let name = scenario["name"].as_str().expect("name");
        let run = Scenario::new(&fixture, &scenario["setup"]);
        for (index, step) in scenario["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            let actions: Vec<&str> = step["actions"]
                .as_array()
                .expect("actions")
                .iter()
                .map(|a| a.as_str().expect("action"))
                .collect();
            for action in &actions {
                run.act(action);
            }
            settle().await;
            let at = format!("{name}, step {index} {actions:?}");
            let log = std::mem::take(&mut *lock(&run.world.log));
            let (replies, rest) = split(&log);
            let (ts_replies, ts_rest) = split(step["log"].as_array().expect("log"));
            assert_eq!(rest, ts_rest, "{at}: the log");
            assert_eq!(replies, ts_replies, "{at}: the answers to the provider");
            assert_eq!(
                Value::Array(lock(&run.world.approved).clone()),
                step["approved"],
                "{at}: the approved fills"
            );
            let pending = run
                .cell
                .with(|registry, _| registry.approval_execution_thread_id(&json!(7)));
            assert_eq!(json!(pending), step["pending"], "{at}: the held approval");
            assert_eq!(
                json!(*lock(&run.world.done)),
                step["done"],
                "{at}: the call ended"
            );
        }
    }
}
