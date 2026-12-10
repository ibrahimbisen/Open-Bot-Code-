//! The `timers.set` / `timers.clear` ports of the turn loop (quiet-end checks, compaction deadlines), as tokio timers.
//!
//! `timers.set(ms)` answers a handle (`{"$timer": n}`) and arms a sleep task; when it is due, the handle goes to the
//! engine's timer pump, which runs `TurnLifecycle::fire_timer` under the turn lock (a cleared or unknown handle does
//! nothing there). `timers.clear(handle)` aborts the sleep. Delays follow the Node rule of `setTimeout`.
use crate::service_clock::timer_delay_ms;
use crate::turn_lifecycle::{PortError, PortResult};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

pub struct TurnTimers {
    next: AtomicU64,
    armed: Mutex<HashMap<u64, AbortHandle>>,
    due: mpsc::UnboundedSender<Value>,
}

impl TurnTimers {
    /// The timers and the receiver of due handles (the engine's pump reads it).
    pub fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<Value>) {
        let (due, rx) = mpsc::unbounded_channel();
        (Arc::new(Self { next: AtomicU64::new(1), armed: Mutex::new(HashMap::new()), due }), rx)
    }

    fn armed(&self) -> std::sync::MutexGuard<'_, HashMap<u64, AbortHandle>> {
        self.armed.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Armed timers (for tests).
    pub fn len(&self) -> usize {
        self.armed().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One `timers.<op>` port call.
    pub fn port(self: &Arc<Self>, handle: &Handle, op: &str, args: &[Value]) -> PortResult {
        match op {
            "set" => {
                let ms = timer_delay_ms(args.first().and_then(Value::as_f64).unwrap_or(0.0));
                let id = self.next.fetch_add(1, Ordering::Relaxed);
                let timers = Arc::clone(self);
                let task = handle.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(ms as u64)).await;
                    timers.armed().remove(&id);
                    let _ = timers.due.send(json!({ "$timer": id }));
                });
                self.armed().insert(id, task.abort_handle());
                Ok(json!({ "$timer": id }))
            }
            "clear" => {
                if let Some(id) = args.first().and_then(|h| h.get("$timer")).and_then(Value::as_u64)
                    && let Some(task) = self.armed().remove(&id)
                {
                    task.abort();
                }
                Ok(Value::Null)
            }
            other => Err(PortError(format!("Unknown timer port timers.{other}."))),
        }
    }

    /// Abort every armed timer (engine shutdown or `dispose`).
    pub fn clear_all(&self) {
        for (_, task) in self.armed().drain() {
            task.abort();
        }
    }
}

impl Drop for TurnTimers {
    fn drop(&mut self) {
        self.clear_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn set_fires_and_clear_aborts() {
        let (timers, mut due) = TurnTimers::new();
        let handle = Handle::current();
        let first = timers.port(&handle, "set", &[json!(50)]).unwrap();
        let second = timers.port(&handle, "set", &[json!(10)]).unwrap();
        assert_eq!(timers.len(), 2);
        timers.port(&handle, "clear", std::slice::from_ref(&first)).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(due.recv().await.unwrap(), second);
        assert!(due.try_recv().is_err());
        assert!(timers.is_empty());
        // Node rule: a delay outside 1..2^31-1 runs after 1 ms.
        let odd = timers.port(&handle, "set", &[json!(-5)]).unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(due.recv().await.unwrap(), odd);
        assert!(timers.port(&handle, "snooze", &[]).is_err());
    }
}
