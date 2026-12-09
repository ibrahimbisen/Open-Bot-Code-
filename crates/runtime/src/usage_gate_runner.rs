//! The usage-limit gate as a tokio service: `UsageLimitGate` (the recorded state machine of `usage_limit_gate.rs`) on an
//! injected [`Clock`], with the hook calls of `usage-limit-gate.ts` applied to a [`UsageGateHost`], the usage reads run as
//! tasks of the runner, and one pump task ([`UsageGateRunner::run`]) that sleeps until the next timer of the gate.
//!
//! The state machine already decides everything; this layer only moves time and I/O:
//! - Every call locks the gate, sets the clock (`set_now`) and the agent list (`store.list()` is read at each use in TS),
//!   runs the method, unlocks, then applies the returned hook calls in order. A hook may call the runner again.
//! - `held` and `released` are synchronous notifications here (TS awaited an Effect; the recording assumes they finish at once).
//!   A host that needs async work spawns it itself.
//! - `Effect::ReadUsage` calls `UsageGateHost::read_usage` at once (so the call order is the recorded one) and awaits the
//!   returned future in a task of the runner; the answer goes back with `read_done`. A failed read counts as `null`.
//!   The 10 s read timeout of the return hold is a timer inside the gate.
//! - Host reads that happen while the gate is locked (`agents`) must be quick and must not call the runner.
//!
//! Also here: [`UsageReadService`], the tokio form of `usage-read-gate.ts` (`Semaphore(1)` around a read, the
//! `ReadGate` state machine decides whether to read).
use crate::provider_request::BoxFuture;
use crate::read_gate::{ReadGate, Ticket};
use crate::service_clock::{Clock, PumpOwner, run_pump};
use crate::usage_limit_gate::{Agent, Effect, LimitKey, UsageLimitGate};
use serde_json::Value;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// What the gate needs from the app (`UsageLimitGateOptions`: the store and `UsageLimitHooks`).
pub trait UsageGateHost: Send + Sync {
    /// `store.list()`.
    fn agents(&self) -> Vec<Agent>;
    /// `hooks.emit({ type: "usage-limit-reached", agentId, provider, resetsAt, agentCount })`.
    fn emit_usage_limit_reached(
        &self,
        agent_id: &str,
        provider: &str,
        resets_at: Option<f64>,
        agent_count: usize,
    );
    /// `hooks.emitRuntimeSnapshot()`.
    fn emit_runtime_snapshot(&self);
    /// `hooks.scheduleDrain(agentId)`.
    fn schedule_drain(&self, agent_id: &str);
    /// `hooks.held(agentIds)`.
    fn held(&self, agent_ids: &[String]);
    /// `hooks.released(limit)`.
    fn released(&self, limit: &LimitKey);
    /// `hooks.readUsage(provider, model, accountId)`. The call itself is made at once; the future is awaited in a task.
    /// `Ok(None)` is a read that answered null; `Err` is a failed read (also counted as null).
    fn read_usage(
        &self,
        read_id: u64,
        limit: &LimitKey,
    ) -> BoxFuture<'static, Result<Option<Value>, String>>;
}

struct Shared {
    host: Arc<dyn UsageGateHost>,
    clock: Arc<dyn Clock>,
    gate: Mutex<UsageLimitGate>,
    wake: Notify,
    tasks: Mutex<JoinSet<()>>,
    handle: tokio::runtime::Handle,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, UsageLimitGate> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lock the gate, bring it to the current time, run `change`, unlock, apply the hook calls in order. Timers that came due
    /// since the last call fire first, one at a time with the clock at their due time, like the timer phase before an event
    /// in the JS loop.
    fn with<R>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut UsageLimitGate) -> (R, Vec<Effect>),
    ) -> R {
        let (result, effects) = {
            let mut gate = self.lock();
            gate.set_agents(self.host.agents());
            let mut effects = gate.advance_to(self.clock.now_ms());
            let (result, more) = change(&mut gate);
            effects.extend(more);
            (result, effects)
        };
        self.apply(effects);
        self.wake.notify_one();
        result
    }

    fn apply(self: &Arc<Self>, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::EmitRuntimeSnapshot => self.host.emit_runtime_snapshot(),
                Effect::ScheduleDrain(agent_id) => self.host.schedule_drain(&agent_id),
                Effect::Held(ids) => self.host.held(&ids),
                Effect::Released(limit) => self.host.released(&limit),
                Effect::UsageLimitReached {
                    agent_id,
                    provider,
                    resets_at,
                    agent_count,
                } => {
                    self.host.emit_usage_limit_reached(
                        &agent_id,
                        &provider,
                        resets_at,
                        agent_count,
                    );
                }
                Effect::ReadUsage { id, limit } => {
                    let read = self.host.read_usage(id, &limit);
                    let shared = self.clone();
                    self.spawn(async move {
                        let usage = read.await.ok().flatten();
                        shared.with(|gate| ((), gate.read_done(id, usage.as_ref())));
                    });
                }
            }
        }
    }

    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        while tasks.try_join_next().is_some() {}
        tasks.spawn_on(future, &self.handle);
    }

    /// Fire every timer that is due now, in order.
    fn fire_due(self: &Arc<Self>) {
        self.with(|_| ((), Vec::new()));
    }
}

struct PumpHandle(Arc<Shared>);

impl PumpOwner for PumpHandle {
    fn next_due(&self) -> Option<f64> {
        self.0.lock().next_due()
    }

    fn fire_due(&self) {
        self.0.fire_due();
    }

    fn clock(&self) -> &dyn Clock {
        &*self.0.clock
    }

    fn wake(&self) -> &Notify {
        &self.0.wake
    }
}

/// The usage-limit gate service. Cheap to clone; all clones share one gate.
#[derive(Clone)]
pub struct UsageGateRunner(Arc<Shared>);

impl UsageGateRunner {
    /// Create the runner. Call it inside a tokio runtime (it keeps the runtime handle for its read tasks).
    pub fn new(host: Arc<dyn UsageGateHost>, clock: Arc<dyn Clock>) -> Self {
        UsageGateRunner(Arc::new(Shared {
            host,
            clock,
            gate: Mutex::new(UsageLimitGate::new()),
            wake: Notify::new(),
            tasks: Mutex::new(JoinSet::new()),
            handle: tokio::runtime::Handle::current(),
        }))
    }

    /// The service body for `Supervisor::spawn_service`: the timer pump. On `cancel` the pending reads are aborted.
    pub async fn run(&self, cancel: CancellationToken) {
        run_pump(Arc::new(PumpHandle(self.0.clone())), cancel).await;
        self.shutdown();
    }

    /// Abort the usage reads in flight (their answers would count for nothing).
    pub fn shutdown(&self) {
        let mut tasks =
            std::mem::take(&mut *self.0.tasks.lock().unwrap_or_else(|e| e.into_inner()));
        tasks.abort_all();
    }

    /// Fire the timers that are due now (the pump does this; tests with a manual clock call it after setting the time).
    pub fn fire_due(&self) {
        self.0.fire_due();
    }

    /// Due time of the next timer of the gate.
    pub fn next_due(&self) -> Option<f64> {
        self.0.lock().next_due()
    }

    /// Read the gate (with the clock and the agent list refreshed). For the plain questions: `mayDrain`, `isLimited`, ...
    pub fn inspect<R>(&self, read: impl FnOnce(&UsageLimitGate) -> R) -> R {
        self.0.fire_due();
        let gate = self.0.lock();
        read(&gate)
    }

    pub fn may_drain(&self, agent_id: &str) -> bool {
        self.inspect(|g| g.may_drain(agent_id))
    }

    pub fn passes_over(&self, agent_id: &str) -> bool {
        self.inspect(|g| g.passes_over(agent_id))
    }

    pub fn may_try(&self, agent_id: &str) -> bool {
        self.inspect(|g| g.may_try(agent_id))
    }

    pub fn is_limited(&self, limit: &LimitKey) -> bool {
        self.inspect(|g| g.is_limited(limit))
    }

    pub fn is_failed(&self, limit: &LimitKey) -> bool {
        self.inspect(|g| g.is_failed(limit))
    }

    pub fn backup_wait_end(&self, backups: &[LimitKey]) -> Option<f64> {
        self.inspect(|g| g.backup_wait_end(backups))
    }

    /// `failed(agentId, model, resetDelayMs, spent, refused, notOffered)`.
    pub fn failed(
        &self,
        agent_id: &str,
        model: Option<&str>,
        reset_delay_ms: Option<f64>,
        spent: bool,
        refused: bool,
        not_offered: bool,
    ) {
        self.0.with(|g| {
            (
                (),
                g.failed(agent_id, model, reset_delay_ms, spent, refused, not_offered),
            )
        });
    }

    pub fn not_offered(&self, agent_id: &str, model: Option<&str>) {
        self.0.with(|g| ((), g.not_offered(agent_id, model)));
    }

    /// `reached(agentId, resetsAt, model)`.
    pub fn reached(&self, agent_id: &str, resets_at: Option<f64>, model: Option<&str>) {
        self.0.with(|g| ((), g.reached(agent_id, resets_at, model)));
    }

    pub fn completed(&self, agent_id: &str, model: Option<&str>) {
        self.0.with(|g| ((), g.completed(agent_id, model)));
    }

    pub fn account_reset(&self, provider: &str, account_id: Option<&str>) {
        self.0.with(|g| ((), g.account_reset(provider, account_id)));
    }

    pub fn credential_changed(&self, provider: &str, account_id: Option<&str>) {
        self.0
            .with(|g| ((), g.credential_changed(provider, account_id)));
    }

    pub fn retry(&self, agent_id: &str) {
        self.0.with(|g| {
            g.retry(agent_id);
            ((), Vec::new())
        });
    }

    pub fn chosen(&self, agent_id: &str, limit: &LimitKey) {
        self.0.with(|g| {
            g.chosen(agent_id, limit);
            ((), Vec::new())
        });
    }

    pub fn try_started(&self, agent_id: &str) {
        self.0.with(|g| {
            g.try_started(agent_id);
            ((), Vec::new())
        });
    }

    /// `returnConfirmed(limit)`.
    pub fn return_confirmed(&self, limit: &LimitKey) -> bool {
        self.0.with(|g| g.return_confirmed(limit))
    }

    /// `dispose`: clear the gate and abort the reads in flight.
    pub fn dispose(&self) {
        self.0.with(|g| ((), g.dispose()));
        self.shutdown();
    }
}

/// `UsageReadGate` as a tokio service: one usage read at a time, spaced by the gate's read interval and failure backoff.
pub struct UsageReadService {
    gate: Mutex<ReadGate>,
    lock: tokio::sync::Mutex<()>,
    clock: Arc<dyn Clock>,
}

impl UsageReadService {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            gate: Mutex::new(ReadGate::new()),
            lock: tokio::sync::Mutex::new(()),
            clock,
        }
    }

    fn gate(&self) -> MutexGuard<'_, ReadGate> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `run({ read, kept, stale })`: reads once the interval is over (or `stale` says so); otherwise answers `kept()`. Reads
    /// never overlap: the next caller waits for the permit, then asks the gate again. If `reset` ran while a read was in
    /// flight its outcome does not count.
    pub async fn run<A, E, Fut>(
        &self,
        read: impl FnOnce() -> Fut,
        kept: impl FnOnce() -> A,
        stale: impl FnOnce(f64) -> bool,
    ) -> Result<A, E>
    where
        Fut: Future<Output = Result<A, E>>,
    {
        let _permit = self.lock.lock().await;
        let ticket: Option<Ticket> = self.gate().start_run(self.clock.now_ms(), stale);
        let Some(ticket) = ticket else {
            return Ok(kept());
        };
        match read().await {
            Ok(value) => {
                self.gate().run_succeeded(ticket, self.clock.now_ms());
                Ok(value)
            }
            Err(error) => {
                self.gate().failed(ticket, self.clock.now_ms());
                Err(error)
            }
        }
    }

    /// `unlessWaiting({ read, waiting })`: no permit; while a failure is waited out the answer is `waiting()`.
    pub async fn unless_waiting<A, E, Fut>(
        &self,
        read: impl FnOnce() -> Fut,
        waiting: impl FnOnce() -> A,
    ) -> Result<A, E>
    where
        Fut: Future<Output = Result<A, E>>,
    {
        let ticket = self.gate().start_unless_waiting(self.clock.now_ms());
        let Some(ticket) = ticket else {
            return Ok(waiting());
        };
        match read().await {
            Ok(value) => {
                self.gate().unless_waiting_succeeded(ticket);
                Ok(value)
            }
            Err(error) => {
                self.gate().failed(ticket, self.clock.now_ms());
                Err(error)
            }
        }
    }

    /// `succeeded(startedAt)`: a read made elsewhere worked.
    pub fn succeeded(&self, started_at: Option<f64>) {
        let now = self.clock.now_ms();
        self.gate().succeeded(started_at.unwrap_or(now), now);
    }

    pub fn reset(&self) {
        self.gate().reset();
    }
}
