//! The `routineResults` channels (src/main/ipc/routine-result-handlers.ts, local server) and the routine results
//! service behind them (src/backend/routine-results/routine-results.ts): where a routine posts its answers, the
//! deliveries of those answers, and the sweep that records and sends them.
//!
//! The service needs parts of other services ([`ResultLinks`]): the messaging connections and their places, the
//! posting of an answer, the turns of a routine run (the mailbox) and their answers, and the `routines-changed` agent
//! event. While the mailbox cannot be read (an error of [`ResultLinks::run_turns`]) the sweep records no deliveries:
//! a run whose turns cannot be read would be stored as quiet.
pub mod links;
pub mod store;

use crate::db::Database;
use crate::fail::{Failure, Outcome};
use crate::js;
use crate::text::text;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use store::{Outgoing, RoutineResultStore};

/// The request channels.
pub const METHODS: &[&str] = &[
    "routine-results:options",
    "routine-results:destination",
    "routine-results:set-destination",
    "routine-results:deliveries",
    "routine-results:resend",
];
/// No events of its own: changes go out as the agent event `routines-changed`.
pub const EVENTS: &[&str] = &[];

/// `SWEEP_WINDOW_MS`.
const SWEEP_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// `FIRST_RETRY_MS`.
const FIRST_RETRY_MS: i64 = 60 * 1000;
/// `LONGEST_RETRY_MS`.
const LONGEST_RETRY_MS: i64 = 15 * 60 * 1000;
/// `TEAMMATE_ANSWER_WAIT_MS`.
const TEAMMATE_ANSWER_WAIT_MS: i64 = 24 * 60 * 60 * 1000;
/// `MESSAGING_LIMITS.name`.
const NAME_LIMIT: usize = 256;
/// `INPUT_LIMITS.identifier`.
const IDENTIFIER_LIMIT: usize = 128;

/// The answer of `messaging.deliver(connectionId, placeId, markdown)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Posted {
    Posted,
    /// `MessagingPostFailure`: `not-running`, `gone`, `refused` or `unknown`.
    Failed(String),
}

/// `mailbox.routineRunTurns(deliveryId)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTurns {
    pub turn_ids: Vec<String>,
    pub waiting: bool,
}

/// The parts of other services that routine results use (`RoutineResultsDependencies`).
pub trait ResultLinks: Send + Sync {
    /// `service.messaging.store.connection(id)` when it is on: `(platform, workspace name)`.
    fn connection(&self, connection_id: &str) -> Outcome<Option<(String, String)>>;
    /// `messaging.destinationOptions()`: `RoutineResultConnectionOption[]`.
    fn options(&self) -> Vec<Value>;
    /// `messaging.deliver(connectionId, placeId, markdown)`.
    fn post(&self, connection_id: &str, place_id: &str, markdown: &str) -> Posted;
    /// `mailbox.routineRunTurns(deliveryId)`; an error while the mailbox cannot be read.
    fn run_turns(&self, delivery_id: &str) -> Outcome<Option<RunTurns>>;
    /// `turnAnswer(agentId, turnId)`; an error while the answers cannot be read.
    fn turn_answer(&self, agent_id: &str, turn_id: &str) -> Outcome<Option<String>>;
    /// `service.notifyRoutineResultsChanged(agentId)` for each agent.
    fn changed(&self, agent_ids: &[String]);
}

/// `isNoUpdateAnswer(text)` (src/backend/agent/routine-quiet-runs.ts).
pub fn is_no_update_answer(answer: &str) -> bool {
    let answer = js::trim(answer);
    answer == "[[no-update]]" || js::lower(answer) == "[silent]"
}

/// `Set.add`: the agents in the order they first changed.
fn add(agents: &mut Vec<String>, agent_id: &str) {
    if !agents.iter().any(|known| known == agent_id) {
        agents.push(agent_id.to_owned());
    }
}

/// `resultText(routineName, answer)`.
pub fn result_text(routine_name: &str, answer: &str) -> String {
    format!("**{routine_name}**\n\n{answer}")
}

/// `retryDelay(attempts)`.
fn retry_delay(attempts: f64) -> i64 {
    let power = 2f64.powf((attempts - 1.0).max(0.0));
    let delay = FIRST_RETRY_MS as f64 * power;
    if delay.is_finite() { (delay.min(LONGEST_RETRY_MS as f64)) as i64 } else { LONGEST_RETRY_MS }
}

fn is_identifier(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.is_empty() && js::len(text) <= IDENTIFIER_LIMIT)
}

/// `parseRoutineResultRoutine`.
pub fn parse_routine(value: &Value) -> Outcome<Value> {
    if !value.is_object() || !is_identifier(&value["agentId"]) || !is_identifier(&value["routineId"]) {
        return Err(Failure::text("Invalid routine result routine."));
    }
    Ok(json!({ "agentId": value["agentId"], "routineId": value["routineId"] }))
}

/// `parseSetRoutineResultDestination`.
pub fn parse_set_destination(value: &Value) -> Outcome<Value> {
    let invalid = || Failure::text("Invalid routine result destination.");
    if !value.is_object() || !is_identifier(&value["agentId"]) || !is_identifier(&value["routineId"]) {
        return Err(invalid());
    }
    let destination = value.get("destination").unwrap_or(&Value::Null);
    let chosen = match destination {
        Value::Null => Value::Null,
        Value::Object(_)
            if is_identifier(&destination["connectionId"])
                && is_identifier(&destination["placeId"])
                && destination["placeName"].as_str().is_some_and(|name| js::len(name) <= NAME_LIMIT) =>
        {
            json!({
                "connectionId": destination["connectionId"],
                "placeId": destination["placeId"],
                "placeName": destination["placeName"],
            })
        }
        _ => return Err(invalid()),
    };
    if value.get("destination").is_none() {
        return Err(invalid());
    }
    Ok(json!({ "agentId": value["agentId"], "routineId": value["routineId"], "destination": chosen }))
}

/// `parseResendRoutineResult`.
pub fn parse_resend(value: &Value) -> Outcome<Value> {
    if !value.is_object() || !is_identifier(&value["agentId"]) || !is_identifier(&value["runId"]) {
        return Err(Failure::text("Invalid routine result delivery."));
    }
    Ok(json!({ "agentId": value["agentId"], "runId": value["runId"] }))
}

#[derive(Default)]
struct Sweep {
    sweeping: bool,
    again: bool,
    wait_ends_at: Option<String>,
    timer: Option<tokio::task::JoinHandle<()>>,
}

/// The routine results service of the app (`createRoutineResults`).
pub struct RoutineResults {
    store: RoutineResultStore,
    links: Arc<dyn ResultLinks>,
    /// One sweep at a time (`lock`), and its state.
    lock: Mutex<()>,
    sweep: Mutex<Sweep>,
    runtime: tokio::runtime::Handle,
    closed: AtomicBool,
    /// Sweeps started and not yet ended (for [`RoutineResults::settled`]).
    started: Arc<AtomicUsize>,
}

/// Counts a started sweep until it ends.
struct Started(Arc<AtomicUsize>);

impl Drop for Started {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RoutineResults {
    /// Must be called inside a tokio runtime.
    pub fn new(db: Database, links: Arc<dyn ResultLinks>) -> Arc<Self> {
        Arc::new(Self {
            store: RoutineResultStore::new(db),
            links,
            lock: Mutex::new(()),
            sweep: Mutex::default(),
            runtime: tokio::runtime::Handle::current(),
            closed: AtomicBool::new(false),
            started: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn now() -> String {
        js::iso(js::now_ms())
    }

    fn own_routine(&self, input: &Value) -> Outcome<()> {
        let owner = self.store.routine_owner(input["routineId"].as_str().unwrap_or_default())?;
        if owner.as_deref() != input["agentId"].as_str() {
            return Err(Failure::text(text("error.backend.routineGone")));
        }
        Ok(())
    }

    /// `options()`.
    pub fn options(&self) -> Value {
        Value::Array(self.links.options())
    }

    /// `destination(input)`.
    pub fn destination(&self, input: &Value) -> Outcome<Value> {
        self.own_routine(input)?;
        Ok(self.store.destination(input["routineId"].as_str().unwrap_or_default())?.unwrap_or(Value::Null))
    }

    /// `setDestination(input)`.
    pub fn set_destination(&self, input: &Value) -> Outcome<Value> {
        self.own_routine(input)?;
        let routine_id = input["routineId"].as_str().unwrap_or_default();
        let chosen = &input["destination"];
        let saved = if chosen.is_null() {
            self.store.set_destination(routine_id, None, &Self::now())?
        } else {
            let connection_id = chosen["connectionId"].as_str().unwrap_or_default();
            let Some((platform, name)) = self.links.connection(connection_id)? else {
                return Err(Failure::text(text("error.backend.routineResultConnectionOff")));
            };
            let destination = json!({
                "connectionId": connection_id,
                "platform": platform,
                "connectionName": name,
                "placeId": chosen["placeId"],
                "placeName": chosen["placeName"],
            });
            self.store.set_destination(routine_id, Some(&destination), &Self::now())?
        };
        self.links.changed(&[input["agentId"].as_str().unwrap_or_default().to_owned()]);
        Ok(saved.unwrap_or(Value::Null))
    }

    /// `deliveries(input)`.
    pub fn deliveries(&self, input: &Value) -> Outcome<Value> {
        self.own_routine(input)?;
        Ok(Value::Array(self.store.deliveries(input["routineId"].as_str().unwrap_or_default())?))
    }

    /// `resend(input)`: the delivery is pending again, then a sweep starts.
    pub fn resend(self: &Arc<Self>, input: &Value) -> Outcome<()> {
        let run_id = input["runId"].as_str().unwrap_or_default();
        if self.store.delivery_owner(run_id)?.as_deref() != input["agentId"].as_str() {
            return Err(Failure::text(text("error.backend.routineResultNoDelivery")));
        }
        self.store.resend(run_id, &Self::now())?;
        self.links.changed(&[input["agentId"].as_str().unwrap_or_default().to_owned()]);
        self.start_sweep();
        Ok(())
    }

    /// `recover()`: deliveries that were being sent when the app stopped are uncertain; then a sweep.
    pub fn recover(self: &Arc<Self>) {
        let touched = {
            let _lock = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
            self.store.interrupt_sending(&Self::now())
        };
        match touched {
            Ok(agents) if !agents.is_empty() => self.links.changed(&agents),
            Ok(_) => {}
            Err(error) => tracing::warn!(message = %error.message, "Interrupted routine results were not marked."),
        }
        self.start_sweep();
    }

    /// `notice(event)`: a finished turn, a changed queue or changed routines start a sweep.
    pub fn notice(self: &Arc<Self>, event: &Value) {
        if matches!(event["type"].as_str(), Some("turn-completed" | "queue-changed" | "routines-changed")) {
            self.start_sweep();
        }
    }

    /// `close()`: no more sweeps; the wait stops.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(timer) = self.sweep.lock().unwrap_or_else(PoisonError::into_inner).timer.take() {
            timer.abort();
        }
    }

    /// `Effect.forkIn(sweep(), scope)`.
    pub fn start_sweep(self: &Arc<Self>) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        self.started.fetch_add(1, Ordering::SeqCst);
        let started = Started(Arc::clone(&self.started));
        let results = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            let _started = started;
            results.sweep_now();
        });
    }

    /// For tests: waits until the sweeps that started have ended (not the waits for later sweeps).
    #[doc(hidden)]
    pub async fn settled(&self) {
        while self.started.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }

    /// `sweep()`. Blocks: runs on a blocking thread.
    pub fn sweep_now(self: &Arc<Self>) {
        {
            let mut state = self.sweep.lock().unwrap_or_else(PoisonError::into_inner);
            if state.sweeping {
                state.again = true;
                return;
            }
            state.sweeping = true;
        }
        let mut failed = false;
        loop {
            self.sweep.lock().unwrap_or_else(PoisonError::into_inner).again = false;
            let outcome = {
                let _lock = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
                self.sweep_once()
            };
            if let Err(error) = outcome {
                failed = true;
                tracing::warn!(message = %error.message, "A routine result sweep failed.");
            }
            if !self.sweep.lock().unwrap_or_else(PoisonError::into_inner).again {
                break;
            }
        }
        self.sweep.lock().unwrap_or_else(PoisonError::into_inner).sweeping = false;
        if let Err(error) = self.schedule(if failed { FIRST_RETRY_MS } else { 0 }) {
            tracing::warn!(message = %error.message, "A routine result wait did not start.");
        }
    }

    fn sweep_once(&self) -> Outcome<()> {
        let at = js::now_ms();
        let mut changed = self.record_answers(&js::iso(at - SWEEP_WINDOW_MS), &js::iso(at))?;
        for item in self.store.due(&js::iso(at))? {
            self.send(&item)?;
            add(&mut changed, &item.agent_id);
        }
        if !changed.is_empty() {
            self.links.changed(&changed);
        }
        Ok(())
    }

    /// `recordAnswers(since, at)`.
    fn record_answers(&self, since: &str, at: &str) -> Outcome<Vec<String>> {
        let mut changed = Vec::new();
        let at_ms = codebot_db::schema::parse_iso_millis(at).unwrap_or_else(js::now_ms);
        let waited_since = js::iso(at_ms - TEAMMATE_ANSWER_WAIT_MS);
        self.sweep.lock().unwrap_or_else(PoisonError::into_inner).wait_ends_at = None;
        for run in self.store.runs_without_delivery(since)? {
            let turns = match run.delivery_id.as_deref().map(|delivery| self.links.run_turns(delivery)) {
                None => None,
                Some(Ok(turns)) => turns,
                Some(Err(error)) => {
                    tracing::debug!(message = %error.message, "the routine runs wait for the mailbox");
                    return Ok(changed);
                }
            };
            if turns.as_ref().is_some_and(|turns| turns.waiting) && run.ended_at.as_str() > waited_since.as_str() {
                let ended = codebot_db::schema::parse_iso_millis(&run.ended_at).unwrap_or(at_ms);
                let ends_at = js::iso(ended + TEAMMATE_ANSWER_WAIT_MS);
                let mut state = self.sweep.lock().unwrap_or_else(PoisonError::into_inner);
                if state.wait_ends_at.as_ref().is_none_or(|current| ends_at < *current) {
                    state.wait_ends_at = Some(ends_at);
                }
                continue;
            }
            let mut output = None;
            for turn_id in turns.as_ref().map(|turns| turns.turn_ids.as_slice()).unwrap_or_default() {
                match self.links.turn_answer(&run.agent_id, turn_id) {
                    Ok(answer) => output = answer.filter(|answer| !answer.is_empty()),
                    Err(error) => {
                        tracing::debug!(message = %error.message, "the routine runs wait for the turn answers");
                        return Ok(changed);
                    }
                }
                if output.is_some() {
                    break;
                }
            }
            let answer = output.filter(|output| !is_no_update_answer(output));
            let text = answer.as_deref().map(|answer| result_text(&run.routine_name, answer));
            self.store.create_delivery(&run, text.as_deref(), at)?;
            if answer.is_some() {
                add(&mut changed, &run.agent_id);
            }
        }
        Ok(changed)
    }

    /// `send(item)`.
    fn send(&self, item: &Outgoing) -> Outcome<()> {
        let started = Self::now();
        if item.expires_at.as_str() <= started.as_str() {
            return self.store.end(&item.run_id, "failed", "expired", &started);
        }
        if !self.store.claim(&item.run_id, &started)? {
            return Ok(());
        }
        let connection = item.destination["connectionId"].as_str().unwrap_or_default();
        let place = item.destination["placeId"].as_str().unwrap_or_default();
        let posted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.links.post(connection, place, &item.text)
        }));
        let Ok(posted) = posted else {
            self.store.end(&item.run_id, "uncertain", "send-failed", &Self::now())?;
            return Err(Failure::text("A routine result post stopped."));
        };
        let at = js::now_ms();
        let now = js::iso(at);
        match posted {
            Posted::Posted => self.store.mark_sent(&item.run_id, &now),
            Posted::Failed(failure) => {
                tracing::warn!(run = %item.run_id, %failure, "A routine result was not posted.");
                match failure.as_str() {
                    "not-running" => {
                        let next = js::iso(at + retry_delay(item.attempts + 1.0));
                        if next >= item.expires_at {
                            self.store.end(&item.run_id, "failed", "expired", &now)
                        } else {
                            self.store.retry_at(&item.run_id, &next, &now)
                        }
                    }
                    "gone" => self.store.end(&item.run_id, "failed", "connection-gone", &now),
                    "refused" => self.store.end(&item.run_id, "failed", "refused", &now),
                    _ => self.store.end(&item.run_id, "uncertain", "send-failed", &now),
                }
            }
        }
    }

    /// `schedule(shortest)`: a sweep at the next attempt or at the end of the longest teammate wait.
    fn schedule(self: &Arc<Self>, shortest: i64) -> Outcome<()> {
        let attempt_at = self.store.next_attempt_at()?;
        let mut state = self.sweep.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = state.timer.take();
        let next = match (attempt_at, state.wait_ends_at.clone()) {
            (Some(attempt), Some(wait)) => Some(if attempt < wait { attempt } else { wait }),
            (attempt, wait) => attempt.or(wait),
        };
        let delay = next.map(|next| {
            let at = codebot_db::schema::parse_iso_millis(&next).unwrap_or_else(js::now_ms);
            shortest.max(at - js::now_ms())
        });
        if let Some(delay) = delay
            && !self.closed.load(Ordering::SeqCst)
        {
            let results = Arc::clone(self);
            let wait = std::time::Duration::from_millis(u64::try_from(delay).unwrap_or(0));
            state.timer = Some(self.runtime.spawn(async move {
                tokio::time::sleep(wait).await;
                results.sweep.lock().unwrap_or_else(PoisonError::into_inner).timer = None;
                let sweeper = Arc::clone(&results);
                let _ = tokio::task::spawn_blocking(move || sweeper.sweep_now()).await;
            }));
        }
        drop(state);
        if let Some(previous) = previous {
            previous.abort();
        }
        Ok(())
    }
}

/// Registers [`METHODS`], and listens on the agent events for [`RoutineResults::notice`] (the subscription lives as
/// long as the service is open).
pub fn register(registry: &mut codebot_bridge::server::Registry, results: &Arc<RoutineResults>, services: &codebot_app_services::AppServices) {
    for method in METHODS {
        let results = Arc::clone(results);
        let services = services.clone();
        registry.register(method, move |call: codebot_bridge::server::Call| {
            let results = Arc::clone(&results);
            let services = services.clone();
            async move {
                let (server_id, input) =
                    route(&call.method, &call.params).map_err(codebot_bridge::protocol::RpcError::from)?;
                if let Some(server_id) = server_id {
                    let servers = services.servers();
                    return remote(&*servers, &server_id, &call.method, &input)
                        .await
                        .map_err(codebot_bridge::protocol::RpcError::from);
                }
                let channel = call.method.clone();
                tokio::task::spawn_blocking(move || run(&results, &channel, &input))
                    .await
                    .map_err(|error| codebot_bridge::protocol::RpcError::internal(error.to_string()))?
                    .map_err(codebot_bridge::protocol::RpcError::from)
            }
        });
    }
    let weak = Arc::downgrade(results);
    services
        .agent_events()
        .subscribe(move |name, args| {
            if name != "event" {
                return;
            }
            if let (Some(results), Some(event)) = (weak.upgrade(), args.get(0)) {
                results.notice(event);
            }
        })
        .keep();
}

/// [`route`] for the local server only: a request for another server fails with `Remote server not found.`.
pub fn check(channel: &str, params: &Value) -> Outcome<Value> {
    match route(channel, params)? {
        (None, input) => Ok(input),
        (Some(_), _) => Err(Failure::text(crate::projects::REMOTE_SERVER_NOT_FOUND)),
    }
}

/// Checks a request before the service sees it: the request (`agentRequest` for the scoped channels), the payload,
/// then the server (`routeToServer`): `None` for the local server, else the server for [`remote`].
pub fn route(channel: &str, params: &Value) -> Outcome<(Option<String>, Value)> {
    let scoped = matches!(
        channel,
        "routine-results:options" | "routine-results:destination" | "routine-results:set-destination"
    );
    let (server_id, payload) = if scoped {
        if !params.is_object() {
            return Err(Failure::text("Invalid agent request."));
        }
        let server_id = crate::projects::inputs::require_string(params.get("serverId"), "serverId", IDENTIFIER_LIMIT)?;
        (Some(server_id), params.get("payload").unwrap_or(&Value::Null))
    } else {
        (None, params)
    };
    let parsed = match channel {
        "routine-results:options" => Value::Null,
        "routine-results:destination" | "routine-results:deliveries" => parse_routine(payload)?,
        "routine-results:set-destination" => parse_set_destination(payload)?,
        "routine-results:resend" => parse_resend(payload)?,
        other => return Err(Failure::text(format!("Unknown routine result channel {other}"))),
    };
    Ok((server_id.filter(|server_id| server_id != crate::projects::LOCAL_SERVER_ID), parsed))
}

/// `ROUTINE_RESULTS_CAPABILITY`.
pub const ROUTINE_RESULTS_CAPABILITY: &str = "routine-results-v1";

/// The other-server branch of a checked scoped request (`remote(serverId, path, body, decoder)` of
/// routine-result-handlers.ts): the server must have [`ROUTINE_RESULTS_CAPABILITY`], then a POST of the input (`{}`
/// for the options) to the route of `ROUTINE_RESULTS_ROUTES`.
pub async fn remote(
    servers: &dyn codebot_app_services::RemoteServers,
    server_id: &str,
    channel: &str,
    input: &Value,
) -> Outcome<Value> {
    let (path, body, decoder): (_, _, codebot_app_services::Decoder) = match channel {
        "routine-results:options" => ("/v1/admin/routine-results/options", json!({}), decode_connection_options),
        "routine-results:destination" => ("/v1/admin/routine-results/destination", input.clone(), decode_destination_answer),
        "routine-results:set-destination" => {
            ("/v1/admin/routine-results/destination/update", input.clone(), decode_destination_answer)
        }
        other => return Err(Failure::text(format!("Unknown routine result channel {other}"))),
    };
    if !servers.supports_capability(server_id, ROUTINE_RESULTS_CAPABILITY).await {
        return Err(Failure::text(text("error.team.routineResultsUnsupported")));
    }
    servers
        .request_decoded(server_id, path, codebot_app_services::RemoteRequestInit::post(body), decoder)
        .await
        .map_err(Failure::from)
}

fn is_place_name(value: &Value) -> bool {
    js::bounded(value, NAME_LIMIT)
}

fn is_platform(value: &Value) -> bool {
    value.as_str().is_some_and(|platform| store::MESSAGING_PLATFORMS.contains(&platform))
}

/// `isRoutineResultDestination`.
fn is_destination(value: &Value) -> bool {
    value.is_object()
        && js::identifier(&value["connectionId"])
        && is_platform(&value["platform"])
        && is_place_name(&value["connectionName"])
        && js::identifier(&value["placeId"])
        && is_place_name(&value["placeName"])
}

/// `isRoutineResultConnectionOption`.
fn is_connection_option(value: &Value) -> bool {
    value.is_object()
        && js::identifier(&value["connectionId"])
        && is_platform(&value["platform"])
        && is_place_name(&value["connectionName"])
        && value["places"].as_array().is_some_and(|places| {
            places.iter().all(|place| place.is_object() && js::identifier(&place["id"]) && is_place_name(&place["name"]))
        })
        && value["placesFailed"].is_boolean()
}

/// `decodeRoutineResultConnectionOptions`: the `connections` of the answer.
fn decode_connection_options(value: &Value) -> Result<Value, String> {
    match value.get("connections").and_then(Value::as_array) {
        Some(options) if value.is_object() && options.iter().all(is_connection_option) => Ok(Value::Array(options.clone())),
        _ => Err("Invalid routine result connections.".to_owned()),
    }
}

/// `decodeRoutineResultDestinationAnswer`: the `destination` of the answer (`null`: none).
fn decode_destination_answer(value: &Value) -> Result<Value, String> {
    match value.get("destination") {
        Some(destination) if value.is_object() && (destination.is_null() || is_destination(destination)) => {
            Ok(destination.clone())
        }
        _ => Err("Invalid routine result destination.".to_owned()),
    }
}

/// Runs a checked request. Blocks: runs on a blocking thread.
pub fn run(results: &Arc<RoutineResults>, channel: &str, input: &Value) -> Outcome<Value> {
    match channel {
        "routine-results:options" => Ok(results.options()),
        "routine-results:destination" => results.destination(input),
        "routine-results:set-destination" => results.set_destination(input),
        "routine-results:deliveries" => results.deliveries(input),
        "routine-results:resend" => results.resend(input).map(|()| Value::Null),
        other => Err(Failure::text(format!("Unknown routine result channel {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_retry_delay_doubles_up_to_fifteen_minutes() {
        assert_eq!(retry_delay(0.0), 60_000);
        assert_eq!(retry_delay(1.0), 60_000);
        assert_eq!(retry_delay(2.0), 120_000);
        assert_eq!(retry_delay(4.0), 480_000);
        assert_eq!(retry_delay(5.0), 900_000);
        assert_eq!(retry_delay(400.0), 900_000);
    }

    #[test]
    fn quiet_answers_are_the_two_markers() {
        assert!(is_no_update_answer("  [[no-update]]\n"));
        assert!(is_no_update_answer("[SILENT]"));
        assert!(!is_no_update_answer("[[no-update]] but"));
        assert_eq!(result_text("Daily", "Done."), "**Daily**\n\nDone.");
    }

    #[test]
    fn the_inputs_keep_the_electron_rules() {
        assert_eq!(parse_routine(&json!(null)), Err(Failure::text("Invalid routine result routine.")));
        assert_eq!(parse_routine(&json!({ "agentId": "", "routineId": "r" })).is_err(), true);
        assert_eq!(
            parse_routine(&json!({ "agentId": "a", "routineId": "r", "x": 1 })),
            Ok(json!({ "agentId": "a", "routineId": "r" }))
        );
        let missing = json!({ "agentId": "a", "routineId": "r" });
        assert_eq!(parse_set_destination(&missing), Err(Failure::text("Invalid routine result destination.")));
        let off = json!({ "agentId": "a", "routineId": "r", "destination": null });
        assert_eq!(parse_set_destination(&off), Ok(off.clone()));
        let long = json!({ "agentId": "a", "routineId": "r", "destination": {
            "connectionId": "c", "placeId": "p", "placeName": "x".repeat(257) } });
        assert!(parse_set_destination(&long).is_err());
        assert_eq!(parse_resend(&json!({ "agentId": "a", "runId": 5 })), Err(Failure::text("Invalid routine result delivery.")));
        assert_eq!(check("routine-results:options", &json!({})), Err(Failure::text("serverId is required.")));
        assert_eq!(
            check("routine-results:destination", &json!({ "serverId": "other", "payload": { "agentId": "a", "routineId": "r" } })),
            Err(Failure::text("Remote server not found."))
        );
        assert_eq!(
            check("routine-results:resend", &json!({ "agentId": "a", "runId": "r" })),
            Ok(json!({ "agentId": "a", "runId": "r" }))
        );
    }
}
