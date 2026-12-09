//! Port of `src/backend/agent/cache-expiry-compaction.ts`: arms one timer per idle thread so a long context is compacted shortly
//! before the provider's prompt cache expires. The clock and the timers are injected: `idle`/`cancel` take `now`, and the owner
//! calls `fire_due(now, ..)` when the earliest `next_due()` is reached (in order of due time, then arming order).
const FIRE_AT_TTL_SHARE: f64 = 0.9;
const LATE_LIMIT_MS: f64 = 60_000.0;
const MIN_TOKENS: f64 = 200_000.0;
const MIN_TTL_MS: f64 = 60.0 * 60_000.0;

/// What the timer needs from the compaction runner (`usedTokens`, `start`, `enabled` of the TS options).
pub trait CacheExpiryPorts {
    fn used_tokens(&mut self, thread_id: &str) -> Option<f64>;
    fn start(&mut self, agent_id: &str, thread_id: &str);
    fn enabled(&mut self) -> bool;
}

struct Armed {
    thread_id: String,
    agent_id: String,
    due_at: f64,
    seq: u64,
}

pub struct CacheExpiryCompaction {
    delay_ms: Option<f64>,
    armed: Vec<Armed>,
    seq: u64,
}

impl CacheExpiryCompaction {
    pub fn new(delay_ms: Option<f64>) -> Self {
        Self { delay_ms, armed: vec![], seq: 0 }
    }

    pub fn idle(&mut self, ports: &mut dyn CacheExpiryPorts, now: f64, agent_id: &str, thread_id: &str, ttl_ms: Option<f64>) {
        self.cancel(thread_id);
        if !ports.enabled() {
            return;
        }
        let Some(ttl) = ttl_ms else { return };
        if ttl < MIN_TTL_MS {
            return;
        }
        let delay = self.delay_ms.unwrap_or_else(|| (ttl * FIRE_AT_TTL_SHARE + 0.5).floor());
        self.seq += 1;
        self.armed.push(Armed { thread_id: thread_id.into(), agent_id: agent_id.into(), due_at: now + delay, seq: self.seq });
    }

    pub fn cancel(&mut self, thread_id: &str) {
        self.armed.retain(|a| a.thread_id != thread_id);
    }

    pub fn forget_agent(&mut self, agent_id: &str) {
        self.armed.retain(|a| a.agent_id != agent_id);
    }

    pub fn dispose(&mut self) {
        self.armed.clear();
    }

    /// Due time of the earliest armed timer.
    pub fn next_due(&self) -> Option<f64> {
        self.armed.iter().map(|a| a.due_at).fold(None, |m, d| Some(m.map_or(d, |m: f64| m.min(d))))
    }

    /// Fire every timer with `due_at <= now`, earliest first (ties in arming order). `now` is the clock at fire time (`Date.now()`).
    pub fn fire_due(&mut self, ports: &mut dyn CacheExpiryPorts, now: f64) {
        loop {
            let next = self
                .armed
                .iter()
                .enumerate()
                .filter(|(_, a)| a.due_at <= now)
                .min_by(|(_, a), (_, b)| a.due_at.partial_cmp(&b.due_at).unwrap().then(a.seq.cmp(&b.seq)))
                .map(|(i, _)| i);
            let Some(i) = next else { return };
            let a = self.armed.remove(i);
            if !ports.enabled() || now - a.due_at > LATE_LIMIT_MS {
                continue;
            }
            if ports.used_tokens(&a.thread_id).unwrap_or(0.0) < MIN_TOKENS {
                continue;
            }
            ports.start(&a.agent_id, &a.thread_id);
        }
    }
}
