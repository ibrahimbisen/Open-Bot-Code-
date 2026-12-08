//! `UsageReadGate` of `usage-read-gate.ts` as a state machine with an injected clock (milliseconds).
//!
//! The TS class wraps an Effect that reads usage: it decides whether a read is due, then records the outcome. Here the
//! async layer does the same in two steps: `start_run` / `start_unless_waiting` say whether to read (and give a ticket),
//! and `succeeded_run` / `failed` / `unless_waiting_succeeded` record the outcome. The ticket carries the generation, so
//! a `reset` during the read makes the outcome count for nothing, like in TS. The one-read-at-a-time lock of `run` is the
//! async layer's job (a `tokio::sync::Mutex` around the pair of calls).
const USAGE_READ_INTERVAL_MS: f64 = 4.0 * 60_000.0;
const USAGE_RETRY_MS: f64 = 5.0 * 60_000.0;
const USAGE_RETRY_MAX_MS: f64 = 60.0 * 60_000.0;

#[derive(Debug, Default)]
pub struct ReadGate {
    next_read_at: f64,
    read_at: f64,
    failures: u32,
    generation: u64,
}

/// Returned when a read starts. Give it back with the outcome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ticket {
    generation: u64,
    started_at: f64,
}

impl ReadGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// `readAt`: when the last good read started (the argument of the `stale` callback).
    pub fn read_at(&self) -> f64 {
        self.read_at
    }

    /// `run`: `None` = use the kept value. `stale` is only asked when no failure is pending and the interval is not over.
    pub fn start_run(&self, now: f64, stale: impl FnOnce(f64) -> bool) -> Option<Ticket> {
        let due = now >= self.next_read_at || (self.failures == 0 && stale(self.read_at));
        due.then_some(Ticket { generation: self.generation, started_at: now })
    }

    /// `run`: the read worked.
    pub fn run_succeeded(&mut self, ticket: Ticket, now: f64) {
        if ticket.generation == self.generation {
            self.succeeded(ticket.started_at, now);
        }
    }

    /// `unlessWaiting`: `None` = a failure is still being waited out, use the waiting value.
    pub fn start_unless_waiting(&self, now: f64) -> Option<Ticket> {
        if self.failures > 0 && now < self.next_read_at {
            return None;
        }
        Some(Ticket { generation: self.generation, started_at: now })
    }

    /// `unlessWaiting`: the read worked (does not move the next read time).
    pub fn unless_waiting_succeeded(&mut self, ticket: Ticket) {
        if ticket.generation == self.generation {
            self.failures = 0;
        }
    }

    /// The read failed (both `run` and `unlessWaiting`).
    pub fn failed(&mut self, ticket: Ticket, now: f64) {
        if ticket.generation != self.generation {
            return;
        }
        self.failures += 1;
        self.next_read_at = now + (USAGE_RETRY_MS * 2f64.powi(self.failures as i32 - 1)).min(USAGE_RETRY_MAX_MS);
    }

    /// `succeeded(startedAt = Date.now())`.
    pub fn succeeded(&mut self, started_at: f64, now: f64) {
        self.failures = 0;
        self.read_at = started_at;
        self.next_read_at = now + USAGE_READ_INTERVAL_MS;
    }

    pub fn reset(&mut self) {
        self.generation += 1;
        self.failures = 0;
        self.read_at = 0.0;
        self.next_read_at = 0.0;
    }
}
