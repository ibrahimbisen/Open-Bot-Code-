//! `oneAtATimePerKey()` (`src/main/ipc/one-at-a-time.ts`): the changes of one key run one after the other, in the order
//! of the calls (also after a failed one); changes of other keys run at the same time. As a TS promise, a change that
//! has started runs to its end even when its caller goes away.
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::oneshot;

/// The last change of a key: the signal that it ended.
struct Link {
    generation: u64,
    done: oneshot::Receiver<()>,
}

#[derive(Default)]
pub struct OneAtATime {
    keys: Arc<Mutex<HashMap<String, Link>>>,
    next: AtomicU64,
}

impl OneAtATime {
    /// Runs `change` after the earlier changes of `key` (the order of the calls: the place in the chain is taken
    /// here, before the first await). Must be called inside a tokio runtime.
    pub fn run<T, F>(&self, key: &str, change: F) -> impl Future<Output = T> + Send + 'static
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let (finished, done) = oneshot::channel();
        let generation = self.next.fetch_add(1, Ordering::Relaxed);
        let keys = Arc::clone(&self.keys);
        let key = key.to_owned();
        let previous =
            keys.lock().unwrap_or_else(PoisonError::into_inner).insert(key.clone(), Link { generation, done });
        let task = tokio::spawn(async move {
            if let Some(previous) = previous {
                // An error: the earlier change ended without a signal (it failed); go on as the TS chain does.
                let _ = previous.done.await;
            }
            let result = change.await;
            let mut map = keys.lock().unwrap_or_else(PoisonError::into_inner);
            if map.get(&key).is_some_and(|link| link.generation == generation) {
                map.remove(&key);
            }
            drop(map);
            let _ = finished.send(());
            result
        });
        async move {
            match task.await {
                Ok(result) => result,
                Err(error) => std::panic::resume_unwind(error.into_panic()),
            }
        }
    }

    /// Keys with a change that runs or waits (tests).
    pub fn busy_keys(&self) -> usize {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_key_runs_in_the_order_of_the_calls_and_other_keys_at_once() {
        for _ in 0..20 {
            let serial = OneAtATime::default();
            let log = Arc::new(Mutex::new(Vec::new()));
            let step = |name: &'static str, wait: u64| {
                let log = Arc::clone(&log);
                async move {
                    log.lock().unwrap().push(format!("{name} start"));
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    log.lock().unwrap().push(format!("{name} end"));
                    name
                }
            };
            let first = serial.run("a", step("a1", 30));
            let second = serial.run("a", step("a2", 0));
            let third = serial.run("a", step("a3", 0));
            let other = serial.run("b", step("b1", 5));
            let results = tokio::join!(third, second, other, first);
            assert_eq!(results, ("a3", "a2", "b1", "a1"));
            let log = log.lock().unwrap().clone();
            let at = |entry: &str| log.iter().position(|line| line == entry).unwrap();
            assert!(at("a1 end") < at("a2 start") && at("a2 end") < at("a3 start"), "{log:?}");
            assert!(at("b1 start") < at("a1 end"), "{log:?}");
            assert_eq!(serial.busy_keys(), 0);
        }
    }

    #[tokio::test]
    async fn a_change_finishes_when_its_caller_goes_away() {
        let serial = OneAtATime::default();
        let done = Arc::new(Mutex::new(false));
        let mark = Arc::clone(&done);
        let call = serial.run("a", async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            *mark.lock().unwrap() = true;
        });
        let _ = tokio::time::timeout(Duration::from_millis(5), call).await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(*done.lock().unwrap());
    }

    #[tokio::test]
    async fn a_failed_change_lets_the_next_one_run() {
        let serial = OneAtATime::default();
        let failed = serial.run("a", async { Err::<(), &str>("no") });
        let next = serial.run("a", async { Ok::<(), &str>(()) });
        assert_eq!(failed.await, Err("no"));
        assert_eq!(next.await, Ok(()));
    }
}
