//! `HostEventsService` (`src/main/host-events-service.ts`): the event routines of this host (routines with a
//! schedule or a webhook trigger, of agents and channels), their signing secrets, the webhook deliveries, and the
//! routes of the webhooks on the signal service.
//!
//! Errors: Electron's `runCauseEffect` throws the cause of a `HostEventsFailure`; here that cause is the
//! [`HostError`] (`eventFailure(text)` is `new Error(text)`; a failure of the shared agent service keeps its
//! reference).
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use base64::Engine;
use codebot_app_services::{AgentService, AppServices};
use codebot_workflows::webhook::{self, Delivery};
use serde_json::{Map, Value, json};

use super::ports::{SecretCipher, WebhookDelivery, WebhookRoutes, WorkflowWebhooks, now_ms};
use super::relay::{HostWebhookRelay, RouteFailure};
use crate::error::HostError;
use crate::ports::BoxFuture;
use crate::service::{from_service, iso_of};
use crate::texts::{Param, text_with};

const DEFAULT_ACTIVITY_LIMIT: u32 = 50;
const DEFAULT_RUN_LIMIT: u32 = 10;
const TEST_EVENT_TYPE: &str = "codebot.test";
/// `WEBHOOK_ROUTES_LIMIT`.
pub const WEBHOOK_ROUTES_LIMIT: usize = 64;
/// `WEBHOOK_DELIVERY_BODY_BYTES_LIMIT`.
pub const WEBHOOK_DELIVERY_BODY_BYTES_LIMIT: usize = 64 * 1024;
/// `STANDARD_WEBHOOKS_FORMAT`.
pub const STANDARD_WEBHOOKS_FORMAT: &str = "standard-webhooks";
/// `WEBHOOK_EVENT_TYPE_MAX_LENGTH`.
const WEBHOOK_EVENT_TYPE_MAX_LENGTH: usize = 256;

/// The live account principal of the webhooks (`webhookPrincipal` of `application-services.ts`: the signed-in user's
/// id, or none).
pub type PrincipalSource = Arc<dyn Fn() -> BoxFuture<'static, Option<String>> + Send + Sync>;

/// A delivery report (`WebhookDeliveryReport`) for the analytics.
pub type DeliveryListener = Arc<dyn Fn(&Value) + Send + Sync>;

/// What the service is made of (`HostEventsServiceOptions`).
pub struct EventsConfig {
    /// The routine records and the agent's API keys (`services.agents()`).
    pub services: AppServices,
    pub routes: Arc<dyn WebhookRoutes>,
    pub cipher: Arc<dyn SecretCipher>,
    pub relay: Arc<dyn HostWebhookRelay>,
    pub principal: PrincipalSource,
    /// The principal at the start (`options.accountPrincipal()` in the constructor).
    pub initial_principal: Option<String>,
    pub workflows: Option<Arc<dyn WorkflowWebhooks>>,
    pub on_delivery: Option<DeliveryListener>,
}

struct Account {
    principal: Option<String>,
    generation: u64,
}

pub struct HostEventsService {
    services: AppServices,
    routes: Arc<dyn WebhookRoutes>,
    cipher: Arc<dyn SecretCipher>,
    relay: Arc<dyn HostWebhookRelay>,
    principal: PrincipalSource,
    workflows: Option<Arc<dyn WorkflowWebhooks>>,
    on_delivery: Option<DeliveryListener>,
    account: Mutex<Account>,
    writes: tokio::sync::Mutex<()>,
    sync: tokio::sync::Mutex<()>,
}

fn invalid() -> HostError {
    HostError::text("error.backend.webhookSettingsInvalid")
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn trigger_kind(record: &Value) -> &str {
    record.get("trigger").and_then(|trigger| trigger.get("kind")).and_then(Value::as_str).unwrap_or_default()
}

/// `webhookSecretKeyName(routineId)`.
pub fn webhook_secret_key_name(routine_id: &str) -> String {
    format!("WEBHOOK_SECRET_{}", routine_id.replace('-', "").to_uppercase())
}

/// `newWebhookSecret()`: `whsec_` and 32 random bytes in base64.
fn new_webhook_secret() -> String {
    let mut bytes = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).unwrap_or_else(|_| {
        // `randomBytes` throws when the system has no random source; the uuid source is the fallback here.
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        bytes[..16].copy_from_slice(a.as_bytes());
        bytes[16..].copy_from_slice(b.as_bytes());
    });
    format!("whsec_{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// `/^[\x21-\x7e]{16,1024}$/u`.
fn is_sender_secret(secret: &str) -> bool {
    let count = secret.chars().count();
    (16..=1024).contains(&count) && secret.chars().all(|c| ('\x21'..='\x7e').contains(&c))
}

/// JavaScript `String.prototype.trim`.
fn js_trim(text: &str) -> &str {
    codebot_workflows::graph::js_trim(text)
}

/// `eventRoutine(owner, record)`: the record without `ownerId`, with the owner and the public trigger (no secret).
pub fn event_routine(owner: &Value, record: &Value) -> Value {
    let mut out = Map::new();
    if let Some(fields) = record.as_object() {
        for (key, value) in fields {
            if key != "ownerId" && key != "trigger" {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    let trigger = &record["trigger"];
    out.insert("owner".into(), owner.clone());
    out.insert(
        "trigger".into(),
        if trigger_kind(record) == "schedule" {
            json!({ "kind": "schedule", "schedule": trigger.get("schedule").cloned().unwrap_or(Value::Null) })
        } else {
            let mut webhook = Map::new();
            webhook.insert("kind".into(), json!("webhook"));
            for key in ["url", "eventType", "filters"] {
                if let Some(value) = trigger.get(key) {
                    webhook.insert(key.into(), value.clone());
                }
            }
            Value::Object(webhook)
        },
    );
    Value::Object(out)
}

/// A JSON object written with JavaScript's key order: array-index keys first (ascending), then the others in
/// insertion order (what `JSON.stringify` of a built object gives).
fn js_ordered(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let is_index = |key: &str| {
                key.parse::<u32>().is_ok_and(|n| n != u32::MAX && n.to_string() == key)
            };
            let mut indices: Vec<(u32, Value)> = Vec::new();
            let mut others = Map::new();
            for (key, value) in map {
                if is_index(&key) {
                    indices.push((key.parse().unwrap_or(0), js_ordered(value)));
                } else {
                    others.insert(key, js_ordered(value));
                }
            }
            indices.sort_by_key(|(n, _)| *n);
            let mut out = Map::new();
            for (n, value) in indices {
                out.insert(n.to_string(), value);
            }
            out.extend(others);
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(js_ordered).collect()),
        other => other,
    }
}

/// `testEventData(filters)`: an object that every filter of the trigger matches.
pub fn test_event_data(filters: &[Value]) -> Value {
    let mut root = Map::new();
    for filter in filters {
        let pointer = filter.get("pointer").and_then(Value::as_str).unwrap_or_default();
        let value = filter.get("value").cloned().unwrap_or(Value::Null);
        if pointer.is_empty() {
            return value;
        }
        let mut tokens: Vec<String> =
            pointer[1..].split('/').map(|token| token.replace("~1", "/").replace("~0", "~")).collect();
        let last = tokens.pop().unwrap_or_default();
        let mut node = &mut root;
        for token in tokens {
            let child = node.entry(token).or_insert(Value::Null);
            if !child.is_object() {
                *child = Value::Object(Map::new());
            }
            node = match child {
                Value::Object(map) => map,
                _ => unreachable!("the child was made an object above"),
            };
        }
        node.insert(last, value);
    }
    js_ordered(Value::Object(root))
}

/// `isEventJsonValue(value)`: depth 32, 10,000 values, 10,000 items or keys per array or object.
pub fn is_event_json_value(value: &Value) -> bool {
    fn check(value: &Value, depth: usize, budget: &mut i64) -> bool {
        if depth > 32 || *budget <= 0 {
            return false;
        }
        *budget -= 1;
        match value {
            Value::Null | Value::String(_) | Value::Bool(_) => true,
            Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
            Value::Array(items) => items.len() <= 10_000 && items.iter().all(|item| check(item, depth + 1, budget)),
            Value::Object(map) => map.len() <= 10_000 && map.values().all(|item| check(item, depth + 1, budget)),
        }
    }
    check(value, 0, &mut 10_000)
}

/// `isEventType`: a string of 1 to 256 UTF-16 units.
fn is_event_type(value: &Value) -> bool {
    value.as_str().is_some_and(|text| (1..=WEBHOOK_EVENT_TYPE_MAX_LENGTH).contains(&codebot_workflows::js_len(text)))
}

fn date_parses(text: &str) -> bool {
    codebot_workflows::jsdate::parse(text).is_some_and(|ms| !ms.is_nan())
}

/// `parseJsonObject(body)`: a JSON object of UTF-8 text (a byte order mark is dropped, as `TextDecoder` does).
fn parse_json_object(body: &[u8]) -> Option<Map<String, Value>> {
    let text = std::str::from_utf8(body).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// A decoded delivery body (`DecodedWebhookBody`).
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedBody {
    pub event_type: String,
    pub occurred_at: Option<String>,
    pub data: Value,
}

/// `decodeWebhookBody`: `{ type, occurredAt?, data? }`.
pub fn decode_webhook_body(body: &[u8]) -> Option<DecodedBody> {
    let value = parse_json_object(body)?;
    let event_type = value.get("type").filter(|t| is_event_type(t))?.as_str()?.to_string();
    let occurred_at = match value.get("occurredAt") {
        None => None,
        Some(Value::String(at)) if date_parses(at) => Some(at.clone()),
        Some(_) => return None,
    };
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    if !is_event_json_value(&data) {
        return None;
    }
    Some(DecodedBody { event_type, occurred_at, data })
}

/// `decodeStandardWebhookBody`: the whole body is the data; `timestamp` is the time when it is an ISO date.
pub fn decode_standard_webhook_body(body: &[u8]) -> Option<DecodedBody> {
    let value = parse_json_object(body)?;
    let event_type = value.get("type").filter(|t| is_event_type(t))?.as_str()?.to_string();
    let data = Value::Object(value);
    if !is_event_json_value(&data) {
        return None;
    }
    let occurred_at = data
        .get("timestamp")
        .and_then(Value::as_str)
        .filter(|at| is_iso_date_prefix(at) && date_parses(at))
        .map(str::to_string);
    Some(DecodedBody { event_type, occurred_at, data })
}

/// `/^\d{4}-\d{2}-\d{2}T/u`.
fn is_iso_date_prefix(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 11
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && bytes[10] == b'T'
}

/// `Buffer.from(text, "base64")`: the base64 and base64url letters up to the first `=`, other characters skipped, a
/// trailing lone letter dropped.
pub fn node_base64(text: &str) -> Vec<u8> {
    let letters: String = text
        .chars()
        .take_while(|c| *c != '=')
        .filter_map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => Some(c),
            '-' => Some('+'),
            '_' => Some('/'),
            _ => None,
        })
        .collect();
    let usable = if letters.len() % 4 == 1 { &letters[..letters.len() - 1] } else { &letters[..] };
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(usable).unwrap_or_default()
}

/// What a processed delivery gave (`ProcessedDelivery`).
#[derive(Debug, Clone, PartialEq)]
struct Processed {
    status: u16,
    received: Option<Value>,
    refusal: Option<&'static str>,
    owner_kind: Option<String>,
    authenticated: bool,
}

fn refused(status: u16, refusal: &'static str, owner_kind: Option<String>, authenticated: bool) -> Processed {
    Processed { status, received: None, refusal: Some(refusal), owner_kind, authenticated }
}

/// `updatedOwners.set(ownerKey, owner)`: the owners in the order of their first change.
fn note_owner(owners: &mut Vec<(String, Value)>, owner: &Value) {
    let key = format!("{}:{}", text(owner, "kind"), text(owner, "id"));
    if !owners.iter().any(|(known, _)| *known == key) {
        owners.push((key, owner.clone()));
    }
}

/// `deliveryStatus(result)`.
fn delivery_status(received: &Value) -> u16 {
    match received.get("kind").and_then(Value::as_str).unwrap_or_default() {
        "started" | "ignored" => 202,
        "duplicate" => 200,
        "gone" => 404,
        "too-large" => 413,
        "bad-answer" => 400,
        _ => 503,
    }
}

/// `deliveryResult(received)`.
fn delivery_result(received: &Value) -> String {
    match received.get("kind").and_then(Value::as_str).unwrap_or_default() {
        "too-large" => "too_large".into(),
        "bad-answer" => "bad_body".into(),
        kind => kind.into(),
    }
}

/// `deliveryAgeMs(timestamp, now)`: `Number(timestamp)` seconds.
fn delivery_age_ms(timestamp: &str, now: f64) -> Option<f64> {
    let trimmed = js_trim(timestamp);
    let seconds = if trimmed.is_empty() { 0.0 } else { trimmed.parse::<f64>().ok()? };
    seconds.is_finite().then(|| (now - seconds * 1000.0).max(0.0))
}

/// `runIdOf(run)`.
fn run_id_of(run: Option<&Value>) -> Value {
    match run.and_then(|run| run.get("id")).and_then(Value::as_str) {
        Some(id) => json!(id),
        None => Value::Null,
    }
}

impl HostEventsService {
    pub fn new(config: EventsConfig) -> Arc<Self> {
        Arc::new(Self {
            services: config.services,
            routes: config.routes,
            cipher: config.cipher,
            relay: config.relay,
            principal: config.principal,
            workflows: config.workflows,
            on_delivery: config.on_delivery,
            account: Mutex::new(Account { principal: config.initial_principal, generation: 0 }),
            writes: tokio::sync::Mutex::new(()),
            sync: tokio::sync::Mutex::new(()),
        })
    }

    fn agents(&self) -> Arc<dyn AgentService> {
        self.services.agents()
    }

    fn account(&self) -> MutexGuard<'_, Account> {
        self.account.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn live_principal(&self) -> Option<String> {
        (self.principal)().await
    }

    /// `getStatus()`.
    pub fn get_status(&self) -> Value {
        json!({ "supported": true, "connected": self.relay.connected() })
    }

    /// `listRoutines(input)`.
    pub async fn list_routines(&self, input: &Value) -> Result<Value, HostError> {
        let owner = &input["owner"];
        self.require_owner(owner).await?;
        let records = self.agents().list_routine_records(owner.clone()).await.map_err(from_service)?;
        Ok(Value::Array(records.iter().map(|record| event_routine(owner, record)).collect()))
    }

    /// `saveRoutine(input)`.
    pub async fn save_routine(&self, input: &Value) -> Result<Value, HostError> {
        let owner = &input["owner"];
        let (saved, secret) = self.save_record(input).await?;
        self.sync_routes(false).await;
        let id = text(&saved, "id");
        let current = self.agents().get_routine_record(owner.clone(), &id).await.map_err(from_service)?;
        let current = current.unwrap_or(saved);
        Ok(json!({ "routine": event_routine(owner, &current), "secret": secret }))
    }

    /// `deleteRoutine(input)`.
    pub async fn delete_routine(&self, input: &Value) -> Result<(), HostError> {
        let _writes = self.writes.lock().await;
        self.agents().delete_routine_record(input["owner"].clone(), &text(input, "id")).await.map_err(from_service)
    }

    /// `testRoutine(input)`.
    pub async fn test_routine(&self, input: &Value) -> Result<(), HostError> {
        self.agents().test_routine_record(input["owner"].clone(), &text(input, "id")).await.map_err(from_service)
    }

    /// `rotateSecret(input)`.
    pub async fn rotate_secret(&self, input: &Value) -> Result<Value, HostError> {
        let _writes = self.writes.lock().await;
        let routine = self.require_routine(&input["owner"], &text(input, "id")).await?;
        if trigger_kind(&routine) != "webhook" {
            return Err(invalid());
        }
        let secret = new_webhook_secret();
        self.replace_secret(input, &secret, false).await?;
        Ok(json!({ "secret": secret }))
    }

    /// `giveSecretToAgent(input)`.
    pub async fn give_secret_to_agent(&self, input: &Value) -> Result<Value, HostError> {
        let _writes = self.writes.lock().await;
        if input["owner"]["kind"] != "agent" {
            return Err(invalid());
        }
        let id = text(input, "id");
        let routine = self.require_routine(&input["owner"], &id).await?;
        if trigger_kind(&routine) != "webhook" {
            return Err(invalid());
        }
        self.replace_secret(input, &new_webhook_secret(), true).await?;
        Ok(json!({ "name": webhook_secret_key_name(&id) }))
    }

    /// `setSecret(input)`: the sender's own signing secret.
    pub async fn set_secret(&self, input: &Value) -> Result<(), HostError> {
        let _writes = self.writes.lock().await;
        let secret = js_trim(input.get("secret").and_then(Value::as_str).unwrap_or_default()).to_string();
        if !is_sender_secret(&secret) {
            return Err(HostError::text("error.backend.webhookSenderSecretInvalid"));
        }
        let routine = self.require_routine(&input["owner"], &text(input, "id")).await?;
        if trigger_kind(&routine) != "webhook" {
            return Err(invalid());
        }
        self.replace_secret(input, &secret, false).await
    }

    /// `rotateWorkflowSecret(input: WorkflowTriggerInput)`: `{ secret }` for the webhook trigger of a workflow.
    pub async fn rotate_workflow_secret(&self, input: &Value) -> Result<Value, HostError> {
        let workflow_id = text(input, "workflowId");
        let secret = self.write_workflow_secret(&workflow_id, &text(input, "nodeId")).await?;
        self.sync_routes(false).await;
        if let Some(workflows) = &self.workflows {
            workflows.changed(&workflow_id);
        }
        Ok(json!({ "secret": secret }))
    }

    /// `listActivity(input)`.
    pub async fn list_activity(&self, input: &Value) -> Result<Value, HostError> {
        let routine_id = text(input, "routineId");
        self.require_routine(&input["owner"], &routine_id).await?;
        let limit = input.get("limit").and_then(Value::as_u64).map_or(DEFAULT_ACTIVITY_LIMIT, |limit| limit as u32);
        let kind = text(&input["owner"], "kind");
        self.routes.list_receipts(&kind, &routine_id, limit).map(Value::Array)
    }

    /// `listRoutineRuns(input)`.
    pub async fn list_routine_runs(&self, input: &Value) -> Result<Value, HostError> {
        let routine_id = text(input, "routineId");
        self.require_routine(&input["owner"], &routine_id).await?;
        let limit = input.get("limit").and_then(Value::as_u64).map_or(DEFAULT_RUN_LIMIT, |limit| limit as u32);
        let runs = self
            .agents()
            .list_routine_record_runs(input["owner"].clone(), &routine_id, limit)
            .await
            .map_err(from_service)?;
        Ok(Value::Array(runs))
    }

    /// `receive(input)`: a delivery of the signal ingress; the answer is the status for the relay.
    pub async fn receive(&self, delivery: &WebhookDelivery) -> Result<u16, HostError> {
        self.deliver(delivery, false).await.map(|processed| processed.status)
    }

    /// `sendTestEvent(input)`: a signed test event through the same delivery path.
    pub async fn send_test_event(&self, input: &Value) -> Result<Value, HostError> {
        let owner = &input["owner"];
        let id = text(input, "id");
        let routine = self.require_routine(owner, &id).await?;
        if trigger_kind(&routine) != "webhook" {
            return Err(invalid());
        }
        let route = self.require_route(owner, &id)?;
        let secret = self.cipher.decrypt(&node_base64(&text(&route, "secretCiphertext")))?;
        self.cipher.register_secret(&secret);
        let trigger = &routine["trigger"];
        let event_type = trigger.get("eventType").and_then(Value::as_str).unwrap_or(TEST_EVENT_TYPE).to_string();
        let filters = trigger.get("filters").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut body = Map::new();
        body.insert("type".into(), json!(event_type));
        body.insert("data".into(), test_event_data(&filters));
        let body = serde_json::to_vec(&Value::Object(body)).unwrap_or_default();
        let timestamp = format!("{}", (now_ms() / 1000.0).floor() as i64);
        let delivery_id = format!("codebot-test-{}", uuid::Uuid::new_v4());
        let signature = webhook::sign(&secret, &timestamp, &delivery_id, &body);
        let delivery = WebhookDelivery {
            route_id: text(&route, "routeId"),
            delivery_id,
            timestamp,
            signature,
            body,
            format: None,
        };
        let processed = self.deliver(&delivery, true).await?;
        let received = processed.received.as_ref();
        let kind = received.and_then(|r| r.get("kind")).and_then(Value::as_str);
        if kind == Some("started") {
            let run = received.and_then(|r| r.get("run"));
            return Ok(json!({ "eventType": event_type, "status": "started", "reason": null, "runId": run_id_of(run) }));
        }
        let reason = received.and_then(|r| r.get("reason")).cloned().unwrap_or(Value::Null);
        if kind == Some("ignored") && reason != "busy" && reason != "refused" {
            return Ok(json!({ "eventType": event_type, "status": "ignored", "reason": reason, "runId": null }));
        }
        Err(HostError::text(if processed.status == 503 {
            "error.backend.webhookTestUnavailable"
        } else {
            "error.backend.webhookTestFailed"
        }))
    }

    /// `setAccountPrincipal(principalId)`.
    pub fn set_account_principal(&self, principal: Option<String>) {
        let active = {
            let mut account = self.account();
            if account.principal == principal {
                return;
            }
            account.principal = principal;
            account.generation += 1;
            account.principal.is_some()
        };
        self.relay.set_account_active(active);
    }

    /// `syncRoutes({ all })`: the routes of the signal service brought in line with the stored routes. True when every
    /// route is ready; a failure is logged and gives false (the runtime tries again later).
    pub async fn sync_routes(&self, all: bool) -> bool {
        let _sync = self.sync.lock().await;
        match self.sync_routes_now(all).await {
            Ok(ready) => ready,
            Err(error) => {
                tracing::warn!(error = %error, "Webhook routes could not be read. Local settings were retained.");
                false
            }
        }
    }

    async fn sync_routes_now(&self, all: bool) -> Result<bool, HostError> {
        let (sync_principal, sync_generation) = {
            let account = self.account();
            (account.principal.clone(), account.generation)
        };
        // `isCurrent()`, and the sign-out check that follows each of its uses.
        enum Check {
            Stale,
            SignedOut,
            Go,
        }
        let check = || {
            let sync_principal = sync_principal.clone();
            async move {
                let live = self.live_principal().await;
                let current = {
                    let account = self.account();
                    sync_generation == account.generation && sync_principal == account.principal
                } && sync_principal == live;
                if !current {
                    Check::Stale
                } else if live.is_none() {
                    Check::SignedOut
                } else {
                    Check::Go
                }
            }
        };
        let is_current = || {
            let sync_principal = sync_principal.clone();
            async move {
                let live = self.live_principal().await;
                let account = self.account();
                sync_generation == account.generation && sync_principal == account.principal && sync_principal == live
            }
        };
        match check().await {
            Check::Stale => return Ok(true),
            Check::SignedOut => {
                self.relay.set_enabled(false);
                return Ok(true);
            }
            Check::Go => {}
        }
        let mut failed = false;
        let mut changed = false;
        for route_id in self.routes.pending_revocations()? {
            match check().await {
                Check::Stale => return Ok(true),
                Check::SignedOut => {
                    self.relay.set_enabled(false);
                    return Ok(true);
                }
                Check::Go => {}
            }
            let revoked = self.relay.revoke_route(&route_id).await;
            if !is_current().await {
                return Ok(true);
            }
            if revoked.is_err() {
                failed = true;
            } else {
                changed = true;
                self.routes.clear_revocation(&route_id)?;
            }
        }
        let current = self.routes.list()?;
        let mut updated_owners: Vec<(String, Value)> = Vec::new();
        let mut host_checked = false;
        for route in &current {
            match check().await {
                Check::Stale => return Ok(true),
                Check::SignedOut => {
                    self.relay.set_enabled(false);
                    return Ok(true);
                }
                Check::Go => {}
            }
            let stored_url = route.get("url").and_then(Value::as_str).map(str::to_string);
            if !all && stored_url.is_some() {
                continue;
            }
            if !host_checked {
                host_checked = true;
                self.relay.ensure_host().await;
                if !is_current().await {
                    return Ok(true);
                }
            }
            let owner = &route["owner"];
            let mut route_id = text(route, "routeId");
            let mut url = stored_url;
            let mut registered = self.relay.register_route(&route_id).await;
            if !is_current().await {
                return Ok(true);
            }
            if registered == Err(RouteFailure::Conflict) {
                let Some(replacement) = self.routes.replace_route_id(&route_id)? else { continue };
                route_id = replacement;
                url = None;
                note_owner(&mut updated_owners, owner);
                registered = self.relay.register_route(&route_id).await;
                if !is_current().await {
                    return Ok(true);
                }
            }
            match registered {
                Err(_) => failed = true,
                Ok(registered_url) if Some(&registered_url) != url.as_ref() => {
                    changed = true;
                    self.routes.set_url(&route_id, Some(&registered_url))?;
                    note_owner(&mut updated_owners, owner);
                }
                Ok(_) => {}
            }
        }
        match check().await {
            Check::Stale => return Ok(true),
            Check::SignedOut => {
                self.relay.set_enabled(false);
                return Ok(true);
            }
            Check::Go => {}
        }
        let enabled = !current.is_empty();
        if changed && enabled {
            self.relay.refresh();
        }
        self.relay.set_enabled(enabled);
        for (_, owner) in updated_owners {
            if owner["kind"] == "workflow" {
                if let Some(workflows) = &self.workflows {
                    workflows.changed(&text(&owner, "id"));
                }
            } else {
                self.agents().routine_records_changed(owner).await;
            }
        }
        if failed {
            tracing::warn!("Some webhook routes are not ready. Local settings were retained.");
        }
        Ok(!failed)
    }

    /// `#deliver(input, test)`: processes a delivery and reports it.
    async fn deliver(&self, input: &WebhookDelivery, test: bool) -> Result<Processed, HostError> {
        let started = Instant::now();
        let outcome = self.process(input).await;
        if let Some(listener) = &self.on_delivery {
            let processed = outcome.as_ref().ok();
            let received = processed.and_then(|p| p.received.as_ref());
            let result = match processed {
                Some(p) => match (p.refusal, received) {
                    (Some(refusal), _) => refusal.to_string(),
                    (None, Some(received)) => delivery_result(received),
                    (None, None) => "failed".into(),
                },
                None => "failed".into(),
            };
            let ignored_reason = received
                .filter(|r| r.get("kind").and_then(Value::as_str) == Some("ignored"))
                .and_then(|r| r.get("reason").cloned())
                .unwrap_or(Value::Null);
            let age = processed
                .filter(|p| p.authenticated)
                .and_then(|_| delivery_age_ms(&input.timestamp, now_ms()));
            let format =
                if input.format.as_deref() == Some(STANDARD_WEBHOOKS_FORMAT) { "standard" } else { "codebot" };
            listener(&json!({
                "ownerKind": processed.and_then(|p| p.owner_kind.clone()),
                "format": format,
                "result": result,
                "ignoredReason": ignored_reason,
                "status": processed.map_or(503, |p| p.status),
                "bodyBytes": input.body.len(),
                "handleMs": started.elapsed().as_secs_f64() * 1000.0,
                "ageMs": age,
                "test": test,
            }));
        }
        outcome
    }

    /// `#process(input)`.
    async fn process(&self, input: &WebhookDelivery) -> Result<Processed, HostError> {
        if self.live_principal().await.is_none() {
            return Ok(refused(503, "signed_out", None, false));
        }
        if input.body.len() > WEBHOOK_DELIVERY_BODY_BYTES_LIMIT {
            return Ok(refused(413, "too_large", None, false));
        }
        let Some(route) = self.routes.find(&input.route_id)? else {
            return Ok(refused(404, "unknown_route", None, false));
        };
        let owner = route["owner"].clone();
        let owner_kind = Some(text(&owner, "kind"));
        let secret = match self.cipher.decrypt(&node_base64(&text(&route, "secretCiphertext"))) {
            Ok(secret) => {
                self.cipher.register_secret(&secret);
                secret
            }
            Err(_) => {
                tracing::warn!("A webhook signing secret could not be decrypted.");
                return Ok(refused(503, "secret_unreadable", owner_kind, false));
            }
        };
        let standard = input.format.as_deref() == Some(STANDARD_WEBHOOKS_FORMAT);
        let delivery =
            Delivery { timestamp: &input.timestamp, delivery_id: &input.delivery_id, body: &input.body, now_ms: now_ms() as i64 };
        let verified = if standard {
            webhook::verify_standard(&secret, &delivery, &input.signature)
        } else {
            webhook::verify_native(&secret, &delivery, &input.signature)
        };
        if verified.is_err() {
            return Ok(refused(401, "bad_signature", owner_kind, false));
        }
        let body = if standard { decode_standard_webhook_body(&input.body) } else { decode_webhook_body(&input.body) };
        let Some(body) = body else {
            return Ok(refused(400, "bad_body", owner_kind, true));
        };
        let received_at = iso_of(now_ms())?;
        let event = json!({
            "deliveryId": input.delivery_id,
            "eventType": body.event_type,
            "data": body.data,
            "occurredAt": body.occurred_at.unwrap_or_else(|| received_at.clone()),
            "receivedAt": received_at,
        });
        let routine_id = text(&route, "routineId");
        let received = if owner["kind"] == "workflow" {
            match &self.workflows {
                None => json!({ "kind": "gone" }),
                Some(workflows) => {
                    workflows
                        .receive(json!({ "workflowId": owner["id"], "nodeId": routine_id, "event": event }))
                        .await?
                }
            }
        } else {
            self.agents().receive_routine_webhook(owner, &routine_id, event).await.map_err(from_service)?
        };
        Ok(Processed {
            status: delivery_status(&received),
            received: Some(received),
            refusal: None,
            owner_kind,
            authenticated: true,
        })
    }

    /// `#saveRecord(input)`: the record saved, and the new signing secret of a new webhook route.
    async fn save_record(&self, input: &Value) -> Result<(Value, Value), HostError> {
        let _writes = self.writes.lock().await;
        let owner = &input["owner"];
        let trigger = &input["trigger"];
        self.require_owner(owner).await?;
        let id = input.get("id").and_then(Value::as_str);
        let existing = match id {
            Some(id) => Some(self.require_routine(owner, id).await?),
            None => None,
        };
        let mut secret = Value::Null;
        let record_trigger = if trigger["kind"] == "schedule" {
            json!({ "kind": "schedule", "schedule": trigger["schedule"] })
        } else {
            let mut secret_ciphertext = Value::Null;
            if existing.as_ref().map(trigger_kind) != Some("webhook") {
                if self.routes.list()?.len() >= WEBHOOK_ROUTES_LIMIT {
                    return Err(HostError::plain(text_with(
                        "error.backend.webhookRouteLimit",
                        &[("limit", Param::Number(WEBHOOK_ROUTES_LIMIT as f64))],
                    )));
                }
                let new_secret = new_webhook_secret();
                secret_ciphertext = json!(self.encrypt(&new_secret)?);
                secret = json!(new_secret);
            }
            json!({
                "kind": "webhook",
                "eventType": trigger["eventType"],
                "filters": trigger["filters"],
                "secretCiphertext": secret_ciphertext,
            })
        };
        let mut record = Map::new();
        for key in ["name", "instruction", "active", "timezone"] {
            record.insert(key.into(), input[key].clone());
        }
        record.insert("trigger".into(), record_trigger);
        for key in ["limitPolicy", "missedPolicy", "runIn"] {
            if let Some(value) = input.get(key) {
                record.insert(key.into(), value.clone());
            }
        }
        let saved =
            self.agents().save_routine_record(owner.clone(), id, Value::Object(record)).await.map_err(from_service)?;
        if let Some(existing) = &existing
            && (trigger_kind(existing) == "webhook") != (trigger["kind"] == "webhook")
        {
            self.drop_agent_key(owner, &text(existing, "id")).await;
        }
        Ok((saved, secret))
    }

    /// `#writeWorkflowSecret(input)`.
    async fn write_workflow_secret(&self, workflow_id: &str, node_id: &str) -> Result<String, HostError> {
        let _writes = self.writes.lock().await;
        let known = self.routes.has_workflow_route(workflow_id, node_id)?;
        if !known && self.routes.list()?.len() >= WEBHOOK_ROUTES_LIMIT {
            return Err(HostError::plain(text_with(
                "error.backend.webhookRouteLimit",
                &[("limit", Param::Number(WEBHOOK_ROUTES_LIMIT as f64))],
            )));
        }
        let secret = new_webhook_secret();
        let ciphertext = self.encrypt(&secret)?;
        if !self.routes.rotate_workflow_secret(workflow_id, node_id, &ciphertext)? {
            return Err(HostError::text("error.workflow.webhookMissing"));
        }
        Ok(secret)
    }

    /// `#replaceSecret(input, secret, give)`: the new secret on the route, and in the agent's API keys when the agent
    /// keeps it there (`give`, or it has the key already).
    async fn replace_secret(&self, input: &Value, secret: &str, give: bool) -> Result<(), HostError> {
        let owner = &input["owner"];
        let id = text(input, "id");
        let old = self.require_route(owner, &id)?;
        let agent = (owner["kind"] == "agent").then(|| text(owner, "id"));
        let name = webhook_secret_key_name(&id);
        let keep = match &agent {
            Some(agent_id) => give || self.agents().has_agent_webhook_key(agent_id, &name).await.map_err(from_service)?,
            None => false,
        };
        let ciphertext = self.encrypt(secret)?;
        self.routes.rotate_secret(owner, &id, &ciphertext)?;
        let Some(agent_id) = agent.filter(|_| keep) else { return Ok(()) };
        if let Err(error) = self.agents().save_agent_webhook_key(&agent_id, &name, secret).await {
            if self.routes.rotate_secret(owner, &id, &text(&old, "secretCiphertext")).is_err() {
                tracing::warn!("A webhook routine did not get its old signing secret back.");
            }
            return Err(from_service(error));
        }
        Ok(())
    }

    /// `#dropAgentKey(input)` (`removeWebhookSecretKey`): a failure is only logged.
    async fn drop_agent_key(&self, owner: &Value, routine_id: &str) {
        if owner["kind"] != "agent" {
            return;
        }
        let agent_id = text(owner, "id");
        let name = webhook_secret_key_name(routine_id);
        let agents = self.agents();
        let removed = match agents.has_agent_webhook_key(&agent_id, &name).await {
            Ok(true) => agents.remove_agent_webhook_key(&agent_id, &name).await,
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        if removed.is_err() {
            tracing::warn!("The key of an old webhook routine signing secret was not removed.");
        }
    }

    /// `#requireOwner(owner)`.
    async fn require_owner(&self, owner: &Value) -> Result<(), HostError> {
        if self.agents().routine_owner_exists(owner.clone()).await.map_err(from_service)? {
            return Ok(());
        }
        Err(HostError::text(if owner["kind"] == "agent" {
            "error.storage.agentMissing"
        } else {
            "error.backend.channelNotFound"
        }))
    }

    /// `#requireRoutine(ref)`.
    async fn require_routine(&self, owner: &Value, id: &str) -> Result<Value, HostError> {
        let routine = self.agents().get_routine_record(owner.clone(), id).await.map_err(from_service)?;
        routine.ok_or_else(|| HostError::text("error.backend.routineGone"))
    }

    /// `#requireRoute(ref)`.
    fn require_route(&self, owner: &Value, id: &str) -> Result<Value, HostError> {
        let route = self.routes.list()?.into_iter().find(|route| {
            text(route, "routineId") == id
                && route["owner"]["kind"] == owner["kind"]
                && route["owner"]["id"] == owner["id"]
        });
        route.ok_or_else(|| HostError::text("error.backend.routineGone"))
    }

    /// `#encrypt(secret)`: the ciphertext in base64.
    fn encrypt(&self, secret: &str) -> Result<String, HostError> {
        self.cipher.register_secret(secret);
        self.cipher.encrypt(secret).map(|sealed| base64::engine::general_purpose::STANDARD.encode(sealed))
    }

    /// The owners whose routes the runtime syncs again when they go (`agents-changed`, `channels-changed`).
    pub(crate) async fn owner_exists(&self, owner: &Value) -> bool {
        self.agents().routine_owner_exists(owner.clone()).await.unwrap_or(false)
    }
}

/// The ids of the agents of an `agents-changed` event.
pub(crate) fn agent_ids(agents: &Value) -> HashSet<String> {
    agents
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|agent| agent.get("id").and_then(Value::as_str).map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_data_matches_every_filter() {
        let filters = vec![
            json!({ "pointer": "/action", "value": "opened" }),
            json!({ "pointer": "/pull_request/user/login", "value": "octo" }),
            json!({ "pointer": "/a~1b/~0c", "value": 1 }),
            json!({ "pointer": "/action/x", "value": true }),
            json!({ "pointer": "/z", "value": null }),
            json!({ "pointer": "/2", "value": 2 }),
            json!({ "pointer": "/1", "value": 1 }),
        ];
        assert_eq!(
            serde_json::to_string(&test_event_data(&filters)).unwrap(),
            r#"{"1":1,"2":2,"action":{"x":true},"pull_request":{"user":{"login":"octo"}},"a/b":{"~c":1},"z":null}"#
        );
        let root = vec![json!({ "pointer": "/a", "value": 1 }), json!({ "pointer": "", "value": "all" })];
        assert_eq!(test_event_data(&root), json!("all"));
    }

    #[test]
    fn the_bodies_decode_as_in_electron() {
        let native = decode_webhook_body(br#"{"type":"push","occurredAt":"2026-01-01T00:00:00Z","data":{"a":1}}"#);
        assert_eq!(
            native,
            Some(DecodedBody {
                event_type: "push".into(),
                occurred_at: Some("2026-01-01T00:00:00Z".into()),
                data: json!({ "a": 1 })
            })
        );
        assert_eq!(decode_webhook_body(br#"{"type":"push"}"#).unwrap().data, Value::Null);
        assert_eq!(decode_webhook_body(br#"{"type":"push","occurredAt":"soon"}"#), None);
        assert_eq!(decode_webhook_body(br#"{"type":""}"#), None);
        assert_eq!(decode_webhook_body(b"[1]"), None);
        assert_eq!(decode_webhook_body(b"\xff"), None);
        let standard = decode_standard_webhook_body(br#"{"type":"t","timestamp":"2026-01-01T00:00:00Z"}"#).unwrap();
        assert_eq!(standard.occurred_at.as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(standard.data, json!({ "type": "t", "timestamp": "2026-01-01T00:00:00Z" }));
        let bare = decode_standard_webhook_body(br#"{"type":"t","timestamp":"1700000000"}"#).unwrap();
        assert_eq!(bare.occurred_at, None);
        let mut deep = json!(1);
        for _ in 0..33 {
            deep = json!([deep]);
        }
        assert!(!is_event_json_value(&deep));
    }

    #[test]
    fn records_become_event_routines() {
        let record = json!({
            "id": "r1", "ownerId": "a1", "name": "N", "instruction": "I", "active": true, "timezone": "UTC",
            "trigger": { "kind": "webhook", "url": null, "eventType": null, "filters": [], "secretCiphertext": "x" },
            "createdAt": "c", "updatedAt": "u",
        });
        let owner = json!({ "kind": "agent", "id": "a1" });
        assert_eq!(
            serde_json::to_string(&event_routine(&owner, &record)).unwrap(),
            r#"{"id":"r1","name":"N","instruction":"I","active":true,"timezone":"UTC","createdAt":"c","updatedAt":"u","owner":{"kind":"agent","id":"a1"},"trigger":{"kind":"webhook","url":null,"eventType":null,"filters":[]}}"#
        );
        assert_eq!(webhook_secret_key_name("ab-cd-12"), "WEBHOOK_SECRET_ABCD12");
        assert!(new_webhook_secret().starts_with("whsec_"));
        assert_eq!(new_webhook_secret().len(), "whsec_".len() + 44);
        assert!(is_sender_secret("0123456789abcdef"));
        assert!(!is_sender_secret("0123456789 abcdef"));
        assert!(!is_sender_secret("short"));
        assert_eq!(node_base64("aGVsbG8"), b"hello");
        assert_eq!(node_base64("aGVs bG8=junk"), b"hello");
        assert_eq!(delivery_age_ms("10", 15_000.0), Some(5_000.0));
        assert_eq!(delivery_age_ms("x", 15_000.0), None);
    }
}
