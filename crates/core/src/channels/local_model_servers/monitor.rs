//! `LocalModelServerMonitor` (`src/main/local-model-servers/monitor.ts`): the readings of the saved local model
//! servers, polled while a window watches them (every 10 s while one is visible, every 60 s while all are hidden,
//! longer after failures), plus the server test and the host scan of the setup form. The readings themselves are
//! `codebot_services::model_servers::measure_server` (the port of `measureServer`).
use super::contract::{
    LIMIT_AGENT_NAME, LIMIT_SERVERS, display_url, gpu_status_key_allowed, hostname, js_slice, monitored, number, product_name,
    suggest_server_id, url_host, with_limits,
};
use super::inputs::TestInput;
use codebot_host_admin::picker::ReleaseCatalog;
use codebot_provider_admin::texts::text;
use codebot_services::model_servers::{Credentials, MeasureOptions, MeasureTarget, ServerReader, host_scan_targets, server_credentials};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::{Semaphore, watch};

/// `MonitorTiming`.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub visible_ms: f64,
    pub hidden_ms: f64,
    pub request_timeout_ms: u64,
    pub test_timeout_ms: u64,
    pub scan_timeout_ms: u64,
    pub backoff_limit: f64,
}

/// `DEFAULT_MONITOR_TIMING`.
pub const DEFAULT_TIMING: Timing = Timing {
    visible_ms: 10_000.0,
    hidden_ms: 60_000.0,
    request_timeout_ms: 3_000,
    test_timeout_ms: 8_000,
    scan_timeout_ms: 1_500,
    backoff_limit: 6.0,
};

const POLL_CONCURRENCY: usize = 8;

/// Runs `run` after `delay_ms`; the answer cancels it (`MonitorSchedule`).
pub type Cancel = Box<dyn FnOnce() + Send>;
pub type Schedule = Arc<dyn Fn(f64, Box<dyn FnOnce() + Send>) -> Cancel + Send + Sync>;
/// The saved servers (`customProviders.localServers()`): `LocalModelServerEntry` JSON.
pub type Entries = Arc<dyn Fn() -> Vec<Value> + Send + Sync>;
/// `measureServer(target, options)`.
pub type Measure = Arc<dyn Fn(MeasureTarget, MeasureOptions) -> Pin<Box<dyn Future<Output = Value> + Send>> + Send + Sync>;

/// `measureServer` over a reader, off the async threads (the reads block).
pub fn measure_with(reader: Arc<dyn ServerReader + Send + Sync>) -> Measure {
    Arc::new(move |target, options| {
        let reader = Arc::clone(&reader);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || codebot_services::model_servers::measure_server(&target, &options, reader.as_ref()))
                .await
                .unwrap_or_else(|_| json!({ "online": false, "unauthorized": false, "models": [], "metrics": [] }))
        })
    })
}

/// `timerSchedule`: a tokio timer.
pub fn tokio_schedule() -> Schedule {
    Arc::new(|delay_ms, run| {
        let task = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms.max(0.0) as u64)).await;
            run();
        });
        Box::new(move || task.abort())
    })
}

pub struct Options {
    pub entries: Entries,
    pub catalog: Option<Arc<ReleaseCatalog>>,
    pub timing: Timing,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub schedule: Schedule,
    pub measure: Measure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
}

struct Subscriber {
    listener: Arc<dyn Fn(Value) + Send + Sync>,
    visibility: Visibility,
}

struct EntryState {
    /// Tells a state apart from a later one of the same id (`this.#states.get(entry.id) !== state`).
    generation: u64,
    fingerprint: String,
    kind: Value,
    version: Value,
    kind_confirmed: bool,
    reading: Option<Value>,
    online: Option<bool>,
    checked_at: Option<f64>,
    last_online_at: Option<f64>,
    failures: u32,
}

struct Poll {
    done: watch::Receiver<bool>,
    task: tokio::task::AbortHandle,
}

#[derive(Default)]
struct Inner {
    states: HashMap<String, EntryState>,
    polls: HashMap<String, Poll>,
    subscribers: HashMap<u64, Subscriber>,
    cancel_timer: Option<Cancel>,
    tick: Option<(watch::Receiver<bool>, tokio::task::AbortHandle)>,
    ticking: bool,
    closed: bool,
}

pub struct Monitor {
    options: Options,
    inner: Mutex<Inner>,
    next: AtomicU64,
    me: Weak<Monitor>,
}

/// `NO_READING`.
fn no_reading() -> Value {
    json!({
        "kind": null, "version": null, "error": null, "responseMs": null, "availableModels": null, "loadedModels": null,
        "gpus": null, "gpuFormat": null, "gpuError": null, "modelMemoryBytes": null, "metrics": [],
    })
}

/// `readingOf(measurement)`.
fn reading_of(measurement: &Value) -> Value {
    let field = |name: &str| measurement.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "kind": field("kind"), "version": field("version"), "error": field("error"), "responseMs": field("responseMs"),
        "availableModels": field("availableModels"), "loadedModels": field("loadedModels"), "gpus": field("gpus"),
        "gpuFormat": field("gpuFormat"), "gpuError": field("gpuError"), "modelMemoryBytes": field("modelMemoryBytes"),
        "metrics": measurement.get("metrics").cloned().unwrap_or_else(|| json!([])),
    })
}

fn text_field<'a>(entry: &'a Value, name: &str) -> &'a str {
    entry.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn settings_of(entry: &Value) -> Value {
    entry.get("settings").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}))
}

/// `fingerprintOf(entry)`.
fn fingerprint_of(entry: &Value) -> String {
    let settings = settings_of(entry);
    json!([
        entry["baseUrl"],
        settings.get("gpuStatusUrl").cloned().unwrap_or(Value::Null),
        settings.get("gpuStatusUsesKey") == Some(&Value::Bool(true)),
        !entry["apiKey"].is_null(),
    ])
    .to_string()
}

fn headers_of(entry: Option<&Value>) -> Vec<(String, String)> {
    entry
        .and_then(|entry| entry.get("headers"))
        .and_then(Value::as_array)
        .map(|headers| {
            headers
                .iter()
                .map(|header| (text_field(header, "name").to_owned(), text_field(header, "value").to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

/// `targetOf(baseUrl, apiKey, headers, settings)`.
fn target_of(base_url: &str, api_key: Option<&str>, headers: &[(String, String)], settings: &Value) -> MeasureTarget {
    let credentials: Option<Credentials> = server_credentials(base_url, api_key, headers);
    MeasureTarget {
        base_url: base_url.to_owned(),
        gpu_credentials: if gpu_status_key_allowed(settings, base_url) { credentials.clone() } else { None },
        credentials,
        gpu_status_url: settings.get("gpuStatusUrl").and_then(Value::as_str).map(str::to_owned),
    }
}

fn entry_target(entry: &Value) -> MeasureTarget {
    target_of(text_field(entry, "baseUrl"), entry["apiKey"].as_str(), &headers_of(Some(entry)), &settings_of(entry))
}

fn options(timeout_ms: u64, kind: Option<&Value>, version: Option<&Value>) -> MeasureOptions {
    MeasureOptions {
        timeout_ms,
        known_kind: kind.and_then(Value::as_str).map(str::to_owned),
        known_version: version.and_then(Value::as_str).map(str::to_owned),
    }
}

fn id_of(entry: &Value) -> String {
    text_field(entry, "id").to_owned()
}

impl Monitor {
    pub fn new(options: Options) -> Arc<Self> {
        Arc::new_cyclic(|me| Self { options, inner: Mutex::new(Inner::default()), next: AtomicU64::new(1), me: me.clone() })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> f64 {
        (self.options.now)()
    }

    /// `statuses()`.
    pub fn statuses(&self) -> Value {
        let entries = (self.options.entries)();
        let mut inner = self.lock();
        self.forget_removed(&mut inner, &entries);
        Value::Array(entries.iter().take(LIMIT_SERVERS).map(|entry| self.status(&mut inner, entry)).collect())
    }

    /// `subscribe(listener, visibility)`: the key of the subscription.
    pub fn subscribe(&self, listener: Arc<dyn Fn(Value) + Send + Sync>, visibility: Visibility) -> u64 {
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        self.lock().subscribers.insert(key, Subscriber { listener, visibility });
        self.arm();
        key
    }

    /// `subscription.setVisibility(next)`.
    pub fn set_visibility(&self, key: u64, visibility: Visibility) {
        {
            let mut inner = self.lock();
            let Some(subscriber) = inner.subscribers.get_mut(&key) else { return };
            if subscriber.visibility == visibility {
                return;
            }
            subscriber.visibility = visibility;
        }
        self.arm();
    }

    /// `subscription.close()`.
    pub fn unsubscribe(&self, key: u64) {
        let removed = self.lock().subscribers.remove(&key).is_some();
        if removed {
            self.arm();
        }
    }

    pub fn subscriber_count(&self) -> usize {
        self.lock().subscribers.len()
    }

    pub fn timer_armed(&self) -> bool {
        self.lock().cancel_timer.is_some()
    }

    /// `refresh(id)`: reads the watched servers (one, or all for `None`) now.
    pub async fn refresh(&self, id: Option<&str>) -> Value {
        let targets: Vec<Value> = self.monitored().into_iter().filter(|entry| id.is_none_or(|id| text_field(entry, "id") == id)).collect();
        {
            let mut inner = self.lock();
            for entry in &targets {
                self.state_of(&mut inner, entry).failures = 0;
            }
        }
        self.poll_all(targets).await;
        self.arm();
        self.statuses()
    }

    /// `settled()`: waits until no tick and no reading runs (tests).
    pub async fn settled(&self) {
        loop {
            let tick = self.lock().tick.as_ref().map(|(done, _)| done.clone());
            if let Some(mut done) = tick {
                let _ = done.wait_for(|done| *done).await;
                continue;
            }
            let polls: Vec<watch::Receiver<bool>> = self.lock().polls.values().map(|poll| poll.done.clone()).collect();
            if polls.is_empty() {
                return;
            }
            for mut done in polls {
                let _ = done.wait_for(|done| *done).await;
            }
        }
    }

    /// `test(input)`: reads a server of the setup form, with the saved key when the form keeps it.
    pub async fn test(&self, input: &TestInput) -> Value {
        let entries = (self.options.entries)();
        let saved = input.saved_provider_id.as_deref().and_then(|id| entries.iter().find(|entry| text_field(entry, "id") == id));
        let kept = saved.filter(|saved| codebot_provider_admin::custom::same_origin(text_field(saved, "baseUrl"), &input.base_url));
        let mut settings = serde_json::Map::new();
        if let Some(url) = &input.gpu_status_url {
            settings.insert("gpuStatusUrl".to_owned(), json!(url));
        }
        if input.gpu_status_uses_key {
            settings.insert("gpuStatusUsesKey".to_owned(), json!(true));
        }
        let api_key = input.api_key.clone().or_else(|| kept.and_then(|kept| kept["apiKey"].as_str().map(str::to_owned)));
        let target = target_of(&input.base_url, api_key.as_deref(), &headers_of(kept), &Value::Object(settings));
        let measurement = (self.options.measure)(target, options(self.options.timing.test_timeout_ms, None, None)).await;
        let taken: HashSet<String> = entries.iter().map(id_of).collect();
        let product = measurement["kind"].as_str().and_then(product_name);
        let base = if !input.name.is_empty() {
            input.name.clone()
        } else if let Some(product) = product {
            product.to_owned()
        } else {
            hostname(&input.base_url)
        };
        let mut result = reading_of(&measurement);
        let map = result.as_object_mut().expect("object");
        map.insert("online".to_owned(), json!(measurement["online"] == true));
        map.insert("models".to_owned(), Value::Array(self.with_limits(models_of(&measurement))));
        map.insert("suggestedId".to_owned(), json!(suggest_server_id(&base, &|id| taken.contains(id))));
        result
    }

    /// `scanHost(host)`: the servers that answer on the host (its own address, then the usual ports).
    pub async fn scan_host(&self, host: &str) -> Result<Value, String> {
        let Some(targets) = host_scan_targets(host) else { return Err(text("error.localServer.scanHostInvalid")) };
        let timeout = self.options.timing.scan_timeout_ms;
        let readings = targets.iter().map(|base_url| {
            let target = MeasureTarget { base_url: base_url.clone(), ..MeasureTarget::default() };
            (self.options.measure)(target, options(timeout, None, None))
        });
        let measured: Vec<Value> = join_all(readings.collect()).await;
        let mut taken: HashSet<String> = (self.options.entries)().iter().map(id_of).collect();
        let mut candidates = Vec::new();
        for (base_url, measurement) in targets.iter().zip(measured) {
            let online = measurement["online"] == true;
            let unauthorized = measurement["unauthorized"] == true;
            if !online && !unauthorized {
                continue;
            }
            let kind = if online { measurement["kind"].clone() } else { Value::Null };
            let host_name = hostname(base_url);
            let id = suggest_server_id(&format!("{}-{host_name}", kind.as_str().unwrap_or("server")), &|id| taken.contains(id));
            taken.insert(id.clone());
            candidates.push(json!({
                "id": id,
                "name": candidate_name(kind.as_str(), base_url),
                "baseUrl": base_url,
                "kind": kind,
                "version": if online { measurement["version"].clone() } else { Value::Null },
                "needsKey": unauthorized,
                "responseMs": measurement.get("responseMs").cloned().unwrap_or(Value::Null),
                "models": self.with_limits(models_of(&measurement)),
            }));
        }
        Ok(Value::Array(candidates))
    }

    /// `close()`: no more readings and no more events.
    pub fn close(&self) {
        let (cancel, polls, tick) = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            inner.closed = true;
            inner.subscribers.clear();
            let polls: Vec<_> = inner.polls.drain().map(|(_, poll)| poll.task).collect();
            (inner.cancel_timer.take(), polls, inner.tick.take())
        };
        if let Some(cancel) = cancel {
            cancel();
        }
        for task in polls {
            task.abort();
        }
        if let Some((_, task)) = tick {
            task.abort();
        }
    }

    fn with_limits(&self, models: Vec<Value>) -> Vec<Value> {
        with_limits(models, self.options.catalog.as_deref())
    }

    async fn poll_all(&self, entries: Vec<Value>) {
        let Some(me) = self.me.upgrade() else { return };
        let gate = Arc::new(Semaphore::new(POLL_CONCURRENCY));
        let mut set = tokio::task::JoinSet::new();
        for entry in entries {
            let (me, gate) = (Arc::clone(&me), Arc::clone(&gate));
            set.spawn(async move {
                let _permit = gate.acquire_owned().await;
                me.poll(entry).await;
            });
        }
        while set.join_next().await.is_some() {}
    }

    /// `#poll(entry)`: one reading of a server at a time; a second call waits for the running one.
    async fn poll(self: Arc<Self>, entry: Value) {
        let id = id_of(&entry);
        let mut done = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            self.state_of(&mut inner, &entry);
            if let Some(poll) = inner.polls.get(&id) {
                poll.done.clone()
            } else {
                let (sender, receiver) = watch::channel(false);
                let me = Arc::clone(&self);
                let poll_id = id.clone();
                let token = receiver.clone();
                let task = tokio::spawn(async move {
                    me.measure(&entry).await;
                    let mut inner = me.lock();
                    if inner.polls.get(&poll_id).is_some_and(|poll| poll.done.same_channel(&token)) {
                        inner.polls.remove(&poll_id);
                    }
                    drop(inner);
                    let _ = sender.send(true);
                });
                inner.polls.insert(id, Poll { done: receiver.clone(), task: task.abort_handle() });
                receiver
            }
        };
        let _ = done.wait_for(|done| *done).await;
    }

    /// `#measure(entry)`.
    async fn measure(&self, entry: &Value) {
        let (generation, kind, version) = {
            let mut inner = self.lock();
            let state = self.state_of(&mut inner, entry);
            let known = state.kind_confirmed;
            (state.generation, known.then(|| state.kind.clone()), known.then(|| state.version.clone()))
        };
        let measurement = (self.options.measure)(
            entry_target(entry),
            options(self.options.timing.request_timeout_ms, kind.as_ref(), version.as_ref()),
        )
        .await;
        {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            let now = self.now();
            let Some(state) = inner.states.get_mut(&id_of(entry)).filter(|state| state.generation == generation) else { return };
            state.checked_at = Some(now);
            let online = measurement["online"] == true;
            state.online = Some(online);
            if online {
                state.last_online_at = Some(now);
                state.failures = 0;
                state.kind = measurement["kind"].clone();
                state.version = measurement["version"].clone();
                state.kind_confirmed = true;
            } else {
                state.failures += 1;
                state.kind_confirmed = false;
            }
            let mut reading = reading_of(&measurement);
            reading["kind"] = state.kind.clone();
            reading["version"] = state.version.clone();
            state.reading = Some(reading);
        }
        self.emit();
    }

    /// `#tick()`: reads the servers that are due.
    async fn tick(&self) {
        let Some(visibility) = self.visibility() else { return };
        let now = self.now();
        let monitored = self.monitored();
        let due: Vec<Value> = {
            let mut inner = self.lock();
            monitored.into_iter().filter(|entry| self.due_at(&mut inner, entry, visibility, now) <= now).collect()
        };
        self.poll_all(due).await;
    }

    fn run_tick(&self) {
        let Some(me) = self.me.upgrade() else { return };
        let mut inner = self.lock();
        if inner.closed || inner.ticking {
            return;
        }
        inner.ticking = true;
        let (sender, receiver) = watch::channel(false);
        let token = receiver.clone();
        let task = tokio::spawn(async move {
            me.tick().await;
            {
                let mut inner = me.lock();
                inner.ticking = false;
                if inner.tick.as_ref().is_some_and(|(done, _)| done.same_channel(&token)) {
                    inner.tick = None;
                }
            }
            me.arm();
            let _ = sender.send(true);
        });
        inner.tick = Some((receiver, task.abort_handle()));
    }

    /// `#arm()`: the timer of the next due reading.
    fn arm(&self) {
        let cancel = self.lock().cancel_timer.take();
        if let Some(cancel) = cancel {
            cancel();
        }
        {
            let inner = self.lock();
            if inner.closed || inner.ticking {
                return;
            }
        }
        let Some(visibility) = self.visibility() else { return };
        let monitored = self.monitored();
        if monitored.is_empty() {
            return;
        }
        let now = self.now();
        let next = {
            let mut inner = self.lock();
            monitored.iter().map(|entry| self.due_at(&mut inner, entry, visibility, now)).fold(f64::INFINITY, f64::min)
        };
        let me = self.me.clone();
        let cancel = (self.options.schedule)(
            (next - now).max(0.0),
            Box::new(move || {
                if let Some(me) = me.upgrade() {
                    me.lock().cancel_timer = None;
                    me.run_tick();
                }
            }),
        );
        self.lock().cancel_timer = Some(cancel);
    }

    fn visibility(&self) -> Option<Visibility> {
        let inner = self.lock();
        if inner.subscribers.is_empty() {
            return None;
        }
        if inner.subscribers.values().any(|subscriber| subscriber.visibility == Visibility::Visible) {
            Some(Visibility::Visible)
        } else {
            Some(Visibility::Hidden)
        }
    }

    /// `#dueAt(entry, visibility, now)`.
    fn due_at(&self, inner: &mut Inner, entry: &Value, visibility: Visibility, now: f64) -> f64 {
        let timing = self.options.timing;
        let state = self.state_of(inner, entry);
        let Some(checked_at) = state.checked_at else { return now };
        let interval = if visibility == Visibility::Visible { timing.visible_ms } else { timing.hidden_ms };
        let factor = timing.backoff_limit.min(2f64.powi(state.failures.saturating_sub(1) as i32));
        checked_at + interval * factor
    }

    /// `#monitored()`.
    fn monitored(&self) -> Vec<Value> {
        let entries = (self.options.entries)();
        self.forget_removed(&mut self.lock(), &entries);
        entries
            .into_iter()
            .take(LIMIT_SERVERS)
            .filter(|entry| monitored(&settings_of(entry), text_field(entry, "baseUrl")))
            .collect()
    }

    /// `#forgetRemoved(entries)`.
    fn forget_removed(&self, inner: &mut Inner, entries: &[Value]) {
        if inner.states.is_empty() {
            return;
        }
        let ids: HashSet<String> = entries.iter().map(id_of).collect();
        inner.states.retain(|id, _| ids.contains(id));
        inner.polls.retain(|id, _| ids.contains(id));
    }

    /// `#stateOf(entry)`: a server whose address, GPU address or key changed starts again.
    fn state_of<'a>(&self, inner: &'a mut Inner, entry: &Value) -> &'a mut EntryState {
        let id = id_of(entry);
        let fingerprint = fingerprint_of(entry);
        let current = inner.states.get(&id).is_some_and(|state| state.fingerprint == fingerprint);
        if !current {
            let generation = self.next.fetch_add(1, Ordering::Relaxed);
            inner.states.insert(
                id.clone(),
                EntryState {
                    generation,
                    fingerprint,
                    kind: Value::Null,
                    version: Value::Null,
                    kind_confirmed: false,
                    reading: None,
                    online: None,
                    checked_at: None,
                    last_online_at: None,
                    failures: 0,
                },
            );
            inner.polls.remove(&id);
        }
        inner.states.get_mut(&id).expect("state")
    }

    /// `#status(entry)`.
    fn status(&self, inner: &mut Inner, entry: &Value) -> Value {
        let settings = settings_of(entry);
        let base_url = text_field(entry, "baseUrl");
        let watched = monitored(&settings, base_url);
        let state = if watched { Some(self.state_of(inner, entry)) } else { None };
        let mut status = state.as_ref().and_then(|state| state.reading.clone()).unwrap_or_else(no_reading);
        let state_name = match &state {
            None => "off",
            Some(state) => match state.online {
                None => "unknown",
                Some(true) => "online",
                Some(false) => "offline",
            },
        };
        let time = |value: Option<f64>| value.map_or(Value::Null, number);
        let map = status.as_object_mut().expect("object");
        map.insert("id".to_owned(), entry["id"].clone());
        map.insert("name".to_owned(), entry["name"].clone());
        map.insert("baseUrl".to_owned(), json!(display_url(base_url)));
        map.insert("hasApiKey".to_owned(), json!(!entry["apiKey"].is_null()));
        map.insert("monitored".to_owned(), json!(watched));
        map.insert("settings".to_owned(), settings);
        map.insert("state".to_owned(), json!(state_name));
        map.insert("checkedAt".to_owned(), time(state.as_ref().and_then(|state| state.checked_at)));
        map.insert("lastOnlineAt".to_owned(), time(state.as_ref().and_then(|state| state.last_online_at)));
        status
    }

    /// `#emit()`: the statuses to every subscriber.
    fn emit(&self) {
        let listeners: Vec<Arc<dyn Fn(Value) + Send + Sync>> =
            self.lock().subscribers.values().map(|subscriber| Arc::clone(&subscriber.listener)).collect();
        if listeners.is_empty() {
            return;
        }
        let statuses = self.statuses();
        for listener in listeners {
            listener(statuses.clone());
        }
    }
}

fn models_of(measurement: &Value) -> Vec<Value> {
    measurement.get("models").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// `candidateName(kind, baseUrl)`.
fn candidate_name(kind: Option<&str>, base_url: &str) -> String {
    let Ok(url) = url::Url::parse(base_url) else { return String::new() };
    let name = match kind.and_then(product_name) {
        Some(product) => format!("{product} ({})", url.host_str().unwrap_or_default()),
        None => url_host(&url),
    };
    js_slice(&name, LIMIT_AGENT_NAME)
}

/// The answers of the futures, in order (`Effect.forEach` with unbounded concurrency).
async fn join_all<T: Send + 'static>(futures: Vec<Pin<Box<dyn Future<Output = T> + Send>>>) -> Vec<T> {
    let mut set = tokio::task::JoinSet::new();
    for (index, future) in futures.into_iter().enumerate() {
        set.spawn(async move { (index, future.await) });
    }
    let mut answers: Vec<Option<T>> = std::iter::repeat_with(|| None).take(set.len()).collect();
    while let Some(joined) = set.join_next().await {
        if let Ok((index, answer)) = joined {
            answers[index] = Some(answer);
        }
    }
    answers.into_iter().flatten().collect()
}
