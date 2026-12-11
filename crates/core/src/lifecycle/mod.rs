//! M2: the start, life and stop of the app's background services in an app without a TypeScript main process (the
//! Tauri shell), in the order of Electron main (`src/main/application-services.ts`, `src/main/index.ts`).
//!
//! Owner: CORE3-C. The core calls [`start`] once, right after the channel groups are registered
//! (`Services::register_with`); a second call does nothing.
//!
//! - Starts: one list of [`Step`]s, run one after the other in Electron's order ([`run_steps`]). A step that fails or
//!   panics is logged and the next step still runs (Electron's `void start().catch(logger.warn)`).
//! - Stops: on the core's [`crate::channels::Teardown`] with the step numbers of Electron's `TEARDOWN_ORDER`. The
//!   shell's quit runs them through `Core::shutdown` (`Background::shutdown`), after its own quit steps and the Velm
//!   stop (`velm`, 7, is in the shell's quit steps).
//!
//! The services, in Electron's start order:
//!
//! | Service | Start | Stop |
//! | --- | --- | --- |
//! | Messaging loop, WhatsApp runtime | the `messaging` group's `register` (MSG3): `MessagingService.start()`; WhatsApp numbers start with their connections | 85 (messaging), 85.5, 86 (MSG3) |
//! | Machine alert check | not started: Electron stopped starting it (commit 436338c2a), [`MACHINE_RESOURCES_SHOWN`] | 21 (here) |
//! | Servers on this computer | [`local_servers`]: `load`, then `initialize` + `accountChanged` (not in a local server child) | 57 (here) |
//! | Team host | `HostApp::bind` (SRV2): `publishOnLaunch` and the account changes; the launch publish retry ([`host_retry`]) here | 14.5 (here), 90 (SRV2) |
//! | Routine scheduler | [`crate::routine_consumer::start`], after the agent service started (it settles the overdue routines first) ([`ROUTINE_SCHEDULER_CONSUMER`]) | `Background::shutdown` |
//! | Velm | `velm:*` (off unless `CODEBOT_VELM=1`) | the shell's quit steps (7) |
use crate::channels::Context;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

pub mod host_retry;
pub mod local_servers;

/// `MACHINE_RESOURCES_SHOWN` (`src/renderer/src/features/files/machine-resources.ts`): the machine use and its alerts
/// are hidden, and since commit 436338c2a Electron main does not start the machine alert check.
pub const MACHINE_RESOURCES_SHOWN: bool = false;

/// Whether something in this app answers the routine scheduler's `workflows:scheduler.enqueue` event (puts the run in
/// the agent's mailbox). Yes: [`crate::routine_consumer`] with `codebot_agent_host::routines::enqueue_run`. Without a
/// consumer the scheduler would make each due run, move its trigger on and then fail the delivery, so the occurrence
/// would be lost.
pub const ROUTINE_SCHEDULER_CONSUMER: bool = true;

/// `TEARDOWN_ORDER` of `src/main/application-services.ts`, for the stops of this module.
pub mod teardown_order {
    pub const LAUNCH_PUBLISH_RETRY: f64 = 14.5;
    pub const MACHINE_ALERTS: f64 = 21.0;
    pub const LOCAL_SERVERS: f64 = 57.0;
}

/// A boxed start of a step.
pub type StepFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// One start of the list: its name (for the log), whether it runs (its flag), and the start.
pub struct Step {
    pub name: &'static str,
    pub enabled: bool,
    pub start: Box<dyn FnOnce() -> StepFuture + Send>,
}

impl Step {
    pub fn new<F, Fut>(name: &'static str, enabled: bool, start: F) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        Self { name, enabled, start: Box::new(move || Box::pin(start())) }
    }
}

/// What became of a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Started,
    /// Its flag is off.
    Skipped,
    /// It failed or panicked (the message); the steps after it still ran.
    Failed(String),
}

/// Runs the steps one after the other, each on its own task, so that an error or a panic of one is logged and does
/// not keep the others from starting. Must be called inside a tokio runtime.
pub async fn run_steps(steps: Vec<Step>) -> Vec<(&'static str, Outcome)> {
    let mut outcomes = Vec::with_capacity(steps.len());
    for step in steps {
        if !step.enabled {
            outcomes.push((step.name, Outcome::Skipped));
            continue;
        }
        let outcome = match tokio::spawn((step.start)()).await {
            Ok(Ok(())) => Outcome::Started,
            Ok(Err(message)) => Outcome::Failed(message),
            Err(error) => Outcome::Failed(if error.is_panic() { "panicked".to_owned() } else { error.to_string() }),
        };
        if let Outcome::Failed(message) = &outcome {
            tracing::warn!(step = step.name, error = %message, "A service of the app did not start.");
        }
        outcomes.push((step.name, outcome));
    }
    outcomes
}

/// The lifecycle of the app's services (one per core, `Context::shared`).
pub struct Lifecycle {
    /// The launch publish retry of the team host (`launchPublishRetry`); `None` in a local server child.
    pub host_retry: Option<Arc<host_retry::HostStartRetry>>,
    outcomes: Mutex<Option<Vec<(&'static str, Outcome)>>>,
    started: tokio::sync::Notify,
}

impl Lifecycle {
    /// The outcomes of the start list, once it ran.
    pub fn outcomes(&self) -> Option<Vec<(&'static str, Outcome)>> {
        self.outcomes.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Waits until the start list ran, and gives its outcomes.
    pub async fn started(&self) -> Vec<(&'static str, Outcome)> {
        loop {
            let notified = self.started.notified();
            if let Some(outcomes) = self.outcomes() {
                return outcomes;
            }
            notified.await;
        }
    }
}

/// The lifecycle of this core (made by [`start`]).
pub fn lifecycle(context: &Context) -> Arc<Lifecycle> {
    context.shared(|context| {
        let host_retry = context.local_server_child.is_none().then(|| {
            host_retry::HostStartRetry::new(Arc::new(host_retry::AppHostLaunch::new(context.services.clone())))
        });
        Lifecycle { host_retry, outcomes: Mutex::new(None), started: tokio::sync::Notify::new() }
    })
}

/// A marker: [`start`] ran for this core.
struct StartedOnce;

/// Starts the app's services in Electron's order and adds their stops to the core's teardown. Once per core (a second
/// call does nothing). Must be called inside a tokio runtime, after the channel groups are registered.
pub fn start(context: &Context) {
    let mut first = false;
    context.shared(|_| {
        first = true;
        StartedOnce
    });
    if !first {
        return;
    }
    let lifecycle = lifecycle(context);
    let child = context.local_server_child.is_some();

    // The stops, by `TEARDOWN_ORDER` (the quit runs them in number order).
    let alerts = crate::channels::host_admin::host_admin(context);
    context.on_shutdown(teardown_order::MACHINE_ALERTS, "the machine alert check", move || async move {
        alerts.machine_alerts().close();
    });
    if let Some(retry) = lifecycle.host_retry.clone() {
        context.on_shutdown(teardown_order::LAUNCH_PUBLISH_RETRY, "the launch publish retry", move || async move {
            retry.stop().await;
        });
    }
    if !child {
        let servers = local_servers::local_servers(context);
        context.on_shutdown(teardown_order::LOCAL_SERVERS, "the servers on this computer", move || async move {
            if let Err(error) = servers.stop().await {
                tracing::warn!(%error, "The servers on this computer did not stop cleanly.");
            }
        });
    }

    // `agentInitialization.start()` at the launch (`index.ts`), not at the first renderer call: the providers are
    // checked (Hermes `not-installed`, ...) before anything reads the agent status.
    crate::channels::agent::host(context).start_once();

    let steps = start_steps(context, &lifecycle);
    let done = Arc::clone(&lifecycle);
    tokio::spawn(async move {
        let outcomes = run_steps(steps).await;
        *done.outcomes.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcomes);
        done.started.notify_waiters();
    });
}

/// The start list, in the order of `application-services.ts` (the messaging loop starts in its group, before these).
fn start_steps(context: &Context, lifecycle: &Arc<Lifecycle>) -> Vec<Step> {
    let child = context.local_server_child.is_some();
    let alerts = crate::channels::host_admin::host_admin(context);
    let servers = local_servers::local_servers(context);
    let retry = lifecycle.host_retry.clone();
    vec![
        // `new MachineAlertMonitor(...)`: built with the host admin group; `start()` only when the machine use shows.
        Step::new("the machine alert check", MACHINE_RESOURCES_SHOWN, move || async move {
            alerts.machine_alerts().start(Arc::new(NoMachineMetrics));
            Ok(())
        }),
        // `localServers.load()`, then (after `remoteServers.initialize()`) `initialize()` and `accountChanged()`.
        Step::new("the servers on this computer", !child, move || async move {
            servers.load().await?;
            servers.initialize().await?;
            servers.account_changed().await
        }),
        // The routine timer (`workflows:scheduler.start`). In Electron `routineTimer.arm()` is the last step of the
        // agent service's `initialize` (after `skipMissed` and `resumePendingRuns`), so the timer waits for that start,
        // in the background (the steps after this one do not wait for the providers). A failed start is tried again.
        Step::new("the routine scheduler", ROUTINE_SCHEDULER_CONSUMER, {
            let context = context.clone();
            move || async move {
                tokio::spawn(start_routine_scheduler(context));
                Ok(())
            }
        }),
        // `launchPublishRetry.start()` (not in a local server child or the server mode).
        Step::new("the launch publish retry", retry.is_some(), move || async move {
            if let Some(retry) = retry {
                retry.start();
            }
            Ok(())
        }),
    ]
}

/// How often the routine scheduler waits for the agent service to start, and how long between two tries.
const ROUTINE_START_TRIES: u32 = 20;
const ROUTINE_START_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

/// Starts the routine timer once the agent service has started (it settled the overdue routines then).
async fn start_routine_scheduler(context: Context) {
    for attempt in 1..=ROUTINE_START_TRIES {
        let started = match context.services.agents().initialize_agent().await {
            Ok(()) => crate::routine_consumer::start(&context).map(|_| ()),
            Err(failure) => Err(failure.message),
        };
        match started {
            Ok(()) => return,
            Err(error) => tracing::warn!(attempt, %error, "The routine scheduler did not start."),
        }
        tokio::time::sleep(ROUTINE_START_RETRY).await;
    }
}

/// The machine readings of the alert check, until the shell gives the core its sampler (`MachineMetricsSampler`). Only
/// used when [`MACHINE_RESOURCES_SHOWN`] is on.
struct NoMachineMetrics;

#[async_trait::async_trait]
impl codebot_host_admin::machine_alerts::MachineMetrics for NoMachineMetrics {
    async fn read(&self) -> codebot_host_admin::fail::Outcome<serde_json::Value> {
        Err(codebot_host_admin::fail::Failure::text("The machine readings are not available."))
    }
}

#[cfg(test)]
mod tests;
