//! `RoutineStartRetry` of `routine-start-retry.ts` with an injected clock. A due timer yields a [`Retry`] for the caller
//! (`retry(deliveryId, agentId, provider)` in TS). Time: `set_now` / `advance_to` (ms). Replayed against fake-clock TS
//! traces (`tests/start_retry.rs`).
use serde_json::{Value, json};

const DELAYS_MS: [f64; 3] = [5.0 * 60_000.0, 15.0 * 60_000.0, 30.0 * 60_000.0];

#[derive(Debug, Clone, PartialEq)]
pub struct Retry {
    pub delivery_id: String,
    pub agent_id: String,
    pub provider: String,
}

impl Retry {
    pub fn to_json(&self) -> Value {
        json!({ "deliveryId": self.delivery_id, "agentId": self.agent_id, "provider": self.provider })
    }
}

#[derive(Debug, Clone)]
struct Wait {
    delivery_id: String,
    agent_id: String,
    provider: String,
    attempts: usize,
    /// Due time of the armed timer and its creation number (tie order), `None` = no timer.
    timer: Option<(f64, u64)>,
}

#[derive(Debug, Clone, Default)]
pub struct RoutineStartRetry {
    now: f64,
    seq: u64,
    /// Insertion-ordered like a JS `Map`.
    waits: Vec<Wait>,
}

impl RoutineStartRetry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_now(&mut self, ms: f64) {
        self.now = ms;
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn next_due(&self) -> Option<f64> {
        self.waits.iter().filter_map(|w| w.timer.map(|t| t.0)).fold(None, |a, d| Some(a.map_or(d, |a: f64| a.min(d))))
    }

    /// `schedule`: false when the delays are used up.
    pub fn schedule(&mut self, delivery_id: &str, agent_id: &str, provider: &str, repeat_last: bool) -> bool {
        let index = self.waits.iter().position(|w| w.delivery_id == delivery_id);
        let attempts = index.map_or(0, |i| self.waits[i].attempts);
        let delay = DELAYS_MS.get(attempts).copied().or(if repeat_last { DELAYS_MS.last().copied() } else { None });
        if let Some(i) = index {
            self.waits[i].timer = None;
        }
        let Some(delay) = delay else { return false };
        self.seq += 1;
        let wait = Wait { delivery_id: delivery_id.into(), agent_id: agent_id.into(), provider: provider.into(), attempts: attempts + 1, timer: Some((self.now + delay, self.seq)) };
        match index {
            Some(i) => self.waits[i] = wait,
            None => self.waits.push(wait),
        }
        true
    }

    pub fn waiting(&self, delivery_id: &str, provider: &str) -> bool {
        self.waits.iter().any(|w| w.delivery_id == delivery_id && w.timer.is_some() && w.provider == provider)
    }

    pub fn agent_waits(&self, agent_id: &str) -> bool {
        self.waits.iter().any(|w| w.agent_id == agent_id && w.timer.is_some())
    }

    pub fn provider_resumed(&mut self, provider: &str) {
        for w in self.waits.iter_mut().filter(|w| w.provider == provider) {
            w.timer = None;
        }
    }

    pub fn forget(&mut self, delivery_id: &str) {
        self.waits.retain(|w| w.delivery_id != delivery_id);
    }

    pub fn forget_agent(&mut self, agent_id: &str) {
        self.waits.retain(|w| w.agent_id != agent_id);
    }

    pub fn dispose(&mut self) {
        self.waits.clear();
    }

    /// Move the clock to `to` and fire the due timers in order; each becomes a `Retry`.
    pub fn advance_to(&mut self, to: f64) -> Vec<Retry> {
        let mut out = Vec::new();
        loop {
            let next = self
                .waits
                .iter()
                .enumerate()
                .filter_map(|(i, w)| w.timer.filter(|t| t.0 <= to).map(|t| (i, t)))
                .min_by(|a, b| a.1.0.partial_cmp(&b.1.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.1.cmp(&b.1.1)));
            let Some((i, (due, _))) = next else { break };
            self.now = self.now.max(due);
            let wait = &mut self.waits[i];
            wait.timer = None;
            out.push(Retry { delivery_id: wait.delivery_id.clone(), agent_id: wait.agent_id.clone(), provider: wait.provider.clone() });
        }
        self.now = to;
        out
    }
}

/// `runtime:startRetry.<name>`: params may carry `now` (ms). Answers `{ retries, result }`; apply `retries` in order.
pub fn call(gate: &mut RoutineStartRetry, name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    if let Some(now) = p.get("now").and_then(Value::as_f64) {
        gate.set_now(now);
    }
    let text = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let reply = |retries: Vec<Retry>, result: Value| Some(Ok(json!({ "retries": retries.iter().map(Retry::to_json).collect::<Vec<_>>(), "result": result })));
    match name {
        "schedule" => {
            let ok = gate.schedule(&text("deliveryId"), &text("agentId"), &text("provider"), p.get("repeatLast").and_then(Value::as_bool).unwrap_or(false));
            reply(vec![], json!(ok))
        }
        "waiting" => reply(vec![], json!(gate.waiting(&text("deliveryId"), &text("provider")))),
        "agentWaits" => reply(vec![], json!(gate.agent_waits(&text("agentId")))),
        "providerResumed" => {
            gate.provider_resumed(&text("provider"));
            reply(vec![], Value::Null)
        }
        "forget" => {
            gate.forget(&text("deliveryId"));
            reply(vec![], Value::Null)
        }
        "forgetAgent" => {
            gate.forget_agent(&text("agentId"));
            reply(vec![], Value::Null)
        }
        "dispose" => {
            gate.dispose();
            reply(vec![], Value::Null)
        }
        "advance" => {
            let to = p.get("to").and_then(Value::as_f64).unwrap_or(gate.now());
            reply(gate.advance_to(to), Value::Null)
        }
        _ => None,
    }
}
