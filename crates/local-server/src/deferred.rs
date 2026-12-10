//! A value that is set once and that many tasks can wait for (Effect's `Deferred` as the relays use it).
use std::sync::{Arc, OnceLock};
use tokio::sync::Notify;

pub(crate) struct Deferred<T> {
    value: OnceLock<T>,
    notify: Notify,
}

impl<T: Clone> Deferred<T> {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { value: OnceLock::new(), notify: Notify::new() })
    }

    /// `Deferred.doneUnsafe`: the first value counts.
    pub(crate) fn done(&self, value: T) {
        let _ = self.value.set(value);
        self.notify.notify_waiters();
    }

    /// `Deferred.await`.
    pub(crate) async fn wait(&self) -> T {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(value) = self.value.get() {
                return value.clone();
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_waiter_gets_the_first_value() {
        let deferred = Deferred::new();
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let deferred = Arc::clone(&deferred);
                tokio::spawn(async move { deferred.wait().await })
            })
            .collect();
        tokio::task::yield_now().await;
        deferred.done(1);
        deferred.done(2);
        for waiter in waiters {
            assert_eq!(waiter.await.unwrap(), 1);
        }
        assert_eq!(deferred.wait().await, 1);
    }
}
