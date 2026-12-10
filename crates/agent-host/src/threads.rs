//! The task threads of the agents: `AgentTasks` (`src/backend/agent-tasks/agent-tasks.ts`) over the thread store
//! (`agent-thread-store.ts`), the task methods of `AgentService`, and the channels `agent:tasks:*` (16).
//!
//! Owner: AGENT-TASKS. Each channel is added to [`METHODS`] when its handler is registered here (the Tauri shell passes
//! only these names to the core).
//!
//! Parts:
//! - [`store`]: `AgentThreadStore` (the SQL is `codebot_db::agent_threads`).
//! - [`tasks`]: `AgentTasks` (the open-thread rules, the public list, the task tools and reports, `tasks.event`).
//! - [`service`]: the task methods of `AgentService` and `HostService`.
//! - [`inputs`], [`renderer`]: the payload decoders and the channels.
//! - [`ports`]: the engine ports of the tasks, channels, lanes and waits, and the direct hooks of the turn route.
//! - [`deps`]: the calls into the parts of other owners (one file to switch when each part lands).
//!
//! Every function runs on the agent thread, as `AgentTasks` runs on the JavaScript event loop.
use crate::host::AgentHost;
use codebot_bridge::server::Registry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub mod deps;
pub mod inputs;
pub mod ports;
pub mod renderer;
pub mod service;
pub mod store;
pub mod tasks;

pub use ports::{install, register_ports};
pub use renderer::METHODS;

pub fn register(registry: &mut Registry, host: &Arc<AgentHost>) {
    renderer::register(registry, host);
}

/// The clock and the id maker of the task part (`new Date().toISOString()` and `randomUUID()`). Tests use a manual
/// clock and ids `<prefix><n>`, as the recorders fake them.
#[derive(Default)]
pub struct Clock {
    manual: Mutex<Option<ManualClock>>,
}

struct ManualClock {
    now_ms: i64,
    prefix: String,
    ids: u64,
    /// The waiting `setTimeout`s, in the order they were set.
    timers: Vec<ManualTimer>,
}

struct ManualTimer {
    due_ms: i64,
    fire: tokio::sync::oneshot::Sender<()>,
}

impl Clock {
    /// Tests: the clock stays at `now_ms` until [`Clock::set_now`]; ids are `<prefix>1`, `<prefix>2`, ...
    pub fn use_manual(&self, now_ms: i64, prefix: &str) {
        *lock(&self.manual) = Some(ManualClock { now_ms, prefix: prefix.to_string(), ids: 0, timers: Vec::new() });
    }

    /// Tests: how many ids the manual clock gave (0 when it is not manual); a test that opens a new host carries it on.
    pub fn ids_given(&self) -> u64 {
        lock(&self.manual).as_ref().map_or(0, |manual| manual.ids)
    }

    /// Tests: fires the first waiting timer that is due at `until_ms` (the earliest; of equal times the first set) and
    /// moves the clock to its time, as a fake `setTimeout` does. A timer whose wait was dropped (`clearTimeout`) is
    /// skipped. False when no timer is due.
    pub fn fire_next(&self, until_ms: i64) -> bool {
        let mut guard = lock(&self.manual);
        let Some(manual) = guard.as_mut() else { return false };
        manual.timers.retain(|timer| !timer.fire.is_closed());
        let next = manual
            .timers
            .iter()
            .enumerate()
            .filter(|(_, timer)| timer.due_ms <= until_ms)
            .min_by_key(|(index, timer)| (timer.due_ms, *index))
            .map(|(index, _)| index);
        let Some(index) = next else { return false };
        let timer = manual.timers.remove(index);
        manual.now_ms = manual.now_ms.max(timer.due_ms);
        let _ = timer.fire.send(());
        true
    }

    /// `setTimeout(resolve, ms)`: a real sleep, or with the manual clock a wait until a test fires it.
    pub fn sleep(&self, ms: u64) -> impl std::future::Future<Output = ()> + Send + 'static {
        let manual = lock(&self.manual).as_mut().map(|manual| {
            let (fire, fired) = tokio::sync::oneshot::channel();
            let due_ms = manual.now_ms.saturating_add(i64::try_from(ms.max(1)).unwrap_or(i64::MAX));
            manual.timers.push(ManualTimer { due_ms, fire });
            fired
        });
        async move {
            match manual {
                Some(fired) => {
                    let _ = fired.await;
                }
                None => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
            }
        }
    }

    /// `Effect.timeoutOption(ms)`: the value of `work`, or `None` when [`Clock::sleep`] ends first.
    pub async fn timeout<T>(&self, ms: u64, work: impl std::future::Future<Output = T>) -> Option<T> {
        let sleep = self.sleep(ms);
        tokio::select! {
            biased;
            value = work => Some(value),
            () = sleep => None,
        }
    }

    /// Tests: moves the manual clock.
    pub fn set_now(&self, now_ms: i64) {
        if let Some(manual) = lock(&self.manual).as_mut() {
            manual.now_ms = now_ms;
        }
    }

    /// `Date.now()`.
    pub fn now_ms(&self) -> i64 {
        match lock(&self.manual).as_ref() {
            Some(manual) => manual.now_ms,
            None => codebot_db::schema::now_millis(),
        }
    }

    /// `new Date().toISOString()`.
    pub fn now_iso(&self) -> String {
        codebot_db::schema::iso_from_millis(self.now_ms())
    }

    /// `randomUUID()`.
    pub fn uuid(&self) -> String {
        match lock(&self.manual).as_mut() {
            Some(manual) => {
                manual.ids += 1;
                format!("{}{}", manual.prefix, manual.ids)
            }
            None => uuid::Uuid::new_v4().to_string(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `#pendingTaskStarts` of `AgentService`: the callers that wait for a start with the same client message id.
pub type PendingStarts = std::collections::HashMap<String, Vec<tokio::sync::oneshot::Sender<crate::error::AgentResult<serde_json::Value>>>>;

/// The state of the task part of one host (the private fields of `AgentTasks`, `#pendingTaskStarts`).
pub struct Threads {
    pub clock: Clock,
    state: Mutex<tasks::TaskState>,
    pending_starts: Mutex<PendingStarts>,
    /// `#branches` (one branch at a time).
    pub(crate) branches: tokio::sync::Semaphore,
    /// `#starts` (one `start_task` or `message_task` at a time).
    pub(crate) starts: tokio::sync::Semaphore,
}

impl Default for Threads {
    fn default() -> Self {
        Self {
            clock: Clock::default(),
            state: Mutex::default(),
            pending_starts: Mutex::default(),
            branches: tokio::sync::Semaphore::new(1),
            starts: tokio::sync::Semaphore::new(1),
        }
    }
}

impl Threads {
    pub(crate) fn state(&self) -> MutexGuard<'_, tasks::TaskState> {
        lock(&self.state)
    }

    pub(crate) fn pending_starts(&self) -> MutexGuard<'_, PendingStarts> {
        lock(&self.pending_starts)
    }
}

/// Logs a failure of work that the TS code runs with `Effect.catchCause(logWarning)`.
pub(crate) fn log_failure(message: &str, result: crate::error::AgentResult<()>) {
    if let Err(error) = result {
        tracing::warn!(error = %error.message, "{message}");
    }
}

/// `fork(work)` of the TS hooks (`Effect.forkIn(scope, { startImmediately: true })`): on the agent thread the work
/// runs now, up to its first wait, and the rest runs later on the agent thread (`spawn_local` on its `LocalSet`; the
/// first poll there gives the real waker). Off the agent thread it all runs later on the agent thread.
pub(crate) fn fork<F, Fut>(host: &Arc<AgentHost>, make: F)
where
    F: FnOnce(Arc<AgentHost>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    if !host.on_agent_thread() {
        host.spawn(make);
        return;
    }
    let mut work = Box::pin(make(Arc::clone(host)));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    if work.as_mut().poll(&mut context).is_pending() {
        tokio::task::spawn_local(work);
    }
}
