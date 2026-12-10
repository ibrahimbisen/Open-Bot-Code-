//! `RegistryAttention` (the `BrowserAttention` of the `codebot_browser` router) over the real RT-A2
//! `AttentionRegistry`: a takeover that waits for the user and is answered later, a takeover wait that is dropped (the
//! call was interrupted), the Vault list, and a card fill approval that waits for the owner's decision and then for its
//! Vault write. The ports are a logging fake that keeps the held card fills (`CardFills`) as the wiring does, and the
//! Vault's writes end when a test ends them; the browser tool parse and repair ports
//! are the router's own (`schema::*_json`), as the wiring gives them to the registry. The races of a card fill with
//! aborts and turn ends are `browser_card_fill.rs`.

use codebot_runtime::attention_approvals::registry::{
    AttentionOptions, AttentionPorts, AttentionRegistry, PortError, PreparedSecret,
};
use codebot_runtime::attention_approvals::{ApprovalPorts, Decision};
use codebot_runtime::tools::net::browser::attention::{
    AttentionCell, CardFills, RegistryAttention, VaultCards, VaultWriteEnd,
};
use codebot_runtime::tools::ToolError;
use codebot_runtime::tools::net::browser::router::BrowserAttention;
use codebot_runtime::tools::net::browser::schema::{
    parse_browser_tool_call_json, repair_browser_tool_input_json,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// One log for the ports and the Vault.
type Log = Arc<Mutex<Vec<Value>>>;

#[derive(Default)]
struct Ports {
    log: Log,
    cards: Value,
    fills: CardFills,
}

impl Ports {
    fn note(&mut self, name: &str, value: Value) {
        self.log.lock().unwrap().push(json!([name, value]));
    }
}

impl ApprovalPorts for Ports {
    fn agent_for_thread(&mut self, thread_id: &str) -> Option<String> {
        (thread_id == "thread-1").then(|| "agent-1".to_string())
    }
    fn public_thread_id(&mut self, _agent_id: &str, thread_id: &str) -> String {
        thread_id.to_string()
    }
    fn approval_chat_thread(&mut self, _agent_id: &str, thread_id: &str) -> String {
        thread_id.to_string()
    }
    fn workspace_sandboxed(&mut self, _agent_id: &str) -> bool {
        false
    }
    fn confined_writes_allowed(&mut self, _agent_id: &str, _paths: &[String]) -> bool {
        false
    }
    fn auto_approves(&mut self, _agent_id: &str) -> bool {
        false
    }
    fn mark_needs_attention(&mut self, turn_id: &str) {
        self.note("markNeedsAttention", json!(turn_id));
    }
    fn mark_running_for_turn(&mut self, turn_id: Option<&str>) {
        self.note("markRunningForTurn", json!(turn_id));
    }
    fn emit(&mut self, event: &Value) {
        self.fills.emitted(event);
        self.note("emit", event["type"].clone());
    }
    fn emit_error(&mut self, code: &str, error: &str, _agent_id: Option<&str>) {
        self.note("emitError", json!([code, error]));
    }
    fn emit_runtime_snapshot(&mut self) {
        self.note("emitRuntimeSnapshot", Value::Null);
    }
    fn client_respond(
        &mut self,
        client: &str,
        request_id: &Value,
        reply: &Value,
    ) -> Result<(), String> {
        self.note("respond", json!([client, request_id, reply]));
        Ok(())
    }
    fn client_running(&mut self, _client: &str) -> bool {
        true
    }
    fn new_handle(&mut self) -> String {
        "handle-1".into()
    }
    fn tool_decided(&mut self, decision: &Decision) {
        self.fills.decided(decision);
    }
}

impl AttentionPorts for Ports {
    fn ensure_snapshot(&mut self, _agent_id: &str, _thread_id: &str) -> Value {
        json!({ "messages": [] })
    }
    fn emit_conversation(
        &mut self,
        _a: &str,
        _t: &str,
        _s: &Value,
        _r: Option<&str>,
        _d: Option<&Value>,
    ) -> Result<(), String> {
        Ok(())
    }
    fn messaging_thread(&mut self, _thread_id: &str) -> bool {
        false
    }
    fn messaging_request_turn(&mut self, _agent_id: &str, _turn_id: &str) -> bool {
        false
    }
    fn runs_turn(&mut self, _turn_id: &str) -> bool {
        false
    }
    fn codex_subagent_parent(&mut self, _child_thread_id: &str) -> Option<Value> {
        None
    }
    fn late_answer_target(&mut self, _agent_id: &str, _public_thread_id: &str) -> Option<Value> {
        None
    }
    fn send_late_answer(
        &mut self,
        _agent_id: &str,
        _target: &Value,
        text: &str,
        _sender: Option<&Value>,
    ) {
        self.note("sendLateAnswer", json!(text));
    }
    fn agent_name(&mut self, _agent_id: &str) -> Option<String> {
        Some("Ada".into())
    }
    fn note_vault_change(&mut self, _agent_id: &str, _thread_id: &str, _turn_id: &str, text: &str) {
        self.note("noteVaultChange", json!(text));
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
        unreachable!("api_keys_save")
    }
    fn api_keys_remove(&mut self, _agent_id: &str, _name: &str) -> Result<(), PortError> {
        unreachable!("api_keys_remove")
    }
    fn api_keys_list(&mut self, _agent_id: &str) -> Result<Vec<Value>, PortError> {
        unreachable!("api_keys_list")
    }
    fn vault_ready(&mut self) -> bool {
        true
    }
    fn vault_status(&mut self) -> String {
        "unlocked".into()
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
        self.note("vaultListForAgent", json!(agent_id));
        Ok(json!({ "logins": [], "cards": self.cards, "contacts": [] }))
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
        Ok(None)
    }
    fn secret_for(
        &mut self,
        _l: &str,
        _o: &str,
        _k: &str,
        _a: Option<&str>,
    ) -> Result<Option<String>, PortError> {
        Ok(None)
    }
    fn list_tabs(&mut self) -> Vec<Value> {
        vec![json!({ "id": "tab-1", "ownerAgentId": "agent-1", "ownerThreadId": "thread-1" })]
    }
    fn tool_can_use_tab(&mut self, _params: &Value, _tab_id: &str) -> bool {
        true
    }
    fn begin_takeover(&mut self, tab_id: &str) -> Result<(), Option<String>> {
        self.note("beginTakeover", json!(tab_id));
        Ok(())
    }
    fn end_takeover(&mut self, tab_id: &str, completed: bool) {
        self.note("endTakeover", json!([tab_id, completed]));
    }
    fn takeover_sign_in_arrived(&mut self, _tab_id: &str) -> Option<bool> {
        None
    }
    fn prepare_secret(&mut self, _params: &Value) -> Result<PreparedSecret, Option<String>> {
        unreachable!("prepare_secret")
    }
    fn secret_cancel(&mut self, handle: &str) {
        self.note("secretCancel", json!(handle));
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
        let mut guard = self.0.lock().unwrap();
        let (registry, ports) = &mut *guard;
        f(registry, ports);
    }
}

impl Cell {
    fn with<R>(&self, f: impl FnOnce(&mut AttentionRegistry, &mut Ports) -> R) -> R {
        let mut guard = self.0.lock().unwrap();
        let (registry, ports) = &mut *guard;
        f(registry, ports)
    }
    fn names(&self) -> Vec<String> {
        self.log()
            .iter()
            .map(|e| e[0].as_str().unwrap().to_string())
            .collect()
    }
    fn log(&self) -> Vec<Value> {
        self.with(|_, ports| ports.log.lock().unwrap().clone())
    }
}

/// The Vault: its card fill writes end when a test ends them.
struct Cards {
    log: Log,
    writes: Arc<Mutex<Vec<VaultWriteEnd>>>,
}

impl VaultCards for Cards {
    fn card_secret(&self, _card_id: &str, _agent_id: &str) -> Option<Value> {
        None
    }
    fn card_fill_approved(&self, _card_id: &str, _page: &str, _frames: &[String]) -> bool {
        false
    }
    fn approve_card_fill(
        &self,
        card_id: &str,
        page: &str,
        frames: &[String],
        end: VaultWriteEnd,
    ) -> Result<(), ToolError> {
        self.log
            .lock()
            .unwrap()
            .push(json!(["vaultApproveCardFill", [card_id, page, frames]]));
        self.writes.lock().unwrap().push(end);
        Ok(())
    }
}

/// The writes of the Vault that have not ended yet.
type Writes = Arc<Mutex<Vec<VaultWriteEnd>>>;

fn setup(cards: Value) -> (Arc<Cell>, Arc<RegistryAttention>) {
    let (cell, attention, _) = setup_with_writes(cards);
    (cell, attention)
}

fn setup_with_writes(cards: Value) -> (Arc<Cell>, Arc<RegistryAttention>, Writes) {
    let registry = AttentionRegistry::new(AttentionOptions {
        has_vault_items: true,
        ..AttentionOptions::default()
    });
    let fills = CardFills::default();
    let log = Log::default();
    let writes = Writes::default();
    let cell = Arc::new(Cell(Mutex::new((
        registry,
        Ports {
            log: log.clone(),
            cards,
            fills: fills.clone(),
        },
    ))));
    let attention = Arc::new(RegistryAttention::new(
        cell.clone(),
        Some(Arc::new(Cards {
            log,
            writes: writes.clone(),
        })),
        fills,
    ));
    (cell, attention, writes)
}

fn takeover_request() -> Value {
    json!({
        "id": 7,
        "method": "item/tool/call",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "callId": "call-1",
            "namespace": "codebot_browser",
            "tool": "request_takeover",
            "arguments": { "tabId": "tab-1", "reason": "Solve the captcha." },
        },
    })
}

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out: {what}");
}

fn text_json(result: &Value) -> Value {
    serde_json::from_str(
        result["contentItems"][0]["text"]
            .as_str()
            .expect("text item"),
    )
    .expect("JSON text")
}

#[tokio::test]
async fn a_takeover_waits_for_the_user_and_answers_the_call() {
    let (cell, attention) = setup(json!([]));
    let call = {
        let attention = attention.clone();
        tokio::spawn(async move {
            attention
                .surface_browser_takeover("client-1", &takeover_request())
                .await
        })
    };
    until("the takeover card", || {
        cell.with(|r, _| r.browser_takeover_blocks("agent-1", "thread-1", Some("tab-1")))
    })
    .await;
    assert!(
        cell.names().contains(&"beginTakeover".to_string()),
        "{:?}",
        cell.names()
    );
    assert!(!call.is_finished(), "the call waits for the user");
    // The user is done: the wiring answers the registry and hands the ended calls to the adapter.
    let ended = cell.with(|registry, ports| {
        registry
            .respond_to_browser_takeover(ports, &json!(7), "complete", false)
            .expect("answer");
        registry.take_takeover_results()
    });
    assert_eq!(ended.len(), 1);
    attention.deliver_takeover_results(ended);
    let result = tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .expect("answered")
        .unwrap();
    assert_eq!(result["success"], json!(true));
    let answer = text_json(&result);
    assert_eq!(answer["status"], json!("completed"));
    assert_eq!(
        answer["next"],
        json!("Take a fresh snapshot and continue the task.")
    );
    assert!(cell.log().contains(&json!(["endTakeover", ["tab-1", true]])));
    assert!(!cell.with(|r, _| r.browser_takeover_blocks("agent-1", "thread-1", Some("tab-1"))));
}

#[tokio::test]
async fn a_dropped_takeover_wait_ends_the_takeover() {
    let (cell, attention) = setup(json!([]));
    let call = {
        let attention = attention.clone();
        tokio::spawn(async move {
            attention
                .surface_browser_takeover("client-1", &takeover_request())
                .await
        })
    };
    until("the takeover card", || {
        cell.with(|r, _| r.browser_takeover_blocks("agent-1", "thread-1", Some("tab-1")))
    })
    .await;
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    // `interrupt_takeover_call` ran the call's `ensuring` step: the takeover is cancelled and the tab released.
    assert!(!cell.with(|r, _| r.browser_takeover_blocks("agent-1", "thread-1", Some("tab-1"))));
    assert!(
        cell.log().contains(&json!(["endTakeover", ["tab-1", false]])),
        "{:?}",
        cell.names()
    );
    // A late answer finds no takeover.
    let late = cell.with(|registry, ports| {
        registry.respond_to_browser_takeover(ports, &json!(7), "complete", false)
    });
    assert!(late.is_err());
}

#[tokio::test]
async fn the_vault_list_runs_on_the_registry() {
    let card = json!({ "id": "card-1", "label": "Work card", "last4": "4242" });
    let (cell, attention) = setup(json!([card]));
    let params = json!({
        "threadId": "thread-1",
        "turnId": "turn-1",
        "callId": "call-1",
        "namespace": "codebot_browser",
        "tool": "list_vault_items",
        "arguments": {},
        "ownerAgentId": "agent-1",
    });
    let listed = attention.list_vault_items(&params).await.expect("listed");
    assert_eq!(
        text_json(&listed),
        json!({ "available": true, "logins": [], "cards": [{ "id": "card-1", "label": "Work card", "last4": "4242" }], "contacts": [] })
    );
    assert_eq!(cell.names(), ["vaultListForAgent"]);
}

#[tokio::test]
async fn a_card_fill_waits_for_the_owner_decision() {
    let card = json!({ "id": "card-1", "label": "Work card", "last4": "4242" });
    let (cell, attention, writes) = setup_with_writes(json!([card]));
    let request = json!({
        "id": 9,
        "method": "item/tool/call",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "callId": "call-9", "namespace": "codebot_browser", "tool": "fill", "arguments": {} },
    });
    let mut params = request["params"].clone();
    params["ownerAgentId"] = json!("agent-1");
    let cancel = CancellationToken::new();
    let vault = attention
        .card_vault("client-1", &request, &params, &cancel)
        .expect("a card vault");
    let approve = tokio::spawn(async move {
        let frames = vec!["https://pay.example".to_string()];
        vault
            .approve("card-1", "https://shop.example", &frames)
            .await
    });
    until("the approval", || {
        cell.with(|r, _| r.pending_approval(&json!(9)).is_some())
    })
    .await;
    assert!(!approve.is_finished(), "the fill waits for the owner");
    assert_eq!(
        cell.names(),
        ["vaultListForAgent", "markNeedsAttention", "emit"]
    );
    // The owner accepts: as in the TS, the Vault write of the approval starts inside the decision, before the answer
    // ends (input resolved, snapshot), with no other step of the wiring.
    cell.with(|registry, ports| {
        ports.log.lock().unwrap().clear();
        registry
            .respond_to_approval(ports, &json!(9), "accept", None)
            .expect("decided");
    });
    assert_eq!(
        cell.log(),
        [
            json!(["markRunningForTurn", "turn-1"]),
            json!([
                "vaultApproveCardFill",
                ["card-1", "https://shop.example", ["https://pay.example"]]
            ]),
            json!(["emit", "agent-input-resolved"]),
            json!(["emitRuntimeSnapshot", null]),
        ]
    );
    // The fill goes on once the write ended, after the rest of `#change` (the Vault change events).
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(!approve.is_finished(), "the fill waits for the Vault write");
    let end = writes.lock().unwrap().pop().expect("a write");
    let log = cell.with(|_, ports| ports.log.clone());
    end.written(Ok(Box::new(move || {
        log.lock().unwrap().push(json!(["vaultChanged"]));
    })));
    let approved = tokio::time::timeout(Duration::from_secs(5), approve)
        .await
        .expect("decided")
        .unwrap();
    assert!(approved.expect("approved"));
    assert_eq!(cell.log().last(), Some(&json!(["vaultChanged"])));
}

#[tokio::test]
async fn a_failed_vault_write_fails_the_card_fill() {
    let card = json!({ "id": "card-1", "label": "Work card", "last4": "4242" });
    let (cell, attention, writes) = setup_with_writes(json!([card]));
    let request = json!({
        "id": 10,
        "method": "item/tool/call",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "callId": "call-10", "namespace": "codebot_browser", "tool": "fill", "arguments": {} },
    });
    let mut params = request["params"].clone();
    params["ownerAgentId"] = json!("agent-1");
    let vault = attention
        .card_vault("client-1", &request, &params, &CancellationToken::new())
        .expect("a card vault");
    let approve =
        tokio::spawn(async move { vault.approve("card-1", "https://shop.example", &[]).await });
    until("the approval", || {
        cell.with(|r, _| r.pending_approval(&json!(10)).is_some())
    })
    .await;
    cell.with(|registry, ports| {
        registry
            .respond_to_approval(ports, &json!(10), "accept", None)
            .expect("decided");
    });
    let end = writes.lock().unwrap().pop().expect("a write");
    end.written(Err(ToolError::failed("The Vault file could not be written.")));
    let approved = tokio::time::timeout(Duration::from_secs(5), approve)
        .await
        .expect("decided")
        .unwrap();
    assert_eq!(
        approved,
        Err(ToolError::failed("The Vault file could not be written."))
    );
}

#[tokio::test]
async fn a_declined_card_fill_is_not_approved() {
    let card = json!({ "id": "card-1", "last4": "4242" });
    let (cell, attention) = setup(json!([card]));
    let request = json!({
        "id": 11,
        "method": "item/tool/call",
        "params": { "threadId": "thread-1", "turnId": "turn-1", "callId": "call-11", "namespace": "codebot_browser", "tool": "fill", "arguments": {} },
    });
    let mut params = request["params"].clone();
    params["ownerAgentId"] = json!("agent-1");
    let vault = attention
        .card_vault("client-1", &request, &params, &CancellationToken::new())
        .expect("a card vault");
    let approve =
        tokio::spawn(async move { vault.approve("card-1", "https://shop.example", &[]).await });
    until("the approval", || {
        cell.with(|r, _| r.pending_approval(&json!(11)).is_some())
    })
    .await;
    cell.with(|registry, ports| {
        registry
            .respond_to_approval(ports, &json!(11), "decline", None)
            .expect("decided");
    });
    let approved = tokio::time::timeout(Duration::from_secs(5), approve)
        .await
        .expect("decided")
        .unwrap();
    assert!(!approved.expect("answered"));
    assert!(!cell.names().contains(&"vaultApproveCardFill".to_string()));
    // An unknown card is refused at once, without asking.
    let vault = attention
        .card_vault("client-1", &request, &params, &CancellationToken::new())
        .expect("a card vault");
    assert!(
        !vault
            .approve("card-2", "https://shop.example", &[])
            .await
            .expect("answered")
    );
}
