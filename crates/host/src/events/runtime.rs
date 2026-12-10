//! `HostEventsRuntime` (`src/main/host-events-runtime.ts`): runs the route syncs of the host events one at a time
//! (a sync asked for while one runs is queued, `all` wins), and tries a sync that was not ready again after 30 s,
//! doubling up to 15 minutes.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::task::{AbortHandle, JoinHandle};

use super::service::HostEventsService;

const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(15 * 60);

struct State {
    running: bool,
    active: bool,
    /// `#queued`: the `all` of the next sync.
    queued: Option<bool>,
    /// `#retry`: the `all` of the retry that waits.
    retry: Option<bool>,
    retry_delay: Duration,
    /// The scope of the runtime: its drain and its retry timers, cancelled by `stop`.
    tasks: Vec<AbortHandle>,
}

pub struct HostEventsRuntime {
    service: Arc<HostEventsService>,
    state: Mutex<State>,
    this: Weak<HostEventsRuntime>,
    /// The runtime where the runtime was made: a sync can be asked for from any thread (an event hub).
    handle: Option<Handle>,
}

impl HostEventsRuntime {
    pub fn new(service: Arc<HostEventsService>) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            service,
            state: Mutex::new(State {
                running: false,
                active: false,
                queued: None,
                retry: None,
                retry_delay: RETRY_FIRST,
                tasks: Vec::new(),
            }),
            this: this.clone(),
            handle: Handle::try_current().ok(),
        })
    }

    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> JoinHandle<()> {
        match &self.handle {
            Some(handle) => handle.spawn(task),
            None => tokio::spawn(task),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn service(&self) -> &Arc<HostEventsService> {
        &self.service
    }

    /// `start()`: a first sync of every route.
    pub fn start(&self) {
        {
            let mut state = self.state();
            if state.running {
                return;
            }
            state.running = true;
        }
        self.sync_routes(true);
    }

    /// `syncRoutes({ all })`.
    pub fn sync_routes(&self, all: bool) {
        let mut state = self.state();
        if !state.running {
            return;
        }
        state.queued = Some(all || state.queued == Some(true));
        if state.active {
            return;
        }
        state.active = true;
        let Some(this) = self.this.upgrade() else { return };
        let task = self.spawn(async move {
            this.drain().await;
            let queued = {
                let mut state = this.state();
                state.active = false;
                state.queued
            };
            if let Some(all) = queued {
                this.sync_routes(all);
            }
        });
        state.tasks.retain(|task| !task.is_finished());
        state.tasks.push(task.abort_handle());
    }

    /// `setAccountPrincipal(principalId)`.
    pub fn set_account_principal(&self, principal: Option<String>) {
        self.service.set_account_principal(principal);
    }

    /// `stop()`: no sync from now on; the running sync and the waiting retries are cancelled.
    pub fn stop(&self) {
        let tasks = {
            let mut state = self.state();
            state.running = false;
            // `Effect.ensuring` of the interrupted drain.
            state.active = false;
            std::mem::take(&mut state.tasks)
        };
        for task in tasks {
            task.abort();
        }
    }

    async fn drain(&self) {
        loop {
            let Some(all) = self.state().queued.take() else { return };
            let ready = self.service.sync_routes(all).await;
            self.settle(all, ready);
        }
    }

    fn settle(&self, all: bool, ready: bool) {
        let mut state = self.state();
        if ready {
            state.retry_delay = RETRY_FIRST;
            return;
        }
        if let Some(retry) = state.retry.as_mut() {
            *retry |= all;
            return;
        }
        state.retry = Some(all);
        let delay = state.retry_delay;
        state.retry_delay = (delay * 2).min(RETRY_MAX);
        let Some(this) = self.this.upgrade() else { return };
        let task = self.spawn(async move {
            tokio::time::sleep(delay).await;
            let retry = this.state().retry.take().unwrap_or(false);
            this.sync_routes(retry);
        });
        state.tasks.push(task.abort_handle());
    }
}
