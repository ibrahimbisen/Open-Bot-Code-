//! The account profile refresh of `src/main/application-services.ts`: while the main window has the focus, the profile
//! is read again every `REMOTE_ACCOUNT_CHECK_INTERVAL_MS` (15 minutes; the first read one interval after the focus).
//! A tick during a running read asks for one more read after it. The teardown (`TEARDOWN_ORDER.updater`, "account
//! profile refresh") ends the timer and the running read.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::task::AbortHandle;

use crate::central_auth::CentralAuth;

/// `REMOTE_ACCOUNT_CHECK_INTERVAL_MS` (`packages/team-client/src/remote-directory.ts`).
pub const REMOTE_ACCOUNT_CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// `TEARDOWN_ORDER.updater`: the step of the teardown that stops the refresh.
pub const PROFILE_REFRESH_TEARDOWN_ORDER: f64 = 10.0;

#[derive(Default)]
struct State {
    active: bool,
    refreshing: bool,
    again: bool,
    timer: Option<AbortHandle>,
}

/// `refreshAccountProfile`, `startProfileTimer` and `stopProfileTimer`.
#[derive(Clone)]
pub struct ProfileRefresh {
    auth: CentralAuth,
    interval: Duration,
    runtime: tokio::runtime::Handle,
    state: Arc<Mutex<State>>,
}

impl ProfileRefresh {
    /// Must be called inside a tokio runtime: the timer runs there, whatever thread reports the focus.
    pub fn new(auth: CentralAuth) -> Self {
        Self::with_interval(auth, REMOTE_ACCOUNT_CHECK_INTERVAL)
    }

    pub fn with_interval(auth: CentralAuth, interval: Duration) -> Self {
        let state = Arc::new(Mutex::new(State { active: true, ..State::default() }));
        Self { auth, interval, runtime: tokio::runtime::Handle::current(), state }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `mainWindow.on("focus", startProfileTimer)` and `mainWindow.on("blur", stopProfileTimer)`.
    pub fn main_window_focus(&self, focused: bool) {
        let mut state = self.state();
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        if !focused || !state.active {
            return;
        }
        let this = self.clone();
        let interval = self.interval;
        let task = self.runtime.spawn(async move {
            let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticks.tick().await;
                let run = this.clone();
                tokio::spawn(async move { run.refresh().await });
            }
        });
        state.timer = Some(task.abort_handle());
    }

    /// `refreshAccountProfile()`.
    pub async fn refresh(&self) {
        {
            let mut state = self.state();
            if !state.active {
                return;
            }
            if state.refreshing {
                state.again = true;
                return;
            }
            state.refreshing = true;
        }
        loop {
            self.state().again = false;
            self.auth.refresh_profile().await;
            let state = self.state();
            if !(state.again && state.active) {
                break;
            }
        }
        self.state().refreshing = false;
    }

    /// The teardown step: no more reads, no timer, and `centralAuth.stopProfileRefresh()`.
    pub fn stop(&self) {
        let mut state = self.state();
        state.active = false;
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        drop(state);
        self.auth.stop_profile_refresh();
    }

    /// Whether the timer runs (the main window has the focus and the refresh is not stopped).
    pub fn timer_running(&self) -> bool {
        self.state().timer.is_some()
    }
}
