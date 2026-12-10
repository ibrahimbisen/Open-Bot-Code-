//! The remote branch of the event channels (`events-handlers.ts`): the admin event routes of another host, its
//! routines that run once (`routines-once-v1`, `@codebot/team-client/routines-once`), run places and pause reasons;
//! and the answer checks of `@codebot/contracts/ipc-events` (`decodeEventRoutines`, ...). An answer that a check
//! refuses fails as `RemoteServerClient` makes it fail (`error.remote.unsafeData`, reference `code/protocol_error`).
use std::collections::HashMap;
use std::sync::Arc;

use codebot_app_services::servers::{Decoder, RemoteRequestInit, TEXT_UNSAFE_DATA};
use codebot_app_services::{RemoteServers, ServiceError};
use codebot_workflows::schedule::Schedule;
use serde_json::{Map, Value, json};

use crate::error::HostError;
use crate::service::from_service;

pub const EVENTS_CAPABILITY: &str = "events-v1";
pub const ROUTINE_RECOVERY_CAPABILITY: &str = "routine-recovery-v1";
pub const ROUTINE_PAUSE_REASONS_CAPABILITY: &str = "routine-pause-reasons-v1";
pub const ROUTINE_RUN_PLACE_CAPABILITY: &str = "routine-run-place-v1";
pub const ROUTINES_ONCE_CAPABILITY: &str = "routines-once-v1";
pub const WEBHOOK_TESTS_CAPABILITY: &str = "webhook-tests-v1";
pub const WEBHOOK_SENDER_SECRET_CAPABILITY: &str = "webhook-sender-secret-v1";
pub const WEBHOOK_AGENT_SECRET_CAPABILITY: &str = "webhook-agent-secret-v1";

/// `EVENTS_ROUTES`.
pub mod events_routes {
    pub const STATUS: &str = "/v1/admin/events/status";
    pub const LIST_ROUTINES: &str = "/v1/admin/events/routines/list";
    pub const SAVE_ROUTINE: &str = "/v1/admin/events/routines/save";
    pub const DELETE_ROUTINE: &str = "/v1/admin/events/routines/delete";
    pub const TEST_ROUTINE: &str = "/v1/admin/events/routines/test";
    pub const ROTATE_SECRET: &str = "/v1/admin/events/routines/rotate-secret";
    pub const LIST_ACTIVITY: &str = "/v1/admin/events/activity";
}
/// `ROUTINE_RECOVERY_ROUTES`.
pub mod recovery_routes {
    pub const LIST_ROUTINES: &str = "/v1/admin/routine-recovery/routines/list";
    pub const SAVE_ROUTINE: &str = "/v1/admin/routine-recovery/routines/save";
    pub const LIST_RUNS: &str = "/v1/admin/routine-recovery/runs";
}
const RUN_PLACES_LIST: &str = "/v1/routine-run-places";
const RUN_PLACES_SET: &str = "/v1/routine-run-places/set";
const PAUSE_REASONS_LIST: &str = "/v1/routine-pause-reasons";
const ONCE_LIST: &str = "/v1/routines-once/list";
const ONCE_CREATE: &str = "/v1/routines-once/create";
const ONCE_UPDATE: &str = "/v1/routines-once/update";
const SENDER_SECRET_SET: &str = "/v1/admin/events/routines/set-secret";
const AGENT_SECRET_GIVE: &str = "/v1/admin/events/routines/give-secret-to-agent";
const WEBHOOK_TESTS_SEND: &str = "/v1/admin/webhook-tests/send";
/// `INPUT_LIMITS.identifier`.
const IDENTIFIER: usize = 128;
/// `EVENT_DELIVERY_ID_MAX_LENGTH`.
const EVENT_DELIVERY_ID_MAX_LENGTH: usize = 512;

type Checked = Result<Value, String>;

fn js_len(text: &str) -> usize {
    codebot_workflows::js_len(text)
}

fn is_string(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_string)
}

fn is_nullable_string(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null | Value::String(_)))
}

/// `isTimestamp`: a string that `Date.parse` reads.
fn is_timestamp(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).and_then(codebot_workflows::jsdate::parse).is_some_and(|ms| !ms.is_nan())
}

fn is_one_of(value: Option<&Value>, choices: &[&str]) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| choices.contains(&text))
}

fn optional(value: Option<&Value>, check: impl Fn(Option<&Value>) -> bool) -> bool {
    value.is_none() || check(value)
}

/// `isRoutineSchedule`.
pub fn is_routine_schedule(value: Option<&Value>) -> bool {
    value.is_some_and(|value| Schedule::from_value(value).is_some())
}

/// `isRoutinePausedByRun`.
fn is_paused_by_run(value: Option<&Value>) -> bool {
    value.is_some_and(|value| value.is_object() && is_timestamp(value.get("scheduledFor")))
}

/// `isEventFilter` (a JSON number is always finite).
fn is_event_filter(value: &Value) -> bool {
    codebot_workflows::events::is_event_filter(value)
}

/// `isEventRoutineOwner`.
fn is_owner(value: Option<&Value>) -> bool {
    value.is_some_and(|owner| {
        owner.is_object() && is_one_of(owner.get("kind"), &["agent", "channel"]) && is_string(owner.get("id"))
    })
}

/// `isRoutineWebhookTriggerInput`.
fn is_webhook_trigger_input(value: &Value) -> bool {
    value.is_object()
        && value["kind"] == "webhook"
        && is_nullable_string(value.get("eventType"))
        && value.get("filters").and_then(Value::as_array).is_some_and(|filters| filters.iter().all(is_event_filter))
}

/// `isRoutineScheduleTrigger`.
fn is_schedule_trigger(value: &Value) -> bool {
    value.is_object() && value["kind"] == "schedule" && is_routine_schedule(value.get("schedule"))
}

/// `isEventRoutineTrigger`.
fn is_event_routine_trigger(value: Option<&Value>) -> bool {
    value.is_some_and(|trigger| {
        is_schedule_trigger(trigger)
            || (trigger.is_object() && is_nullable_string(trigger.get("url")) && is_webhook_trigger_input(trigger))
    })
}

/// `isEventRoutine`.
fn is_event_routine(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_owner(value.get("owner"))
        && is_string(value.get("name"))
        && is_string(value.get("instruction"))
        && value.get("active").is_some_and(Value::is_boolean)
        && is_string(value.get("timezone"))
        && is_event_routine_trigger(value.get("trigger"))
        && optional(value.get("limitPolicy"), |v| is_one_of(v, &["wait", "skip"]))
        && optional(value.get("missedPolicy"), |v| is_one_of(v, &["skip", "run-once"]))
        && optional(value.get("runIn"), |v| is_one_of(v, &["chat", "thread"]))
        && optional(value.get("pausedByRun"), is_paused_by_run)
        && is_timestamp(value.get("createdAt"))
        && is_timestamp(value.get("updatedAt"))
}

/// `isEventActivity`.
fn is_event_activity(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_timestamp(value.get("occurredAt"))
        && value["kind"] == "received"
        && value
            .get("deliveryId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty() && js_len(id) <= EVENT_DELIVERY_ID_MAX_LENGTH)
        && is_string(value.get("eventType"))
        && is_one_of(value.get("status"), &["started", "ignored"])
        && (value.get("reason") == Some(&Value::Null)
            || is_one_of(value.get("reason"), &["event-type", "filter", "inactive"]))
        && is_nullable_string(value.get("runId"))
}

/// `isWebhookTestResult`.
fn is_webhook_test_result(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("eventType"))
        && is_one_of(value.get("status"), &["started", "ignored"])
        && (value.get("reason") == Some(&Value::Null)
            || is_one_of(value.get("reason"), &["event-type", "filter", "inactive"]))
        && is_nullable_string(value.get("runId"))
}

/// `isRoutineMissedRuns`.
fn is_missed_runs(value: Option<&Value>) -> bool {
    value.is_some_and(|missed| {
        missed.is_object()
            && missed.get("count").and_then(Value::as_f64).is_some_and(|count| {
                count.fract() == 0.0 && count.abs() <= 9_007_199_254_740_991.0 && count >= 1.0
            })
            && is_nullable_string(missed.get("until"))
    })
}

/// `isRoutineRunFields`.
fn is_routine_run_fields(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_string(value.get("routineId"))
        && is_nullable_string(value.get("triggerId"))
        && is_one_of(value.get("kind"), &["scheduled", "manual"])
        && optional(value.get("source"), |v| is_one_of(v, &["test", "script", "webhook"]))
        && is_string(value.get("scheduledFor"))
        && is_string(value.get("routineName"))
        && is_string(value.get("instruction"))
        && is_one_of(
            value.get("status"),
            &["queued", "running", "needs-attention", "succeeded", "failed", "interrupted", "cancelled"],
        )
        && is_nullable_string(value.get("error"))
        && optional(value.get("missed"), is_missed_runs)
        && is_string(value.get("createdAt"))
        && is_string(value.get("updatedAt"))
}

/// `isEventRoutineRun`.
fn is_event_routine_run(value: &Value) -> bool {
    is_routine_run_fields(value)
        && optional(value.get("deliveryId"), is_nullable_string)
        && optional(value.get("requestMessageId"), is_nullable_string)
}

/// `isRoutineTrigger`.
fn is_routine_trigger(value: Option<&Value>) -> bool {
    value.is_some_and(|trigger| {
        trigger.is_object()
            && is_string(trigger.get("id"))
            && is_string(trigger.get("routineId"))
            && is_routine_schedule(trigger.get("schedule"))
            && is_string(trigger.get("nextRunAt"))
            && is_string(trigger.get("createdAt"))
            && is_string(trigger.get("updatedAt"))
    })
}

/// `isRoutineFields`.
fn is_routine_fields(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_string(value.get("name"))
        && is_string(value.get("instruction"))
        && value.get("active").is_some_and(Value::is_boolean)
        && is_string(value.get("timezone"))
        && is_routine_trigger(value.get("trigger"))
        && optional(value.get("limitPolicy"), |v| is_one_of(v, &["wait", "skip"]))
        && optional(value.get("missedPolicy"), |v| is_one_of(v, &["skip", "run-once"]))
        && optional(value.get("runIn"), |v| is_one_of(v, &["chat", "thread"]))
        && optional(value.get("pausedByRun"), is_paused_by_run)
        && is_string(value.get("createdAt"))
        && is_string(value.get("updatedAt"))
}

fn one(check: fn(&Value) -> bool, message: &str, value: &Value) -> Checked {
    if check(value) { Ok(value.clone()) } else { Err(message.into()) }
}

fn list(check: fn(&Value) -> bool, message: &str, value: &Value) -> Checked {
    match value.as_array() {
        Some(items) if items.iter().all(check) => Ok(value.clone()),
        _ => Err(message.into()),
    }
}

/// `decodeEventStatus`.
pub fn decode_event_status(value: &Value) -> Checked {
    let ok = |v: &Value| {
        v.is_object() && v.get("supported").is_some_and(Value::is_boolean) && v.get("connected").is_some_and(Value::is_boolean)
    };
    one(ok, "Invalid event status response.", value)
}

/// `decodeEventRoutines`.
pub fn decode_event_routines(value: &Value) -> Checked {
    list(is_event_routine, "Invalid event routine response.", value)
}

/// `decodeSaveEventRoutineResult`.
pub fn decode_save_event_routine_result(value: &Value) -> Checked {
    let ok = |v: &Value| v.is_object() && v.get("routine").is_some_and(is_event_routine) && is_nullable_string(v.get("secret"));
    one(ok, "Invalid event routine response.", value)
}

/// `decodeWebhookSecret`.
pub fn decode_webhook_secret(value: &Value) -> Checked {
    let ok = |v: &Value| v.is_object() && v.get("secret").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    one(ok, "Invalid webhook secret response.", value)
}

/// `API_KEY_NAME_PATTERN`: `/^[A-Z][A-Z0-9_]{0,63}$/u`.
fn is_api_key_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_uppercase()
        && bytes[1..].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

/// `decodeAgentWebhookSecret`.
pub fn decode_agent_webhook_secret(value: &Value) -> Checked {
    let ok = |v: &Value| v.is_object() && v.get("name").and_then(Value::as_str).is_some_and(is_api_key_name);
    one(ok, "Invalid webhook secret response.", value)
}

/// `decodeWebhookTestResult`.
pub fn decode_webhook_test_result(value: &Value) -> Checked {
    one(is_webhook_test_result, "Invalid webhook test response.", value)
}

/// `decodeEventActivity`.
pub fn decode_event_activity(value: &Value) -> Checked {
    list(is_event_activity, "Invalid event activity response.", value)
}

/// `decodeEventRoutineRuns`.
pub fn decode_event_routine_runs(value: &Value) -> Checked {
    list(is_event_routine_run, "Invalid routine run response.", value)
}

/// `acceptEmpty`: any answer, as `undefined`.
pub fn accept_empty(_value: &Value) -> Checked {
    Ok(Value::Null)
}

/// The response check of a route codec (`places(value)`, `listResponse(value)`, ...).
fn route_response(path: &str, value: &Value) -> Checked {
    let codec = codebot_team::wire::route_codec(path).ok_or_else(|| format!("No codec for {path}."))?;
    codec.decode_response(200, value).map_err(|error| error.to_string())
}

/// `decodeRoutineRunPlace` of an entry already checked by `place`.
fn run_place_entry(entry: &Value) -> Checked {
    let routine_id = entry.get("routineId").and_then(Value::as_str).ok_or("Invalid routine run place.")?;
    let run_in = if entry["runIn"] == "thread" { "thread" } else { "chat" };
    Ok(json!({ "routineId": routine_id, "runIn": run_in }))
}

/// `decodeRoutineRunPlace`.
pub fn decode_routine_run_place(value: &Value) -> Checked {
    let decoded = route_response(RUN_PLACES_SET, value)?;
    run_place_entry(&decoded)
}

/// `decodeRoutineRunPlaces`.
pub fn decode_routine_run_places(value: &Value) -> Checked {
    let decoded = route_response(RUN_PLACES_LIST, value)?;
    let routines = decoded.get("routines").and_then(Value::as_array).ok_or("Invalid routine run places.")?;
    routines.iter().map(run_place_entry).collect::<Result<Vec<_>, _>>().map(Value::Array)
}

/// `decodeRoutinePauseReasons`.
pub fn decode_routine_pause_reasons(value: &Value) -> Checked {
    let decoded = route_response(PAUSE_REASONS_LIST, value)?;
    let routines = decoded.get("routines").and_then(Value::as_array).ok_or("Invalid routine pause reasons.")?;
    routines
        .iter()
        .map(|entry| match (entry.get("routineId").and_then(Value::as_str), entry.get("scheduledFor").and_then(Value::as_str)) {
            (Some(routine_id), Some(scheduled_for)) => Ok(json!({ "routineId": routine_id, "scheduledFor": scheduled_for })),
            _ => Err("Invalid routine pause reason.".to_string()),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// `asAgentRoutine` / `asChannelRoutine` checks without the owner (`isRoutineFields`; the owner id is added after).
fn is_once_routine(value: &Value) -> bool {
    is_routine_fields(value)
}

/// `routinesOf(value)` with each routine checked (the owner comes later: [`once_event_routines`]).
pub fn decode_once_routines(value: &Value) -> Checked {
    let decoded = route_response(ONCE_LIST, value)?;
    let routines = decoded.get("routines").and_then(Value::as_array).ok_or("Invalid once routine list.")?;
    if !routines.iter().all(is_once_routine) {
        return Err("Invalid once routine.".into());
    }
    Ok(Value::Array(routines.clone()))
}

/// `savedRoutine(value, anyRoutine)` checked (`decodeOnceEventSave` without the owner).
pub fn decode_once_saved(value: &Value) -> Checked {
    if !value.is_object() {
        return Err("Invalid once routine.".into());
    }
    let decoded = route_response(ONCE_UPDATE, value)?;
    let routine = decoded.get("routine").cloned().unwrap_or(Value::Null);
    if !is_once_routine(&routine) {
        return Err("Invalid once routine.".into());
    }
    Ok(routine)
}

/// `isOwnerId` of a channel routine: 1 to 128 UTF-16 units.
fn owner_fits(owner: &Value) -> bool {
    owner["kind"] == "agent" || owner["id"].as_str().is_some_and(|id| (1..=IDENTIFIER).contains(&js_len(id)))
}

fn unsafe_data() -> HostError {
    from_service(ServiceError::with_reference(TEXT_UNSAFE_DATA, "code/protocol_error"))
}

/// `onceEventRoutine(routine, owner)`.
pub fn once_event_routine(routine: &Value, owner: &Value) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), routine["id"].clone());
    out.insert("owner".into(), owner.clone());
    for key in ["name", "instruction", "active", "timezone"] {
        out.insert(key.into(), routine[key].clone());
    }
    out.insert("trigger".into(), json!({ "kind": "schedule", "schedule": routine["trigger"]["schedule"] }));
    for key in ["limitPolicy", "missedPolicy", "runIn"] {
        if let Some(value) = routine.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    out.insert("createdAt".into(), routine["createdAt"].clone());
    out.insert("updatedAt".into(), routine["updatedAt"].clone());
    Value::Object(out)
}

fn once_event_routines(routines: Value, owner: &Value) -> Result<Vec<Value>, HostError> {
    if !owner_fits(owner) {
        return Err(unsafe_data());
    }
    Ok(routines.as_array().into_iter().flatten().map(|routine| once_event_routine(routine, owner)).collect())
}

/// `withRoutineRunPlaces(routines, places)`.
fn with_run_places(routines: Vec<Value>, places: &[Value]) -> Vec<Value> {
    let place_of: HashMap<&str, &Value> = places
        .iter()
        .filter_map(|place| Some((place.get("routineId")?.as_str()?, place.get("runIn")?)))
        .collect();
    routines
        .into_iter()
        .map(|mut routine| {
            let id = routine.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            if let (Some(run_in), Some(fields)) = (place_of.get(id.as_str()), routine.as_object_mut()) {
                fields.insert("runIn".into(), (*run_in).clone());
            }
            routine
        })
        .collect()
}

/// `withRoutinePauseReasons(routines, reasons)`.
fn with_pause_reasons(routines: Vec<Value>, reasons: &[Value]) -> Vec<Value> {
    if reasons.is_empty() {
        return routines;
    }
    let reason_of: HashMap<&str, &Value> = reasons
        .iter()
        .filter_map(|reason| Some((reason.get("routineId")?.as_str()?, reason.get("scheduledFor")?)))
        .collect();
    routines
        .into_iter()
        .map(|mut routine| {
            if routine["active"] == true {
                return routine;
            }
            let id = routine.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            let Some(scheduled_for) = reason_of.get(id.as_str()) else { return routine };
            let paused = json!({ "scheduledFor": scheduled_for });
            if is_paused_by_run(Some(&paused))
                && let Some(fields) = routine.as_object_mut()
            {
                fields.insert("pausedByRun".into(), paused);
            }
            routine
        })
        .collect()
}

/// The remote branch of the event channels, for one server.
pub struct RemoteEvents {
    servers: Arc<dyn RemoteServers>,
    server_id: String,
}

impl RemoteEvents {
    pub fn new(servers: Arc<dyn RemoteServers>, server_id: &str) -> Self {
        Self { servers, server_id: server_id.to_string() }
    }

    async fn supports(&self, capability: &str) -> bool {
        self.servers.supports_capability(&self.server_id, capability).await
    }

    async fn post(&self, path: &str, decode: Decoder, body: Value) -> Result<Value, HostError> {
        self.servers
            .request_decoded(&self.server_id, path, RemoteRequestInit::post(body), decode)
            .await
            .map_err(from_service)
    }

    /// `remote(serverId, path, decoder, body = {})`: the events capability first.
    async fn remote(&self, path: &str, decode: Decoder, body: Value) -> Result<Value, HostError> {
        if !self.supports(EVENTS_CAPABILITY).await {
            return Err(HostError::text("error.backend.eventsUnavailable"));
        }
        self.post(path, decode, body).await
    }

    async fn recovery(&self) -> bool {
        self.supports(ROUTINE_RECOVERY_CAPABILITY).await
    }

    /// `runPlaceAgent(serverId, owner)`.
    async fn run_place_agent(&self, owner: &Value) -> Option<String> {
        if owner["kind"] == "agent" && self.supports(ROUTINE_RUN_PLACE_CAPABILITY).await {
            owner["id"].as_str().map(str::to_string)
        } else {
            None
        }
    }

    pub async fn get_status(&self) -> Result<Value, HostError> {
        if self.supports(EVENTS_CAPABILITY).await {
            self.remote(events_routes::STATUS, decode_event_status, json!({})).await
        } else {
            Ok(json!({ "supported": false, "connected": false }))
        }
    }

    /// `listOnceEventRoutines(send, owner)`.
    async fn list_once(&self, owner: &Value) -> Result<Vec<Value>, HostError> {
        let routines = self.post(ONCE_LIST, decode_once_routines, json!({ "owner": owner })).await?;
        once_event_routines(routines, owner)
    }

    /// `listReleased(input, serverId)`.
    async fn list_released(&self, input: &Value) -> Result<Vec<Value>, HostError> {
        let owner = &input["owner"];
        let path = if self.recovery().await { recovery_routes::LIST_ROUTINES } else { events_routes::LIST_ROUTINES };
        let routines = self.remote(path, decode_event_routines, input.clone());
        let agent_id = self.run_place_agent(owner).await;
        let paused_agent_id = if owner["kind"] == "agent" && self.supports(ROUTINE_PAUSE_REASONS_CAPABILITY).await {
            owner["id"].as_str().map(str::to_string)
        } else {
            None
        };
        if agent_id.is_none() && paused_agent_id.is_none() {
            return Ok(routines.await?.as_array().cloned().unwrap_or_default());
        }
        let places = async {
            match &agent_id {
                None => Ok(Value::Array(Vec::new())),
                Some(agent_id) => self.remote(RUN_PLACES_LIST, decode_routine_run_places, json!({ "agentId": agent_id })).await,
            }
        };
        let reasons = async {
            match &paused_agent_id {
                None => Ok(Value::Array(Vec::new())),
                Some(agent_id) => {
                    self.remote(PAUSE_REASONS_LIST, decode_routine_pause_reasons, json!({ "agentId": agent_id })).await
                }
            }
        };
        let (list, places, reasons) = tokio::try_join!(routines, places, reasons)?;
        let list = list.as_array().cloned().unwrap_or_default();
        let places = places.as_array().cloned().unwrap_or_default();
        let reasons = reasons.as_array().cloned().unwrap_or_default();
        Ok(with_pause_reasons(with_run_places(list, &places), &reasons))
    }

    pub async fn list_routines(&self, input: &Value) -> Result<Value, HostError> {
        let once_supported = self.supports(ROUTINES_ONCE_CAPABILITY).await;
        let released = self.list_released(input);
        let once = async {
            if once_supported { self.list_once(&input["owner"]).await } else { Ok(Vec::new()) }
        };
        let (mut released, once) = tokio::try_join!(released, once)?;
        released.extend(once);
        Ok(Value::Array(released))
    }

    /// `saveOnceEventRoutine(send, input)`: none when the routine is not one that runs once.
    async fn save_once(&self, input: &Value) -> Result<Option<Value>, HostError> {
        let trigger = &input["trigger"];
        if trigger["kind"] != "schedule" {
            return Ok(None);
        }
        let owner = &input["owner"];
        let schedule = &trigger["schedule"];
        let once = schedule["kind"] == "once";
        let mut fields = Map::new();
        if let Some(input) = input.as_object() {
            for (key, value) in input {
                if !matches!(key.as_str(), "id" | "owner" | "trigger" | "timezone" | "runIn") {
                    fields.insert(key.clone(), value.clone());
                }
            }
        }
        let place = match input.get("runIn") {
            Some(run_in) if owner["kind"] == "agent" => Some(run_in.clone()),
            _ => None,
        };
        let (path, body) = match input.get("id") {
            None => {
                if !once {
                    return Ok(None);
                }
                let mut body = Map::new();
                body.insert("owner".into(), owner.clone());
                body.extend(fields);
                body.insert("timezone".into(), input["timezone"].clone());
                body.insert("schedule".into(), schedule.clone());
                if let Some(run_in) = place {
                    body.insert("runIn".into(), run_in);
                }
                (ONCE_CREATE, body)
            }
            Some(id) => {
                if !once {
                    let known = self.list_once(owner).await?;
                    if !known.iter().any(|routine| routine["id"] == *id) {
                        return Ok(None);
                    }
                }
                let mut body = Map::new();
                body.insert("owner".into(), owner.clone());
                body.insert("id".into(), id.clone());
                body.extend(fields);
                body.insert("schedule".into(), schedule.clone());
                if let Some(run_in) = place {
                    body.insert("runIn".into(), run_in);
                }
                (ONCE_UPDATE, body)
            }
        };
        let routine = self.post(path, decode_once_saved, Value::Object(body)).await?;
        if !owner_fits(owner) {
            return Err(unsafe_data());
        }
        Ok(Some(json!({ "routine": once_event_routine(&routine, owner), "secret": null })))
    }

    pub async fn save_routine(&self, input: &Value) -> Result<Value, HostError> {
        if self.supports(ROUTINES_ONCE_CAPABILITY).await {
            if let Some(once) = self.save_once(input).await? {
                return Ok(once);
            }
        } else if input["trigger"]["kind"] == "schedule" && input["trigger"]["schedule"]["kind"] == "once" {
            return Err(HostError::text("error.team.routinesOnceUnsupported"));
        }
        let path = if self.recovery().await { recovery_routes::SAVE_ROUTINE } else { events_routes::SAVE_ROUTINE };
        let mut saved = self.remote(path, decode_save_event_routine_result, input.clone()).await?;
        let Some(agent_id) = self.run_place_agent(&input["owner"]).await else { return Ok(saved) };
        let Some(run_in) = input.get("runIn") else { return Ok(saved) };
        let body = json!({ "agentId": agent_id, "routineId": saved["routine"]["id"], "runIn": run_in });
        let placed = self.remote(RUN_PLACES_SET, decode_routine_run_place, body).await;
        let place = match (input.get("id"), placed) {
            (None, Err(_)) => {
                tracing::warn!("The run place of a new remote routine was not set. The routine runs in the chat.");
                json!({ "runIn": "chat" })
            }
            (_, placed) => placed?,
        };
        if let Some(routine) = saved.get_mut("routine").and_then(Value::as_object_mut) {
            routine.insert("runIn".into(), place["runIn"].clone());
        }
        Ok(saved)
    }

    pub async fn delete_routine(&self, input: &Value) -> Result<Value, HostError> {
        self.remote(events_routes::DELETE_ROUTINE, accept_empty, input.clone()).await
    }

    pub async fn test_routine(&self, input: &Value) -> Result<Value, HostError> {
        self.remote(events_routes::TEST_ROUTINE, accept_empty, input.clone()).await
    }

    pub async fn rotate_secret(&self, input: &Value) -> Result<Value, HostError> {
        self.remote(events_routes::ROTATE_SECRET, decode_webhook_secret, input.clone()).await
    }

    pub async fn set_secret(&self, input: &Value) -> Result<Value, HostError> {
        if !self.supports(WEBHOOK_SENDER_SECRET_CAPABILITY).await {
            return Err(HostError::text("error.backend.eventsUnavailable"));
        }
        self.remote(SENDER_SECRET_SET, accept_empty, input.clone()).await
    }

    pub async fn give_secret_to_agent(&self, input: &Value) -> Result<Value, HostError> {
        if !self.supports(WEBHOOK_AGENT_SECRET_CAPABILITY).await {
            return Err(HostError::text("error.backend.eventsUnavailable"));
        }
        self.remote(AGENT_SECRET_GIVE, decode_agent_webhook_secret, input.clone()).await
    }

    pub async fn send_test_event(&self, input: &Value) -> Result<Value, HostError> {
        if !self.supports(WEBHOOK_TESTS_CAPABILITY).await {
            return Err(HostError::text("error.backend.eventsUnavailable"));
        }
        self.remote(WEBHOOK_TESTS_SEND, decode_webhook_test_result, input.clone()).await
    }

    pub async fn list_activity(&self, input: &Value) -> Result<Value, HostError> {
        self.remote(events_routes::LIST_ACTIVITY, decode_event_activity, input.clone()).await
    }

    pub async fn list_routine_runs(&self, input: &Value) -> Result<Value, HostError> {
        if !self.recovery().await {
            return Err(HostError::text("error.backend.eventsUnavailable"));
        }
        self.remote(recovery_routes::LIST_RUNS, decode_event_routine_runs, input.clone()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routine() -> Value {
        json!({
            "id": "r1", "owner": { "kind": "agent", "id": "a1" }, "name": "N", "instruction": "I", "active": false,
            "timezone": "UTC", "trigger": { "kind": "webhook", "url": null, "eventType": null, "filters": [] },
            "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
        })
    }

    #[test]
    fn the_answers_are_checked_as_the_contract_checks_them() {
        assert!(decode_event_routines(&json!([routine()])).is_ok());
        let mut bad = routine();
        bad["createdAt"] = json!("never");
        assert_eq!(decode_event_routines(&json!([bad])).unwrap_err(), "Invalid event routine response.");
        assert!(decode_event_status(&json!({ "supported": true, "connected": false })).is_ok());
        assert!(decode_event_status(&json!({ "supported": true })).is_err());
        assert!(decode_agent_webhook_secret(&json!({ "name": "WEBHOOK_SECRET_R1" })).is_ok());
        assert!(decode_agent_webhook_secret(&json!({ "name": "lower" })).is_err());
        assert!(decode_webhook_secret(&json!({ "secret": "" })).is_err());
        assert_eq!(accept_empty(&json!({ "any": 1 })), Ok(Value::Null));
        assert_eq!(
            decode_routine_run_places(&json!({ "routines": [{ "routineId": "r1", "runIn": "thread" }] })),
            Ok(json!([{ "routineId": "r1", "runIn": "thread" }]))
        );
        assert!(decode_routine_run_places(&json!({ "routines": [{ "routineId": "r1", "runIn": "x" }] })).is_err());
    }

    #[test]
    fn places_and_pause_reasons_join_the_list() {
        let list = vec![routine()];
        let placed = with_run_places(list, &[json!({ "routineId": "r1", "runIn": "thread" })]);
        assert_eq!(placed[0]["runIn"], "thread");
        let paused = with_pause_reasons(placed, &[json!({ "routineId": "r1", "scheduledFor": "2026-01-02T00:00:00Z" })]);
        assert_eq!(paused[0]["pausedByRun"], json!({ "scheduledFor": "2026-01-02T00:00:00Z" }));
        let not_paused = with_pause_reasons(vec![routine()], &[json!({ "routineId": "r1", "scheduledFor": "never" })]);
        assert!(not_paused[0].get("pausedByRun").is_none());
    }
}
