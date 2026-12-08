//! Port of the pure budget logic of `src/backend/agent/context-compaction.ts` (threshold 0.65).
//!
//! Only the decisions live here: when to compact, when to stop trying, the state of one compaction (reserve, claim, finish),
//! and the display flags that change those decisions. Timers (deadline, grace, usage-change delay), provider requests, the
//! cache-expiry timer and the logger are the job of the async layer later. Errors the TS code emits are returned as codes
//! through `take_errors` so the caller can attach the translated text.

use std::collections::{HashMap, HashSet};

pub const CONTEXT_COMPACTION_THRESHOLD: f64 = 0.65;
const INEFFECTIVE_COMPACTION_SHARE: f64 = CONTEXT_COMPACTION_THRESHOLD - 0.1;
const INEFFECTIVE_COMPACTION_LIMIT: u32 = 2;
const FAILED_COMPACTION_LIMIT: u32 = 2;
const REPEATED_COMPACTION_LIMIT: u32 = 2;
const RETRY_COMPACTION_SHARE: f64 = 0.5;
const CHARACTERS_PER_TOKEN: f64 = 4.0;
pub const CONTEXT_COMPACTION_TIMEOUT_MS: u64 = 120_000;
pub const CONTEXT_COMPACTION_RUN_FACTOR: u64 = 10;
pub const CONTEXT_COMPACTION_RETRY_FACTOR: u64 = 5;
pub const USAGE_CHANGE_DELAY_MS: u64 = 250;

fn minimum_growth(context_window: f64) -> f64 {
    1024f64.max((context_window * 0.05).floor())
}

/// `AgentClient["contextCompaction"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionMode {
    Events,
    Request,
    Handoff,
    Native,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientCaps {
    pub mode: CompactionMode,
    pub compacts_on_demand: bool,
}

pub fn compacts_on_request(mode: CompactionMode) -> bool {
    matches!(mode, CompactionMode::Events | CompactionMode::Request | CompactionMode::Handoff)
}

pub fn compacts_in_session(client: ClientCaps) -> bool {
    matches!(client.mode, CompactionMode::Events | CompactionMode::Request)
        || (client.mode == CompactionMode::Native && client.compacts_on_demand)
}

fn compacts_when_asked(client: ClientCaps, has_reason: bool) -> bool {
    compacts_on_request(client.mode) || (has_reason && client.compacts_on_demand)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Requested,
    Running,
    Stopping,
}

#[derive(Debug, Clone)]
pub struct ThreadBudget {
    pub used_tokens: f64,
    pub context_window: f64,
    pub pending: bool,
    pub phase: Phase,
    pub compaction_turn_id: Option<String>,
    pub last_compacted_tokens: Option<f64>,
    pub ineffective_compactions: u32,
    pub failed_compactions: u32,
    pub awaiting_usage: bool,
    pub compaction_result_tokens: Option<f64>,
    pub repeated_compactions: u32,
    /// Identity of this budget object (the TS code compares object identity after an `await`).
    pub generation: u64,
}

impl ThreadBudget {
    fn new(used_tokens: f64, context_window: f64) -> Self {
        ThreadBudget {
            used_tokens,
            context_window,
            pending: false,
            phase: Phase::Idle,
            compaction_turn_id: None,
            last_compacted_tokens: None,
            ineffective_compactions: 0,
            failed_compactions: 0,
            awaiting_usage: false,
            compaction_result_tokens: None,
            repeated_compactions: 0,
            generation: 0,
        }
    }

    fn unknown() -> Self {
        Self::new(0.0, 1.0)
    }

    fn stopped(&self) -> bool {
        self.ineffective_compactions >= INEFFECTIVE_COMPACTION_LIMIT || self.failed_compactions >= FAILED_COMPACTION_LIMIT
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageDisplay {
    pub used_tokens: f64,
    pub window_tokens: f64,
    pub native_managed: bool,
    pub auto_compact_at: Option<f64>,
    pub estimated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone)]
pub struct CompactionDisplay {
    pub status: CompactionStatus,
    pub before_tokens: Option<f64>,
    pub after_tokens: Option<f64>,
}

#[derive(Debug, Clone, Default)]
struct Display {
    usage: Option<UsageDisplay>,
    compaction: Option<CompactionDisplay>,
}

#[derive(Debug, Clone)]
struct Hold {
    agent_id: String,
    turn_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenComparison {
    Context,
    None,
}

/// What the deadline handler must do (the timer itself is the caller's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeadlineAction {
    /// The compaction turn runs: interrupt it, give it a grace period, then `abandon`.
    Stop { turn_id: String },
    Abandon,
}

#[derive(Default)]
pub struct ContextBudget {
    budgets: HashMap<String, ThreadBudget>,
    compacting: HashMap<String, Hold>,
    reasons: HashSet<String>,
    display: HashMap<String, Display>,
    awaiting_post_compaction: HashSet<String>,
    usage_while_compacting: HashMap<String, UsageDisplay>,
    estimating: HashSet<String>,
    retried_threads: HashSet<String>,
    errors: Vec<String>,
    generations: u64,
}

impl ContextBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Error codes emitted since the last call (`context_compaction_ineffective`, `..._stopped`, `..._failed`, `..._timeout`).
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    pub fn budget(&self, thread_id: &str) -> Option<&ThreadBudget> {
        self.budgets.get(thread_id)
    }

    pub fn requested(&self, thread_id: &str) -> bool {
        self.compacting.contains_key(thread_id)
    }

    pub fn observe_usage(&mut self, thread_id: &str, usage: UsageDisplay) {
        let valid = |v: f64| v.is_finite();
        if !valid(usage.used_tokens) || usage.used_tokens < 0.0 || !valid(usage.window_tokens) || usage.window_tokens <= 0.0 {
            return;
        }
        let mut display = self.display.remove(thread_id).unwrap_or_default();
        let used = usage.used_tokens;
        display.usage = Some(usage.clone());
        if display.compaction.as_ref().is_some_and(|c| c.status == CompactionStatus::Running) {
            self.usage_while_compacting.insert(thread_id.to_string(), usage);
        }
        let after = display.compaction.as_ref().is_some_and(|c| c.status == CompactionStatus::Completed)
            && self.awaiting_post_compaction.remove(thread_id);
        if after && let Some(c) = display.compaction.as_mut() {
            c.after_tokens = Some(used);
        }
        self.display.insert(thread_id.to_string(), display);
    }

    pub fn observe_compaction(&mut self, thread_id: &str, status: CompactionStatus, comparison: TokenComparison) {
        let mut display = self.display.get(thread_id).cloned().unwrap_or_default();
        if status == CompactionStatus::Running && display.compaction.as_ref().is_some_and(|c| c.status == CompactionStatus::Running) {
            return;
        }
        if status != CompactionStatus::Completed {
            self.usage_while_compacting.remove(thread_id);
        }
        let previous = if status == CompactionStatus::Running {
            display.compaction.clone().filter(|c| c.status == CompactionStatus::Running)
        } else {
            display.compaction.clone()
        };
        let before = match &previous {
            Some(p) => p.before_tokens,
            None => display.usage.as_ref().map(|u| u.used_tokens),
        };
        let mut compaction = CompactionDisplay {
            status,
            before_tokens: previous.as_ref().and_then(|p| p.before_tokens),
            after_tokens: previous.as_ref().and_then(|p| p.after_tokens),
        };
        if comparison == TokenComparison::None {
            compaction.before_tokens = None;
            compaction.after_tokens = None;
        } else if before.is_some() {
            compaction.before_tokens = before;
        }
        self.awaiting_post_compaction.remove(thread_id);
        if comparison == TokenComparison::Context && status == CompactionStatus::Running {
            self.estimating.insert(thread_id.to_string());
        } else {
            self.estimating.remove(thread_id);
        }
        if comparison == TokenComparison::Context && status == CompactionStatus::Completed && compaction.after_tokens.is_none() {
            self.awaiting_post_compaction.insert(thread_id.to_string());
        }
        display.compaction = Some(compaction);
        self.display.insert(thread_id.to_string(), display);
    }

    pub fn display_compaction(&self, thread_id: &str) -> Option<&CompactionDisplay> {
        self.display.get(thread_id).and_then(|d| d.compaction.as_ref())
    }

    pub fn abandon_compaction(&mut self, thread_id: &str) {
        if self.display_compaction(thread_id).is_some_and(|c| c.status == CompactionStatus::Running) {
            self.observe_compaction(thread_id, CompactionStatus::Failed, TokenComparison::Context);
        }
    }

    pub fn begin_turn(&mut self, thread_id: &str) {
        self.awaiting_post_compaction.remove(thread_id);
    }

    /// `usedTokens` / `contextWindow` come from `finiteNumberOrNull` of the provider payload (`None` when missing or not finite).
    pub fn update_budget(&mut self, thread_id: &str, used: Option<f64>, window: Option<f64>) {
        let (Some(used_tokens), Some(context_window)) = (used, window) else { return };
        if used_tokens < 0.0 || context_window <= 0.0 {
            return;
        }
        if self.estimating.contains(thread_id) {
            return;
        }
        let after_post = self.awaiting_post_compaction.contains(thread_id);
        let next = self.generations + 1;
        let budget = self.budgets.entry(thread_id.to_string()).or_insert_with(|| ThreadBudget::new(used_tokens, context_window));
        if budget.generation == 0 {
            budget.generation = next;
            self.generations = next;
        }
        budget.used_tokens = used_tokens;
        budget.context_window = context_window;
        let after_compaction = budget.awaiting_usage || after_post;
        budget.awaiting_usage = false;
        let mut errors = Vec::new();
        if after_compaction {
            budget.compaction_result_tokens = Some(used_tokens);
            Self::check_compaction(budget, &mut errors);
        }
        let share = used_tokens / context_window;
        if share < CONTEXT_COMPACTION_THRESHOLD {
            budget.pending = false;
            budget.last_compacted_tokens = None;
            budget.failed_compactions = 0;
            if share < INEFFECTIVE_COMPACTION_SHARE {
                budget.ineffective_compactions = 0;
            }
        } else if budget.phase != Phase::Idle {
        } else if budget.stopped() {
            budget.pending = false;
        } else if budget.last_compacted_tokens.is_some_and(|last| used_tokens < last + minimum_growth(context_window)) {
        } else {
            budget.pending = true;
        }
        self.errors.extend(errors);
    }

    fn check_compaction(budget: &mut ThreadBudget, errors: &mut Vec<String>) {
        let share = budget.used_tokens / budget.context_window;
        if share < INEFFECTIVE_COMPACTION_SHARE {
            budget.ineffective_compactions = 0;
            return;
        }
        budget.ineffective_compactions += 1;
        if budget.ineffective_compactions == INEFFECTIVE_COMPACTION_LIMIT {
            errors.push("context_compaction_ineffective".to_string());
        }
    }

    pub fn percent_used(&self, thread_id: &str) -> Option<i64> {
        self.budgets
            .get(thread_id)
            .filter(|b| b.context_window > 1.0)
            .map(|b| js_round(b.used_tokens / b.context_window * 100.0))
    }

    /// `usedPercent` of the TS class.
    pub fn used_percent(&self, thread_id: &str) -> Option<i64> {
        self.percent_used(thread_id)
    }

    pub fn retrying(&mut self, thread_id: &str) -> bool {
        let Some(budget) = self.budgets.get_mut(thread_id) else { return false };
        if budget.context_window <= 1.0
            || budget.used_tokens / budget.context_window < RETRY_COMPACTION_SHARE
            || budget.stopped()
            || budget.awaiting_usage
        {
            return false;
        }
        if budget.phase == Phase::Idle {
            budget.pending = true;
        }
        true
    }

    pub fn expect_input(&mut self, thread_id: &str, characters: f64) {
        let Some(budget) = self.budgets.get_mut(thread_id) else { return };
        if budget.pending
            || budget.phase != Phase::Idle
            || budget.context_window <= 1.0
            || budget.stopped()
            || budget.last_compacted_tokens.is_some_and(|last| budget.used_tokens <= last)
        {
            return;
        }
        let estimated = budget.used_tokens + (characters / CHARACTERS_PER_TOKEN).ceil();
        if estimated / budget.context_window < CONTEXT_COMPACTION_THRESHOLD {
            return;
        }
        budget.pending = true;
    }

    pub fn repeats_compaction(&mut self, thread_id: &str) -> bool {
        let Some(budget) = self.budgets.get_mut(thread_id) else { return false };
        let Some(result) = budget.compaction_result_tokens else { return false };
        if budget.context_window <= 1.0 {
            return false;
        }
        let grown = budget.used_tokens - result >= minimum_growth(budget.context_window);
        budget.compaction_result_tokens = None;
        budget.repeated_compactions = if grown { 0 } else { budget.repeated_compactions + 1 };
        budget.repeated_compactions >= REPEATED_COMPACTION_LIMIT
    }

    pub fn context_input_characters(&self, thread_id: &str) -> f64 {
        match self.budgets.get(thread_id) {
            Some(b) if b.context_window > 1.0 => 120_000f64.min((b.context_window * 2.0).floor()),
            _ => 120_000.0,
        }
    }

    pub fn count_failure(&mut self, thread_id: &str) {
        let Some(budget) = self.budgets.get_mut(thread_id) else { return };
        budget.failed_compactions += 1;
        if budget.failed_compactions == FAILED_COMPACTION_LIMIT {
            self.errors.push("context_compaction_stopped".to_string());
        }
    }

    /// `client`: the agent's provider client, `None` when the agent or client is unknown. `rotates_session`: `rotatesSession(agentId, threadId)`.
    #[allow(clippy::too_many_arguments)]
    pub fn reserve(
        &mut self,
        agent_id: &str,
        thread_id: &str,
        manual: bool,
        turn_id: Option<&str>,
        has_reason: bool,
        client: Option<ClientCaps>,
        rotates_session: bool,
    ) -> bool {
        let Some(client) = client else { return false };
        if !compacts_when_asked(client, has_reason) {
            return false;
        }
        if client.mode == CompactionMode::Handoff && !rotates_session {
            return false;
        }
        // TS: `budget = get ?? (manual ? unknownBudget() : undefined)`; needs `budget?.pending || (manual && budget)`.
        let (pending, phase_idle) = match self.budgets.get(thread_id) {
            Some(b) => (b.pending, b.phase == Phase::Idle),
            None if manual => (false, true),
            None => return false,
        };
        if !(pending || manual) || !phase_idle || self.compacting.contains_key(thread_id) {
            return false;
        }
        let next = self.generations + 1;
        let budget = self.budgets.entry(thread_id.to_string()).or_insert_with(ThreadBudget::unknown);
        if budget.generation == 0 {
            budget.generation = next;
            self.generations = next;
        }
        budget.phase = Phase::Requested;
        self.compacting.insert(thread_id.to_string(), Hold { agent_id: agent_id.to_string(), turn_id: turn_id.map(str::to_string) });
        if has_reason {
            self.reasons.insert(thread_id.to_string());
        }
        self.observe_compaction(thread_id, CompactionStatus::Running, TokenComparison::Context);
        true
    }

    pub fn drop_reservation(&mut self, agent_id: &str, thread_id: &str, turn_id: &str) {
        let matches = self.compacting.get(thread_id).is_some_and(|c| c.turn_id.as_deref() == Some(turn_id) && c.agent_id == agent_id);
        if matches {
            self.abandon(agent_id, thread_id);
        }
    }

    pub fn claim_turn(&mut self, agent_id: &str, thread_id: &str, turn_id: &str) -> bool {
        let phase_ok = self.budgets.get(thread_id).is_some_and(|b| b.phase == Phase::Requested);
        if !phase_ok || self.compacting.get(thread_id).map(|c| c.agent_id.as_str()) != Some(agent_id) {
            return false;
        }
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            budget.phase = Phase::Running;
            budget.compaction_turn_id = Some(turn_id.to_string());
        }
        true
    }

    pub fn is_compaction_turn(&self, thread_id: &str, turn_id: &str) -> bool {
        self.budgets.get(thread_id).and_then(|b| b.compaction_turn_id.as_deref()) == Some(turn_id)
    }

    pub fn mark_compacted(&mut self, thread_id: &str) {
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            budget.pending = false;
            budget.last_compacted_tokens = Some(budget.used_tokens);
            budget.awaiting_usage = true;
        }
    }

    /// `finish`. The caller schedules the drain afterwards.
    pub fn finish(&mut self, agent_id: &str, thread_id: &str, completed: bool) {
        let mut failed_turn = false;
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            if completed {
                budget.failed_compactions = 0;
            } else {
                budget.last_compacted_tokens = Some(budget.used_tokens);
                failed_turn = budget.phase != Phase::Stopping;
            }
        }
        if failed_turn {
            self.errors.push("context_compaction_failed".to_string());
            self.count_failure(thread_id);
        }
        let status = if completed { CompactionStatus::Completed } else { CompactionStatus::Failed };
        self.observe_compaction(thread_id, status, TokenComparison::Context);
        self.release(agent_id, thread_id);
    }

    /// The deadline fired: record the timeout and say how to stop. The caller arms the timer and runs the action.
    pub fn deadline_expired(&mut self, agent_id: &str, thread_id: &str) -> DeadlineAction {
        self.errors.push("context_compaction_timeout".to_string());
        self.count_failure(thread_id);
        let mut action = DeadlineAction::Abandon;
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            budget.last_compacted_tokens = Some(budget.used_tokens);
            if budget.phase == Phase::Running
                && let Some(turn) = budget.compaction_turn_id.clone()
            {
                action = DeadlineAction::Stop { turn_id: turn };
            }
        }
        if matches!(action, DeadlineAction::Stop { .. }) {
            if let Some(budget) = self.budgets.get_mut(thread_id) {
                budget.phase = Phase::Stopping;
            }
        } else {
            let _ = agent_id;
        }
        action
    }

    /// `#abandon`.
    pub fn abandon(&mut self, agent_id: &str, thread_id: &str) {
        self.observe_compaction(thread_id, CompactionStatus::Failed, TokenComparison::Context);
        self.release(agent_id, thread_id);
    }

    /// Replay the usage seen while a request-mode compaction ran (`#replayUsageWhileCompacting`).
    pub fn replay_usage_while_compacting(&mut self, thread_id: &str) {
        if let Some(usage) = self.usage_while_compacting.remove(thread_id) {
            self.observe_usage(thread_id, usage);
        }
    }

    pub fn release(&mut self, agent_id: &str, thread_id: &str) {
        self.retried_threads.remove(thread_id);
        self.reasons.remove(thread_id);
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            budget.pending = false;
            budget.phase = Phase::Idle;
            budget.compaction_turn_id = None;
        }
        if self.compacting.get(thread_id).is_some_and(|c| c.agent_id == agent_id) {
            self.compacting.remove(thread_id);
        }
    }


    /// `budget.lastCompactedTokens = budget.usedTokens` (the failure paths of `request`).
    pub fn remember_used(&mut self, thread_id: &str) {
        if let Some(budget) = self.budgets.get_mut(thread_id) {
            budget.last_compacted_tokens = Some(budget.used_tokens);
        }
    }

    /// `reservation.turnId = null` at the start of `request`.
    pub fn clear_hold_turn(&mut self, thread_id: &str) {
        if let Some(hold) = self.compacting.get_mut(thread_id) {
            hold.turn_id = None;
        }
    }

    /// Handoff: the session rotated to `next`. The new thread starts unknown, keeps the old used tokens as the last
    /// compacted size and the ineffective count, and waits for its first usage.
    pub fn rotated(&mut self, thread_id: &str, next: &str, compacted: Option<f64>) {
        let ineffective = self.budgets.get(thread_id).map_or(0, |b| b.ineffective_compactions);
        let mut budget = ThreadBudget::unknown();
        budget.last_compacted_tokens = compacted;
        budget.ineffective_compactions = ineffective;
        budget.awaiting_usage = true;
        self.generations += 1;
        budget.generation = self.generations;
        self.budgets.insert(next.to_string(), budget);
    }

    /// The agent that holds a compaction of this thread, if any.
    pub fn hold_agent(&self, thread_id: &str) -> Option<&str> {
        self.compacting.get(thread_id).map(|hold| hold.agent_id.as_str())
    }

    pub fn phase(&self, thread_id: &str) -> Option<Phase> {
        self.budgets.get(thread_id).map(|b| b.phase)
    }

    pub fn forget_thread(&mut self, thread_id: &str) {
        self.budgets.remove(thread_id);
        self.display.remove(thread_id);
        self.awaiting_post_compaction.remove(thread_id);
        self.usage_while_compacting.remove(thread_id);
        self.estimating.remove(thread_id);
        self.retried_threads.remove(thread_id);
    }

    pub fn end_thread(&mut self, thread_id: &str) {
        self.compacting.remove(thread_id);
        self.forget_thread(thread_id);
    }

    /// Returns the threads whose hold was dropped.
    pub fn forget_agent(&mut self, agent_id: &str) -> Vec<String> {
        let mut released: Vec<String> = self.compacting.iter().filter(|(_, h)| h.agent_id == agent_id).map(|(t, _)| t.clone()).collect();
        released.sort();
        self.compacting.retain(|_, hold| hold.agent_id != agent_id);
        released
    }

    /// Threads of the agent that block draining the queue (`heldThreads`, without refusal holds).
    pub fn held_threads(&self, agent_id: &str) -> Vec<String> {
        self.compacting.iter().filter(|(_, hold)| hold.agent_id == agent_id).map(|(t, _)| t.clone()).collect()
    }
}

/// JS `Math.round` for non-negative numbers (half rounds up).
fn js_round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}
