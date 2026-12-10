//! `leftover-host.ts` (`createLeftoverHost`, as application-services.ts builds it): the people of the host, their
//! provider accounts, the usage that the agent service reported last, and the checks every ten minutes and five seconds
//! after a `usage-changed` event.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use codebot_app_services::{AppServices, Subscription};
use serde_json::{Value, json};

use super::model::{AccountRef, DEFAULT_ACCOUNT_ID, truthy};
use super::service::{Dependencies, JobStart, Person, Service, Viewer};
use super::store::Store;
use crate::error::Outcome;
use crate::js::{js_slice_to, js_trim};

/// `OWNER_LEFTOVER_KEY`.
pub const OWNER_KEY: &str = "owner";
/// `LEFTOVER_LIMITS_FILE`.
pub const FILE_NAME: &str = "codebot-leftover-limits-v1.json";
/// `TEARDOWN_ORDER.leftoverLimits`.
pub const TEARDOWN_ORDER: f64 = 21.5;
/// `TICK_MS`.
const TICK: Duration = Duration::from_secs(10 * 60);
/// The wait after a `usage-changed` event before the check.
const USAGE_WAIT: Duration = Duration::from_secs(5);
/// `INPUT_LIMITS.accountName`.
const ACCOUNT_NAME_LIMIT: usize = 120;

/// The clock of the host (`Date.now()`); tests set their own.
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Sends an app event to the windows (`Context::emit` of the core): the event name and its payload.
pub type Emitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// `leftoverEventForLocal(event, memberId, ownerMemberId)`: the local windows get every leftover event but a reminder
/// for another member.
pub fn event_for_local(event: &Value, member_id: Option<&str>, owner_member_id: Option<&str>) -> bool {
    text(event, "type") != Some("leftover-reminder")
        || member_id.is_none()
        || member_id == Some(OWNER_KEY)
        || (member_id.is_some() && member_id == owner_member_id)
}

/// The ports of `LeftoverHostOptions`: the shared services of the app, read at each call.
struct Ports {
    services: AppServices,
    known: Mutex<Vec<(String, Value)>>,
    clock: Clock,
    emitter: Mutex<Option<Emitter>>,
}

fn text<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}

/// `displayName(member)`: `member.name?.trim() || member.username`.
fn display_name(member: &Value) -> String {
    let name = text(member, "name").map(js_trim).unwrap_or_default();
    if name.is_empty() { text(member, "username").unwrap_or_default().to_owned() } else { name.to_owned() }
}

/// `memberSender(member)`: `{ id, name }` (`name?.trim() || email || username`, 120 characters), none for an id that is
/// not an identifier.
fn member_sender(member: &Value) -> Value {
    let id = text(member, "id").unwrap_or_default();
    if !crate::js::is_identifier(member.get("id")) {
        return Value::Null;
    }
    let name = text(member, "name").map(js_trim).filter(|name| !name.is_empty());
    let name = name.or_else(|| text(member, "email").filter(|email| !email.is_empty()));
    let name = name.or_else(|| text(member, "username")).unwrap_or_default();
    json!({ "id": id, "name": js_slice_to(name, ACCOUNT_NAME_LIMIT) })
}

/// `canAdministerServer(role)`.
fn can_administer(role: Option<&str>) -> bool {
    matches!(role, Some("owner" | "admin"))
}

impl Ports {
    async fn owner_id(&self) -> Option<String> {
        let host = self.services.host();
        if host.team_configured().await { host.team_owner_member_id().await } else { None }
    }

    async fn member_of(&self, key: &str) -> Option<String> {
        if key == OWNER_KEY { self.owner_id().await } else { Some(key.to_owned()) }
    }

    /// `remember(limits)`: the last usage of each account (`${id}:${accountId ?? ""}`) that has a window.
    fn remember(&self, limits: &[Value]) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        for limit in limits {
            let read_failed = limit.get("readFailed").is_some_and(truthy);
            let windowed = limit.get("primary").is_some_and(truthy) || limit.get("secondary").is_some_and(truthy);
            if read_failed || !windowed {
                continue;
            }
            let id = match limit.get("id") {
                Some(Value::String(id)) => id.clone(),
                Some(other) => other.to_string(),
                None => "undefined".to_owned(),
            };
            let key = format!("{id}:{}", text(limit, "accountId").unwrap_or_default());
            match known.iter_mut().find(|(name, _)| *name == key) {
                Some(slot) => slot.1 = limit.clone(),
                None => known.push((key, limit.clone())),
            }
        }
    }

    /// `providerAccounts.list().providers`: the provider rows of the status that have accounts.
    async fn provider_rows(&self) -> Vec<Value> {
        let status = self.services.agents().get_status().await.unwrap_or(Value::Null);
        status
            .get("providers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|row| row.get("accounts").is_some_and(truthy))
            .cloned()
            .collect()
    }

    async fn provider_account_ids(&self, provider: &str) -> Vec<String> {
        let rows = self.provider_rows().await;
        let row = rows.iter().find(|row| text(row, "id") == Some(provider));
        row.and_then(|row| row.get("accounts")).and_then(Value::as_array).into_iter().flatten()
            .filter_map(|account| text(account, "id").map(str::to_owned))
            .collect()
    }

    /// `personPool(personKey, provider)` of application-services.ts.
    async fn person_pool(&self, person_key: &str, provider: &str) -> Option<Vec<String>> {
        let host = self.services.host();
        if !host.team_configured().await {
            return None;
        }
        let members = host.team_members().await;
        let member = members.iter().find(|member| text(member, "id") == Some(person_key))?;
        if can_administer(text(member, "role")) {
            return None;
        }
        let agents = self.services.agents();
        if !agents.person_account_pool_on(person_key, provider).await {
            return Some(Vec::new());
        }
        let mut ids = Vec::new();
        for row in agents.person_account_rows().await.unwrap_or_default() {
            if text(&row, "provider") != Some(provider) || text(&row, "state") != Some("connected") {
                continue;
            }
            let Some(id) = text(&row, "id") else { continue };
            if agents.person_account_owner(id).await.as_deref() == Some(person_key) {
                ids.push(id.to_owned());
            }
        }
        Some(ids)
    }
}

#[async_trait]
impl Dependencies for Ports {
    async fn people(&self) -> Vec<Person> {
        let host = self.services.host();
        let configured = host.team_configured().await;
        let owner = if configured { host.team_owner_member_id().await } else { None };
        let members: Vec<Value> = if configured {
            host.team_members().await.into_iter().filter(|member| !member.get("disabled").is_some_and(truthy)).collect()
        } else {
            Vec::new()
        };
        let is_owner = |member: &Value| owner.is_some() && text(member, "id") == owner.as_deref();
        let owner_name = members.iter().find(|member| is_owner(member)).map(display_name).unwrap_or_default();
        let mut people = vec![Person { key: OWNER_KEY.to_owned(), name: owner_name, owner: true }];
        for member in members.iter().filter(|member| !is_owner(member)) {
            let key = text(member, "id").unwrap_or_default().to_owned();
            people.push(Person { key, name: display_name(member), owner: false });
        }
        people
    }

    /// `personHoldsOwnAccounts`: the host's accounts are the owner's; an account that a member added is that member's.
    async fn accounts_of(&self, person: &Person, known: &[AccountRef]) -> Vec<AccountRef> {
        let agents = self.services.agents();
        let mut own = Vec::new();
        for account in known {
            let owner = if account.account_id == DEFAULT_ACCOUNT_ID {
                None
            } else {
                agents.person_account_owner(&account.account_id).await
            };
            let held = if person.owner { owner.is_none() } else { owner.as_deref() == Some(person.key.as_str()) };
            if held {
                own.push(account.clone());
            }
        }
        own
    }

    async fn usage(&self) -> Result<Value, String> {
        let agents = self.services.agents();
        let sign_ins = agents.get_usage(None).await.map_err(|error| error.message)?;
        let extra = agents.get_provider_account_usage().await.map_err(|error| error.message)?;
        let limits = |usage: &Value| usage.get("limits").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut remembered: Vec<Value> =
            limits(&sign_ins).into_iter().filter(|limit| limit.get("accountId").is_none()).collect();
        remembered.extend(limits(&extra).into_iter().filter(|limit| limit.get("accountId").is_some()));
        self.remember(&remembered);
        Ok(self.known_usage())
    }

    fn known_usage(&self) -> Value {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        json!({ "limits": known.iter().map(|(_, limit)| limit.clone()).collect::<Vec<_>>() })
    }

    async fn account_label(&self, account: &AccountRef) -> Option<String> {
        let rows = self.provider_rows().await;
        let row = rows.iter().find(|row| text(row, "id") == Some(account.provider.as_str()))?;
        let accounts = row.get("accounts").and_then(Value::as_array)?;
        let found = accounts.iter().find(|row| text(row, "id") == Some(account.account_id.as_str()))?;
        text(found, "label").map(str::to_owned)
    }

    async fn agents(&self) -> Vec<Value> {
        self.services.agents().list_agents().await.unwrap_or_default()
    }

    async fn agent_allowed(&self, person_key: &str, agent_id: &str) -> bool {
        let agents = self.services.agents().list_agents().await.unwrap_or_default();
        if !agents.iter().any(|agent| text(agent, "id") == Some(agent_id)) {
            return false;
        }
        if person_key == OWNER_KEY {
            return true;
        }
        let level = self.services.host().member_agent_level(person_key, agent_id).await;
        level == "chat" || level == "manage"
    }

    async fn pool_accounts(&self, provider: &str, person: &Person) -> Option<Vec<String>> {
        if !person.owner
            && let Some(own) = self.person_pool(&person.key, provider).await
        {
            return Some(own);
        }
        let rows = self.provider_rows().await;
        let pool = rows
            .iter()
            .find(|row| text(row, "id") == Some(provider) && row.get("accountPool").is_some_and(truthy))
            .and_then(|row| row.get("accountPool"))?;
        let left_out: Vec<&str> =
            pool.get("leftOut").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        let ids = self.provider_account_ids(provider).await;
        Some(ids.into_iter().filter(|id| !left_out.contains(&id.as_str())).collect())
    }

    async fn start_job(&self, start: JobStart) -> Outcome<Option<String>> {
        let member = self.member_of(&start.person_key).await;
        let host = self.services.host();
        let sender = if start.person_key == OWNER_KEY {
            host.conversation_sender().await.unwrap_or(Value::Null)
        } else {
            let members = host.team_members().await;
            let found = members.iter().find(|candidate| member.is_some() && text(candidate, "id") == member.as_deref());
            found.map_or(Value::Null, member_sender)
        };
        let input = json!({ "agentId": start.agent_id, "text": start.prompt });
        let task = self.services.agents().start_task(input, sender, None).await.map_err(super::service_error)?;
        Ok(match task.get("id") {
            Some(Value::String(id)) => Some(id.clone()),
            Some(Value::Null) | None => None,
            Some(other) => Some(other.to_string()),
        })
    }

    async fn job_running(&self, job: &Value) -> bool {
        let (Some(task_id), Some(agent_id)) = (text(job, "taskId"), text(job, "agentId")) else { return false };
        let Ok(snapshot) = self.services.agents().list_tasks(agent_id).await else { return false };
        let tasks = snapshot.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default();
        tasks
            .iter()
            .find(|task| text(task, "id") == Some(task_id))
            .is_some_and(|task| matches!(text(task, "state"), Some("running" | "queued")))
    }

    async fn notify(&self, person_key: &str, event: Value) {
        let member = self.member_of(person_key).await;
        let member_id = member.as_deref().unwrap_or(OWNER_KEY);
        if !self.services.agents().emit_event(event.clone(), Some(member_id)) {
            let emitter = self.emitter.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(emit) = emitter
                && event_for_local(&event, Some(member_id), self.owner_id().await.as_deref())
            {
                emit("agent:event", json!({ "serverId": "local", "event": event }));
            }
        }
        if let Some(member) = member {
            self.services.host().push_leftover(&member, event).await;
        }
    }

    fn now_ms(&self) -> f64 {
        (self.clock)()
    }
}

/// The checks that `start()` runs: the subscription to the agent events, the ten-minute loop and the waiting check.
struct Running {
    _events: Subscription,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    pending: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl Running {
    fn stop(self) {
        for task in self.tasks {
            task.abort();
        }
        if let Some(pending) = self.pending.lock().unwrap_or_else(PoisonError::into_inner).take() {
            pending.abort();
        }
    }
}

/// The leftover host of this app.
pub struct LeftoverHost {
    store: Arc<Store>,
    service: Arc<Service>,
    ports: Arc<Ports>,
    running: Mutex<Option<Running>>,
}

impl LeftoverHost {
    /// `createLeftoverHost(...)` and `leftover.store.load()`: a file that cannot be read is logged, and there are no
    /// records.
    pub fn new(user_data: &std::path::Path, services: AppServices) -> Arc<Self> {
        let clock: Clock = Arc::new(|| crate::js::now_ms() as f64);
        Self::with_clock(user_data, services, clock)
    }

    pub fn with_clock(user_data: &std::path::Path, services: AppServices, clock: Clock) -> Arc<Self> {
        let store = Arc::new(Store::new(user_data.join(FILE_NAME)));
        if let Err(error) = store.load() {
            tracing::warn!(error = %error, "The leftover limits file did not load.");
        }
        let ports = Arc::new(Ports { services, known: Mutex::new(Vec::new()), clock, emitter: Mutex::new(None) });
        let dependencies: Arc<dyn Dependencies> = Arc::clone(&ports) as Arc<dyn Dependencies>;
        let service = Arc::new(Service::new(Arc::clone(&store), dependencies));
        Arc::new(Self { store, service, ports, running: Mutex::new(None) })
    }

    /// The windows' event sink for the time no agent host sends the agent events (`emit_event` gives false): then a
    /// leftover event for the local windows goes out as `agent:event` `{ serverId: "local", event }`, as
    /// `forwardAgentEvent("local", event)` sends it.
    pub fn set_emitter(&self, emitter: Emitter) {
        *self.ports.emitter.lock().unwrap_or_else(PoisonError::into_inner) = Some(emitter);
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    /// `localViewer()`.
    pub fn local_viewer(&self) -> Viewer {
        Viewer { key: OWNER_KEY.to_owned(), owner: true }
    }

    /// `viewerOf(member)` of the team API: the owner (the owner member or a member with the owner role) sees everyone.
    pub async fn viewer_of(&self, member: &Value) -> Viewer {
        let id = text(member, "id");
        let owner = self.ports.owner_id().await;
        if (owner.is_some() && id == owner.as_deref()) || text(member, "role") == Some("owner") {
            Viewer { key: OWNER_KEY.to_owned(), owner: true }
        } else {
            Viewer { key: id.unwrap_or_default().to_owned(), owner: false }
        }
    }

    fn run_tick(service: &Arc<Service>) {
        let service = Arc::clone(service);
        tokio::spawn(async move { service.tick().await });
    }

    /// `start()`: a check now, every ten minutes, and five seconds after the first `usage-changed` event of a quiet
    /// time (the event's limits are remembered at once). Needs a Tokio runtime; a second start does nothing.
    pub fn start(self: &Arc<Self>) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if running.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let pending: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
        let (ports, service, waiting) = (Arc::clone(&self.ports), Arc::clone(&self.service), Arc::clone(&pending));
        let handle = tokio::runtime::Handle::current();
        let hub = Arc::clone(ports.services.agent_events());
        let events = hub.subscribe(move |name, args| {
            let event = args.get(0).unwrap_or(&Value::Null);
            if name != "event" || text(event, "type") != Some("usage-changed") {
                return;
            }
            let limits = event.pointer("/usage/limits").and_then(Value::as_array).cloned().unwrap_or_default();
            ports.remember(&limits);
            let mut slot = waiting.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.as_ref().is_some_and(|task| !task.is_finished()) {
                return;
            }
            let (service, cleared) = (Arc::clone(&service), Arc::clone(&waiting));
            *slot = Some(handle.spawn(async move {
                tokio::time::sleep(USAGE_WAIT).await;
                cleared.lock().unwrap_or_else(PoisonError::into_inner).take();
                Self::run_tick(&service);
            }));
        });
        let service = Arc::clone(&self.service);
        let interval = tokio::spawn(async move {
            let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
            loop {
                ticks.tick().await;
                Self::run_tick(&service);
            }
        });
        Self::run_tick(&self.service);
        *running = Some(Running { _events: events, tasks: vec![interval], pending });
    }

    /// The stop function of `start()`: no more checks (a check that runs now ends).
    pub fn stop(&self) {
        if let Some(running) = self.running.lock().unwrap_or_else(PoisonError::into_inner).take() {
            running.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_windows_get_all_but_a_reminder_for_another_member() {
        let reminder = json!({ "type": "leftover-reminder" });
        let changed = json!({ "type": "leftover-changed" });
        assert!(event_for_local(&changed, Some("m2"), Some("m1")));
        assert!(event_for_local(&reminder, None, Some("m1")));
        assert!(event_for_local(&reminder, Some(OWNER_KEY), None));
        assert!(event_for_local(&reminder, Some("m1"), Some("m1")));
        assert!(!event_for_local(&reminder, Some("m2"), Some("m1")));
        assert!(!event_for_local(&reminder, Some("m2"), None));
    }

    #[tokio::test]
    async fn without_an_agent_host_the_windows_get_the_event() {
        let folder = tempfile::tempdir().unwrap();
        let host = LeftoverHost::new(folder.path(), AppServices::not_ready());
        let sent: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let sink = Arc::clone(&sent);
        host.set_emitter(Arc::new(move |event, payload| sink.lock().unwrap().push((event.to_owned(), payload))));
        host.ports.notify(OWNER_KEY, json!({ "type": "leftover-reminder", "jobId": "j1" })).await;
        host.ports.notify("m2", json!({ "type": "leftover-reminder", "jobId": "j2" })).await;
        host.ports.notify("m2", json!({ "type": "leftover-changed" })).await;
        let sent = sent.lock().unwrap().clone();
        assert_eq!(
            sent,
            vec![
                (
                    "agent:event".to_owned(),
                    json!({ "serverId": "local", "event": { "type": "leftover-reminder", "jobId": "j1" } })
                ),
                ("agent:event".to_owned(), json!({ "serverId": "local", "event": { "type": "leftover-changed" } })),
            ]
        );
    }
}
