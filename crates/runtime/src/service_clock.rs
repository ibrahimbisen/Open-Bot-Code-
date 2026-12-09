//! Clock, ordered map and timer queue shared by the async services of RT-B (compaction runner, usage gate runner).
//!
//! The services never call `tokio::time` for their decisions. Each service owns a [`TimerQueue`] of due times in
//! epoch milliseconds (JS `Date.now()` units) and reads a [`Clock`]. One pump task ([`run_pump`]) sleeps until the earliest due
//! time and asks the service to fire what is due. Tests set a [`ManualClock`] and fire timers by hand, one at a time, in
//! `(due, creation order)` order, exactly like the fake `setTimeout` of the TS recorders. This keeps every timer decision
//! replayable from a recorded trace and independent of the tokio scheduler.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

/// `Date.now()`: epoch milliseconds, with a fraction allowed.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> f64;
}

/// The wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    }
}

/// A monotonic clock on `tokio::time`: the wall time at creation plus the tokio time that passed since. It follows
/// `tokio::time::pause`/`advance`, so a paused-time test moves it together with the sleeps of the pump.
#[derive(Debug)]
pub struct TokioClock {
    base_ms: f64,
    start: tokio::time::Instant,
}

impl TokioClock {
    pub fn new() -> Self {
        Self {
            base_ms: SystemClock.now_ms(),
            start: tokio::time::Instant::now(),
        }
    }
}

impl Default for TokioClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TokioClock {
    fn now_ms(&self) -> f64 {
        self.base_ms + self.start.elapsed().as_millis() as f64
    }
}

/// A clock the test sets by hand.
#[derive(Debug)]
pub struct ManualClock {
    bits: AtomicU64,
}

impl ManualClock {
    pub fn new(start_ms: f64) -> Self {
        Self {
            bits: AtomicU64::new(start_ms.to_bits()),
        }
    }

    pub fn set(&self, ms: f64) {
        self.bits.store(ms.to_bits(), Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> f64 {
        f64::from_bits(self.bits.load(Ordering::SeqCst))
    }
}

/// `setTimeout` delay rule of Node: a delay outside `1..=2^31-1` becomes 1.
pub fn timer_delay_ms(ms: f64) -> f64 {
    if ms.is_finite() && (1.0..=2_147_483_647.0).contains(&ms) {
        ms
    } else {
        1.0
    }
}

/// Insertion-ordered map (JS `Map`): `set` on an existing key keeps its place; `remove` then `set` moves it to the end.
#[derive(Debug, Clone)]
pub struct OrderedMap<V>(Vec<(String, V)>);

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        OrderedMap(Vec::new())
    }
}

impl<V> OrderedMap<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn set(&mut self, key: &str, value: V) {
        match self.get_mut(key) {
            Some(slot) => *slot = value,
            None => self.0.push((key.to_string(), value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        let index = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(index).1)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str, &V) -> bool) {
        self.0.retain(|(k, v)| keep(k, v));
    }
}

pub type TimerId = u64;

struct Entry<K> {
    id: TimerId,
    due: f64,
    kind: K,
}

/// Pending timers. The earliest due time fires first; equal due times fire in creation order.
pub struct TimerQueue<K> {
    next_id: TimerId,
    entries: Vec<Entry<K>>,
}

impl<K> Default for TimerQueue<K> {
    fn default() -> Self {
        Self {
            next_id: 0,
            entries: Vec::new(),
        }
    }
}

impl<K> TimerQueue<K> {
    pub fn add(&mut self, due: f64, kind: K) -> TimerId {
        self.next_id += 1;
        self.entries.push(Entry {
            id: self.next_id,
            due,
            kind,
        });
        self.next_id
    }

    /// `clearTimeout`: a timer that already fired or was cancelled is a no-op.
    pub fn cancel(&mut self, id: TimerId) -> bool {
        match self.entries.iter().position(|e| e.id == id) {
            Some(index) => {
                self.entries.remove(index);
                true
            }
            None => false,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Earliest due time.
    pub fn next_due(&self) -> Option<f64> {
        self.entries
            .iter()
            .map(|e| e.due)
            .fold(None, |m, d| Some(m.map_or(d, |m: f64| m.min(d))))
    }

    /// All due times, sorted ascending.
    pub fn dues(&self) -> Vec<f64> {
        let mut dues: Vec<f64> = self.entries.iter().map(|e| e.due).collect();
        dues.sort_by(|a, b| a.total_cmp(b));
        dues
    }

    /// Take the earliest timer whose due time is `<= now`.
    pub fn pop_due(&mut self, now: f64) -> Option<(TimerId, f64, K)> {
        let mut best: Option<usize> = None;
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.due > now {
                continue;
            }
            let better = match best {
                None => true,
                Some(b) => {
                    entry.due < self.entries[b].due
                        || (entry.due == self.entries[b].due && entry.id < self.entries[b].id)
                }
            };
            if better {
                best = Some(index);
            }
        }
        best.map(|index| {
            let entry = self.entries.remove(index);
            (entry.id, entry.due, entry.kind)
        })
    }
}

/// How the pump learns about the owner: the earliest due time and "fire what is due".
pub trait PumpOwner: Send + Sync + 'static {
    /// Earliest due time of the owner's timers, `None` when nothing is armed.
    fn next_due(&self) -> Option<f64>;
    /// Fire the timers that are due now (until none is left). Must not block.
    fn fire_due(&self);
    fn clock(&self) -> &dyn Clock;
    fn wake(&self) -> &tokio::sync::Notify;
}

/// The longest sleep of the pump. It wakes at least this often while a timer is armed, so a jump of the wall clock is seen
/// late by at most this much.
const MAX_SLEEP: Duration = Duration::from_secs(30);

/// Sleep until the earliest timer of `owner` is due, fire it, repeat, until `cancel`. Wakes early when the owner calls
/// `wake().notify_one()` after arming or clearing a timer.
pub async fn run_pump<O: PumpOwner>(owner: std::sync::Arc<O>, cancel: CancellationToken) {
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let wait = owner.next_due().map(|due| {
            let ms = (due - owner.clock().now_ms()).max(0.0).ceil();
            Duration::from_millis(ms as u64).min(MAX_SLEEP)
        });
        match wait {
            Some(wait) if wait.is_zero() => {
                owner.fire_due();
                tokio::task::yield_now().await;
            }
            Some(wait) => {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = owner.wake().notified() => {}
                    _ = tokio::time::sleep(wait) => owner.fire_due(),
                }
            }
            None => {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = owner.wake().notified() => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_fire_by_due_then_creation_order() {
        let mut q: TimerQueue<&str> = TimerQueue::default();
        q.add(30.0, "c");
        q.add(10.0, "a1");
        q.add(10.0, "a2");
        let b = q.add(20.0, "b");
        assert_eq!(q.next_due(), Some(10.0));
        assert_eq!(q.dues(), vec![10.0, 10.0, 20.0, 30.0]);
        assert!(q.cancel(b));
        assert!(!q.cancel(b));
        assert_eq!(q.pop_due(5.0), None);
        assert_eq!(q.pop_due(100.0).map(|t| t.2), Some("a1"));
        assert_eq!(q.pop_due(100.0).map(|t| t.2), Some("a2"));
        assert_eq!(q.pop_due(100.0).map(|t| t.2), Some("c"));
        assert!(q.is_empty());
    }

    #[test]
    fn ordered_map_keeps_insertion_order_like_a_js_map() {
        let mut m: OrderedMap<i32> = OrderedMap::default();
        m.set("a", 1);
        m.set("b", 2);
        m.set("a", 3);
        assert_eq!(m.keys(), vec!["a", "b"]);
        m.remove("a");
        m.set("a", 4);
        assert_eq!(m.keys(), vec!["b", "a"]);
    }

    #[test]
    fn delay_rule_matches_node() {
        assert_eq!(timer_delay_ms(0.0), 1.0);
        assert_eq!(timer_delay_ms(250.0), 250.0);
        assert_eq!(timer_delay_ms(3_000_000_000.0), 1.0);
    }
}
