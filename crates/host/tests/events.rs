//! The host events against fakes of the agent service (routine records, API keys), the route store, the cipher and
//! the relay: the cases of `host-events-service.test.ts` and the failure paths of the event channels.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use codebot_app_services::{AgentService, AppServices, CentralAuth, ServiceError};
use codebot_host::error::HostError;
use codebot_host::events::ports::{SecretCipher, WebhookDelivery, WebhookRoutes};
use codebot_host::events::relay::{HostWebhookRelay, RouteFailure};
use codebot_host::events::rpc;
use codebot_host::events::service::{EventsConfig, HostEventsService, PrincipalSource};
use serde_json::{Value, json};

#[derive(Default)]
struct Records {
    owners: Vec<Value>,
    routines: Vec<(Value, Value)>,
    keys: HashMap<(String, String), String>,
    received: Vec<Value>,
    answer: Option<Value>,
    changed: Vec<Value>,
    fail_key_save: bool,
}

#[derive(Default)]
struct FakeAgents(Mutex<Records>);

fn same_owner(a: &Value, b: &Value) -> bool {
    a["kind"] == b["kind"] && a["id"] == b["id"]
}

#[async_trait]
impl AgentService for FakeAgents {
    async fn routine_owner_exists(&self, owner: Value) -> Result<bool, ServiceError> {
        Ok(self.0.lock().unwrap().owners.iter().any(|known| same_owner(known, &owner)))
    }
    async fn list_routine_records(&self, owner: Value) -> Result<Vec<Value>, ServiceError> {
        let records = self.0.lock().unwrap();
        Ok(records.routines.iter().filter(|(o, _)| same_owner(o, &owner)).map(|(_, r)| r.clone()).collect())
    }
    async fn get_routine_record(&self, owner: Value, routine_id: &str) -> Result<Option<Value>, ServiceError> {
        let records = self.0.lock().unwrap();
        Ok(records.routines.iter().find(|(o, r)| same_owner(o, &owner) && r["id"] == routine_id).map(|(_, r)| r.clone()))
    }
    async fn save_routine_record(
        &self,
        owner: Value,
        routine_id: Option<&str>,
        input: Value,
    ) -> Result<Value, ServiceError> {
        let mut records = self.0.lock().unwrap();
        let id = routine_id.map(str::to_string).unwrap_or_else(|| format!("r{}", records.routines.len() + 1));
        let mut record = json!({ "id": id, "ownerId": owner["id"] });
        for (key, value) in input.as_object().unwrap() {
            record[key] = value.clone();
        }
        record["createdAt"] = json!("2026-01-01T00:00:00.000Z");
        record["updatedAt"] = json!("2026-01-01T00:00:00.000Z");
        records.routines.retain(|(o, r)| !(same_owner(o, &owner) && r["id"] == id.as_str()));
        records.routines.push((owner, record.clone()));
        Ok(record)
    }
    async fn routine_records_changed(&self, owner: Value) {
        self.0.lock().unwrap().changed.push(owner);
    }
    async fn receive_routine_webhook(
        &self,
        _owner: Value,
        _routine_id: &str,
        event: Value,
    ) -> Result<Value, ServiceError> {
        let mut records = self.0.lock().unwrap();
        records.received.push(event);
        Ok(records.answer.clone().unwrap_or(json!({ "kind": "started", "run": { "id": "run-1" } })))
    }
    async fn save_agent_webhook_key(&self, agent_id: &str, name: &str, value: &str) -> Result<(), ServiceError> {
        let mut records = self.0.lock().unwrap();
        if records.fail_key_save {
            return Err(ServiceError::new("The API key could not be saved."));
        }
        records.keys.insert((agent_id.into(), name.into()), value.into());
        Ok(())
    }
    async fn has_agent_webhook_key(&self, agent_id: &str, name: &str) -> Result<bool, ServiceError> {
        Ok(self.0.lock().unwrap().keys.contains_key(&(agent_id.to_string(), name.to_string())))
    }
    async fn remove_agent_webhook_key(&self, agent_id: &str, name: &str) -> Result<(), ServiceError> {
        self.0.lock().unwrap().keys.remove(&(agent_id.to_string(), name.to_string()));
        Ok(())
    }
}

struct SignedIn;

#[async_trait]
impl CentralAuth for SignedIn {
    async fn get_state(&self) -> Result<Value, ServiceError> {
        Ok(json!({ "status": "signed_in", "user": { "id": "u1" } }))
    }
}

#[derive(Default)]
struct FakeRoutes(Mutex<Vec<Value>>);

impl WebhookRoutes for FakeRoutes {
    fn find(&self, route_id: &str) -> Result<Option<Value>, HostError> {
        Ok(self.0.lock().unwrap().iter().find(|route| route["routeId"] == route_id).cloned())
    }
    fn list(&self) -> Result<Vec<Value>, HostError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set_url(&self, route_id: &str, url: Option<&str>) -> Result<(), HostError> {
        for route in self.0.lock().unwrap().iter_mut().filter(|route| route["routeId"] == route_id) {
            route["url"] = json!(url);
        }
        Ok(())
    }
    fn replace_route_id(&self, route_id: &str) -> Result<Option<String>, HostError> {
        let mut routes = self.0.lock().unwrap();
        let Some(route) = routes.iter_mut().find(|route| route["routeId"] == route_id) else { return Ok(None) };
        route["routeId"] = json!("replaced");
        route["url"] = Value::Null;
        Ok(Some("replaced".into()))
    }
    fn rotate_secret(&self, owner: &Value, routine_id: &str, secret_ciphertext: &str) -> Result<(), HostError> {
        let mut routes = self.0.lock().unwrap();
        let route = routes.iter_mut().find(|route| same_owner(&route["owner"], owner) && route["routineId"] == routine_id);
        let Some(route) = route else { return Err(HostError::plain("This routine no longer exists.")) };
        route["secretCiphertext"] = json!(secret_ciphertext);
        Ok(())
    }
    fn has_workflow_route(&self, _workflow_id: &str, _node_id: &str) -> Result<bool, HostError> {
        Ok(false)
    }
    fn rotate_workflow_secret(&self, _w: &str, _n: &str, _s: &str) -> Result<bool, HostError> {
        Ok(false)
    }
    fn pending_revocations(&self) -> Result<Vec<String>, HostError> {
        Ok(Vec::new())
    }
    fn clear_revocation(&self, _route_id: &str) -> Result<(), HostError> {
        Ok(())
    }
    fn list_receipts(&self, _kind: &str, _routine_id: &str, limit: u32) -> Result<Vec<Value>, HostError> {
        Ok(vec![json!({ "limit": limit })])
    }
}

/// `enc:` and the text reversed, as `codebot_services::FakeCipher`.
struct ReverseCipher;

impl SecretCipher for ReverseCipher {
    fn encrypt(&self, plain: &str) -> Result<Vec<u8>, HostError> {
        Ok(format!("enc:{}", plain.chars().rev().collect::<String>()).into_bytes())
    }
    fn decrypt(&self, sealed: &[u8]) -> Result<String, HostError> {
        let text = String::from_utf8(sealed.to_vec()).map_err(|_| HostError::plain("bad"))?;
        let inner = text.strip_prefix("enc:").ok_or_else(|| HostError::plain("System secret storage is unavailable."))?;
        Ok(inner.chars().rev().collect())
    }
}

#[derive(Default)]
struct FakeRelay {
    calls: Mutex<Vec<String>>,
    conflict_once: Mutex<bool>,
}

#[async_trait]
impl HostWebhookRelay for FakeRelay {
    fn connected(&self) -> bool {
        true
    }
    fn set_enabled(&self, enabled: bool) {
        self.calls.lock().unwrap().push(format!("enabled {enabled}"));
    }
    fn set_account_active(&self, active: bool) {
        self.calls.lock().unwrap().push(format!("active {active}"));
    }
    fn refresh(&self) {
        self.calls.lock().unwrap().push("refresh".into());
    }
    async fn ensure_host(&self) {
        self.calls.lock().unwrap().push("ensure".into());
    }
    async fn register_route(&self, route_id: &str) -> Result<String, RouteFailure> {
        self.calls.lock().unwrap().push(format!("register {route_id}"));
        let mut conflict = self.conflict_once.lock().unwrap();
        if *conflict {
            *conflict = false;
            return Err(RouteFailure::Conflict);
        }
        Ok(format!("https://signal.test/v1/webhooks/{route_id}"))
    }
    async fn revoke_route(&self, _route_id: &str) -> Result<(), HostError> {
        Ok(())
    }
}

struct Fixture {
    agents: Arc<FakeAgents>,
    routes: Arc<FakeRoutes>,
    relay: Arc<FakeRelay>,
    service: Arc<HostEventsService>,
    services: AppServices,
    principal: Arc<Mutex<Option<String>>>,
}

fn fixture() -> Fixture {
    let services = AppServices::not_ready();
    let agents = Arc::new(FakeAgents::default());
    services.install_agents(agents.clone());
    services.install_account(Arc::new(SignedIn));
    let routes = Arc::new(FakeRoutes::default());
    let relay = Arc::new(FakeRelay::default());
    let principal = Arc::new(Mutex::new(Some("u1".to_string())));
    let live = Arc::clone(&principal);
    let source: PrincipalSource = Arc::new(move || {
        let value = live.lock().unwrap().clone();
        Box::pin(async move { value })
    });
    let service = HostEventsService::new(EventsConfig {
        services: services.clone(),
        routes: routes.clone(),
        cipher: Arc::new(ReverseCipher),
        relay: relay.clone(),
        principal: source,
        initial_principal: Some("u1".into()),
        workflows: None,
        on_delivery: None,
    });
    agents.0.lock().unwrap().owners.push(json!({ "kind": "agent", "id": "a1" }));
    Fixture { agents, routes, relay, service, services, principal }
}

fn agent() -> Value {
    json!({ "kind": "agent", "id": "a1" })
}

async fn call(f: &Fixture, channel: &str, payload: Value) -> Result<Value, String> {
    rpc::handle(&f.service, &f.services, channel, &json!({ "serverId": "local", "payload": payload }))
        .await
        .map_err(|error| error.message)
}

fn webhook_input() -> Value {
    json!({
        "owner": agent(), "name": "Hook", "instruction": "Do it", "active": true, "timezone": "UTC",
        "trigger": { "kind": "webhook", "eventType": "push", "filters": [{ "pointer": "/ref", "value": "main" }] },
    })
}

/// A webhook routine of `a1` and its route, as the store keeps them.
async fn saved_webhook(f: &Fixture) -> (String, String) {
    let saved = call(f, "events:save-routine", webhook_input()).await.unwrap();
    let id = saved["routine"]["id"].as_str().unwrap().to_string();
    let record = f.agents.0.lock().unwrap().routines[0].1.clone();
    let ciphertext = record["trigger"]["secretCiphertext"].as_str().unwrap().to_string();
    f.routes.0.lock().unwrap().push(json!({
        "routeId": "route-1", "owner": agent(), "routineId": id, "url": null, "secretCiphertext": ciphertext,
    }));
    (id, saved["secret"].as_str().unwrap().to_string())
}

#[tokio::test]
async fn the_owner_must_exist() {
    let f = fixture();
    assert_eq!(
        call(&f, "events:list-routines", json!({ "owner": { "kind": "agent", "id": "gone" } })).await,
        Err("The agent does not exist.".into())
    );
    assert_eq!(
        call(&f, "events:list-routines", json!({ "owner": { "kind": "channel", "id": "gone" } })).await,
        Err("Channel not found.".into())
    );
    assert_eq!(call(&f, "events:list-routines", json!({ "owner": agent() })).await, Ok(json!([])));
    assert_eq!(
        call(&f, "events:get-status", Value::Null).await,
        Ok(json!({ "supported": true, "connected": true }))
    );
}

#[tokio::test]
async fn a_new_webhook_routine_gets_a_secret_and_its_route_is_synced() {
    let f = fixture();
    let (id, secret) = saved_webhook(&f).await;
    assert!(secret.starts_with("whsec_"));
    let record = f.agents.0.lock().unwrap().routines[0].1.clone();
    let ciphertext = record["trigger"]["secretCiphertext"].as_str().unwrap();
    use base64::Engine;
    let sealed = base64::engine::general_purpose::STANDARD.decode(ciphertext).unwrap();
    assert_eq!(ReverseCipher.decrypt(&sealed).unwrap(), secret);
    let listed = call(&f, "events:list-routines", json!({ "owner": agent() })).await.unwrap();
    assert_eq!(
        listed[0]["trigger"],
        json!({ "kind": "webhook", "eventType": "push", "filters": [{ "pointer": "/ref", "value": "main" }] })
    );
    assert_eq!(listed[0]["owner"], agent());
    assert!(listed[0].get("ownerId").is_none());
    // The sync of the next save registers the route (its url was null) and tells the agent service.
    let mut update = webhook_input();
    update["id"] = json!(id);
    let saved = call(&f, "events:save-routine", update).await.unwrap();
    assert_eq!(saved["secret"], Value::Null);
    let calls = f.relay.calls.lock().unwrap().clone();
    assert!(calls.contains(&"register route-1".to_string()), "{calls:?}");
    assert_eq!(calls.last().map(String::as_str), Some("enabled true"));
    assert_eq!(f.routes.0.lock().unwrap()[0]["url"], "https://signal.test/v1/webhooks/route-1");
    assert_eq!(f.agents.0.lock().unwrap().changed, vec![agent()]);
}

#[tokio::test]
async fn a_route_conflict_gets_a_new_route_id() {
    let f = fixture();
    saved_webhook(&f).await;
    *f.relay.conflict_once.lock().unwrap() = true;
    assert!(f.service.sync_routes(true).await);
    let route = f.routes.0.lock().unwrap()[0].clone();
    assert_eq!(route["routeId"], "replaced");
    assert_eq!(route["url"], "https://signal.test/v1/webhooks/replaced");
}

#[tokio::test]
async fn the_sync_stops_for_a_signed_out_or_changed_account() {
    let f = fixture();
    saved_webhook(&f).await;
    f.relay.calls.lock().unwrap().clear();
    *f.principal.lock().unwrap() = None;
    assert!(f.service.sync_routes(true).await);
    assert!(f.relay.calls.lock().unwrap().is_empty(), "a stale sync does nothing");
    f.service.set_account_principal(None);
    assert!(f.service.sync_routes(true).await);
    assert_eq!(*f.relay.calls.lock().unwrap(), vec!["active false".to_string(), "enabled false".to_string()]);
}

#[tokio::test]
async fn the_route_limit_and_the_secret_checks() {
    let f = fixture();
    for index in 0..64 {
        f.routes.0.lock().unwrap().push(json!({ "routeId": format!("x{index}"), "owner": agent(), "routineId": "x", "url": "u", "secretCiphertext": "" }));
    }
    assert_eq!(
        call(&f, "events:save-routine", webhook_input()).await,
        Err("A host can have at most 64 webhook routines.".into())
    );
    f.routes.0.lock().unwrap().clear();
    let schedule = json!({
        "owner": agent(), "name": "Daily", "instruction": "Do it", "active": true, "timezone": "UTC",
        "trigger": { "kind": "schedule", "schedule": { "kind": "daily", "time": "09:00" } },
    });
    let saved = call(&f, "events:save-routine", schedule).await.unwrap();
    let reference = json!({ "owner": agent(), "id": saved["routine"]["id"] });
    assert_eq!(call(&f, "events:rotate-secret", reference.clone()).await, Err("Check the webhook settings and try again.".into()));
    let mut short = reference.clone();
    short["secret"] = json!("too short");
    assert_eq!(
        call(&f, "events:set-secret", short).await,
        Err("Paste the complete signing secret from the sender. It has 16 to 1024 characters and no spaces.".into())
    );
    let missing = json!({ "owner": agent(), "id": "nope" });
    assert_eq!(call(&f, "events:rotate-secret", missing).await, Err("This routine no longer exists.".into()));
    let channel = json!({ "owner": { "kind": "channel", "id": "c1" }, "id": "r1" });
    assert_eq!(
        call(&f, "events:give-secret-to-agent", channel).await,
        Err("Check the webhook settings and try again.".into())
    );
    assert_eq!(call(&f, "events:list-routines", json!({ "owner": { "kind": "robot", "id": "a" } })).await, Err("Check the webhook settings and try again.".into()));
}

#[tokio::test]
async fn secrets_rotate_and_go_to_the_agent() {
    let f = fixture();
    let (id, _) = saved_webhook(&f).await;
    let reference = json!({ "owner": agent(), "id": id });
    let given = call(&f, "events:give-secret-to-agent", reference.clone()).await.unwrap();
    let name = format!("WEBHOOK_SECRET_{}", id.to_uppercase());
    assert_eq!(given, json!({ "name": name }));
    let kept = f.agents.0.lock().unwrap().keys.get(&("a1".to_string(), name.clone())).cloned().unwrap();
    // A rotation keeps the agent's copy in step.
    let rotated = call(&f, "events:rotate-secret", reference.clone()).await.unwrap();
    let secret = rotated["secret"].as_str().unwrap();
    assert_ne!(secret, kept);
    assert_eq!(f.agents.0.lock().unwrap().keys.get(&("a1".to_string(), name.clone())).unwrap(), secret);
    // A failed key save puts the old secret back on the route.
    let before = f.routes.0.lock().unwrap()[0]["secretCiphertext"].clone();
    f.agents.0.lock().unwrap().fail_key_save = true;
    assert_eq!(call(&f, "events:rotate-secret", reference).await, Err("The API key could not be saved.".into()));
    assert_eq!(f.routes.0.lock().unwrap()[0]["secretCiphertext"], before);
}

#[tokio::test]
async fn a_test_event_is_signed_delivered_and_answered() {
    let f = fixture();
    let (id, _) = saved_webhook(&f).await;
    let reference = json!({ "owner": agent(), "id": id });
    let started = call(&f, "events:send-test-event", reference.clone()).await.unwrap();
    assert_eq!(started, json!({ "eventType": "push", "status": "started", "reason": null, "runId": "run-1" }));
    let event = f.agents.0.lock().unwrap().received[0].clone();
    assert_eq!(event["eventType"], "push");
    assert_eq!(event["data"], json!({ "ref": "main" }));
    assert!(event["deliveryId"].as_str().unwrap().starts_with("codebot-test-"));
    assert_eq!(event["occurredAt"], event["receivedAt"]);
    f.agents.0.lock().unwrap().answer = Some(json!({ "kind": "ignored", "reason": "filter" }));
    assert_eq!(
        call(&f, "events:send-test-event", reference.clone()).await.unwrap(),
        json!({ "eventType": "push", "status": "ignored", "reason": "filter", "runId": null })
    );
    f.agents.0.lock().unwrap().answer = Some(json!({ "kind": "ignored", "reason": "busy" }));
    assert_eq!(
        call(&f, "events:send-test-event", reference.clone()).await,
        Err("The test event did not reach the routine. Try again.".into())
    );
    *f.principal.lock().unwrap() = None;
    assert_eq!(
        call(&f, "events:send-test-event", reference).await,
        Err("The host cannot take the test event now. Make sure it is signed in, then try again.".into())
    );
}

#[tokio::test]
async fn deliveries_are_refused_as_in_electron() {
    let f = fixture();
    let (_, secret) = saved_webhook(&f).await;
    let delivery = |route: &str, signature: String| WebhookDelivery {
        route_id: route.into(),
        delivery_id: "d1".into(),
        timestamp: format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()),
        signature,
        body: br#"{"type":"push","data":{"ref":"main"}}"#.to_vec(),
        format: None,
    };
    assert_eq!(f.service.receive(&delivery("nope", String::new())).await, Ok(404));
    assert_eq!(f.service.receive(&delivery("route-1", "sha256=00".into())).await, Ok(401));
    let good = delivery("route-1", String::new());
    let signed = codebot_workflows::webhook::sign(&secret, &good.timestamp, &good.delivery_id, &good.body);
    assert_eq!(f.service.receive(&WebhookDelivery { signature: signed.clone(), ..good.clone() }).await, Ok(202));
    let bad_body = WebhookDelivery { body: b"{}".to_vec(), ..good.clone() };
    let bad_signed = codebot_workflows::webhook::sign(&secret, &bad_body.timestamp, &bad_body.delivery_id, &bad_body.body);
    assert_eq!(f.service.receive(&WebhookDelivery { signature: bad_signed, ..bad_body }).await, Ok(400));
    *f.principal.lock().unwrap() = None;
    assert_eq!(f.service.receive(&WebhookDelivery { signature: signed, ..good }).await, Ok(503));
}

#[tokio::test]
async fn activity_and_runs_need_the_routine() {
    let f = fixture();
    let (id, _) = saved_webhook(&f).await;
    let scope = json!({ "owner": agent(), "routineId": id });
    assert_eq!(call(&f, "events:list-activity", scope.clone()).await, Ok(json!([{ "limit": 50 }])));
    assert_eq!(call(&f, "events:list-routine-runs", scope).await, Ok(json!([])));
    let gone = json!({ "owner": agent(), "routineId": "gone" });
    assert_eq!(call(&f, "events:list-activity", gone).await, Err("This routine no longer exists.".into()));
    let too_many = json!({ "owner": agent(), "routineId": id, "limit": 101 });
    assert_eq!(call(&f, "events:list-routine-runs", too_many).await, Err("Check the webhook settings and try again.".into()));
}

#[tokio::test]
async fn another_server_without_events_is_refused() {
    let f = fixture();
    let remote = |channel: &str, payload: Value| {
        let channel = channel.to_string();
        let service = Arc::clone(&f.service);
        let services = f.services.clone();
        async move {
            rpc::handle(&service, &services, &channel, &json!({ "serverId": "s1", "payload": payload }))
                .await
                .map_err(|error| error.message)
        }
    };
    assert_eq!(remote("events:get-status", Value::Null).await, Ok(json!({ "supported": false, "connected": false })));
    assert_eq!(
        remote("events:list-routines", json!({ "owner": agent() })).await,
        Err("Events are not available on this host.".into())
    );
    assert_eq!(
        remote("events:list-routine-runs", json!({ "owner": agent(), "routineId": "r" })).await,
        Err("Events are not available on this host.".into())
    );
}

fn normalize(value: Value) -> Value {
    match value {
        Value::String(text) if text.starts_with("whsec_") => json!(format!("whsec_<{}>", text.len() - 6)),
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, item)| (key, normalize(item))).collect()),
        other => other,
    }
}

async fn record(recording: &mut serde_json::Map<String, Value>, f: &Fixture, name: &str, channel: &str, server: Value, payload: Value) {
    let mut call = json!({ "payload": payload });
    if !server.is_null() {
        call["serverId"] = server;
    }
    let answer = match rpc::handle(&f.service, &f.services, channel, &call).await {
        Ok(value) => json!({ "ok": normalize(value) }),
        Err(error) => json!({ "error": error.ipc_text() }),
    };
    recording.insert(name.into(), answer);
}

/// The cases of `tools/record-events.ts`, answered by the Rust events and compared with the Electron recording.
#[tokio::test]
async fn the_answers_match_the_electron_recording() {
    let expected: serde_json::Map<String, Value> =
        serde_json::from_str(include_str!("fixtures/events.json")).expect("tests/fixtures/events.json");
    let mut got = serde_json::Map::new();
    let local = json!("local");
    let webhook = webhook_input();
    let schedule = json!({
        "owner": agent(), "name": "Daily", "instruction": "Do it", "active": true, "timezone": "UTC",
        "trigger": { "kind": "schedule", "schedule": { "kind": "daily", "time": "09:00" } },
    });
    {
        let f = fixture();
        let g = &mut got;
        record(g, &f, "status", "events:get-status", local.clone(), Value::Null).await;
        record(g, &f, "scope-null", "events:get-status", Value::Null, Value::Null).await;
        record(g, &f, "agent-missing", "events:list-routines", local.clone(), json!({ "owner": { "kind": "agent", "id": "gone" } })).await;
        record(g, &f, "channel-missing", "events:list-routines", local.clone(), json!({ "owner": { "kind": "channel", "id": "gone" } })).await;
        record(g, &f, "owner-invalid", "events:list-routines", local.clone(), json!({ "owner": { "kind": "robot", "id": "a" } })).await;
        record(g, &f, "save-webhook", "events:save-routine", local.clone(), webhook.clone()).await;
        record(g, &f, "list-after-save", "events:list-routines", local.clone(), json!({ "owner": agent() })).await;
        record(g, &f, "save-schedule", "events:save-routine", local.clone(), schedule).await;
        record(g, &f, "rotate-schedule", "events:rotate-secret", local.clone(), json!({ "owner": agent(), "id": "r2" })).await;
        record(g, &f, "set-secret-short", "events:set-secret", local.clone(), json!({ "owner": agent(), "id": "r1", "secret": "too short" })).await;
        record(g, &f, "rotate-missing", "events:rotate-secret", local.clone(), json!({ "owner": agent(), "id": "nope" })).await;
        record(g, &f, "give-channel", "events:give-secret-to-agent", local.clone(), json!({ "owner": { "kind": "channel", "id": "c1" }, "id": "r1" })).await;
        record(g, &f, "activity", "events:list-activity", local.clone(), json!({ "owner": agent(), "routineId": "r1" })).await;
        record(g, &f, "runs-limit", "events:list-routine-runs", local.clone(), json!({ "owner": agent(), "routineId": "r1", "limit": 101 })).await;
        record(g, &f, "activity-gone", "events:list-activity", local.clone(), json!({ "owner": agent(), "routineId": "gone" })).await;
        record(g, &f, "remote-status", "events:get-status", json!("s1"), Value::Null).await;
        record(g, &f, "remote-list", "events:list-routines", json!("s1"), json!({ "owner": agent() })).await;
        record(g, &f, "remote-runs", "events:list-routine-runs", json!("s1"), json!({ "owner": agent(), "routineId": "r" })).await;
        for index in 0..64 {
            f.routes.0.lock().unwrap().push(json!({ "routeId": format!("x{index}"), "owner": agent(), "routineId": "x", "url": "u", "secretCiphertext": "" }));
        }
        record(g, &f, "route-limit", "events:save-routine", local.clone(), webhook.clone()).await;
    }
    {
        let f = fixture();
        let g = &mut got;
        record(g, &f, "test-save", "events:save-routine", local.clone(), webhook.clone()).await;
        let ciphertext = f.agents.0.lock().unwrap().routines[0].1["trigger"]["secretCiphertext"].clone();
        f.routes.0.lock().unwrap().push(json!({ "routeId": "route-1", "owner": agent(), "routineId": "r1", "url": null, "secretCiphertext": ciphertext }));
        let reference = json!({ "owner": agent(), "id": "r1" });
        record(g, &f, "test-started", "events:send-test-event", local.clone(), reference.clone()).await;
        let data = f.agents.0.lock().unwrap().received[0]["data"].clone();
        g.insert("test-event-data".into(), data);
        f.agents.0.lock().unwrap().answer = Some(json!({ "kind": "ignored", "reason": "filter" }));
        record(g, &f, "test-ignored", "events:send-test-event", local.clone(), reference.clone()).await;
        f.agents.0.lock().unwrap().answer = Some(json!({ "kind": "ignored", "reason": "busy" }));
        record(g, &f, "test-busy", "events:send-test-event", local.clone(), reference.clone()).await;
        record(g, &f, "give-agent", "events:give-secret-to-agent", local.clone(), reference.clone()).await;
        f.agents.0.lock().unwrap().fail_key_save = true;
        record(g, &f, "rotate-key-fails", "events:rotate-secret", local.clone(), reference.clone()).await;
        *f.principal.lock().unwrap() = None;
        record(g, &f, "test-signed-out", "events:send-test-event", local.clone(), reference).await;
        g.insert("signature".into(), json!(codebot_workflows::webhook::sign("whsec_test", "1700000000", "d1", br#"{"type":"t"}"#)));
    }
    for (name, value) in &expected {
        assert_eq!(got.get(name), Some(value), "case {name}");
    }
    assert_eq!(got.len(), expected.len());
}
