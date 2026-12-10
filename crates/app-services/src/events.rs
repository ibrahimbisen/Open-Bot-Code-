//! The event hub of a shared service (the `on`/`off` of the TypeScript `EventEmitter`).
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

type Listener = Arc<dyn Fn(&str, &Value) + Send + Sync>;

/// Listeners of one service's events. The service publishes `(name, args)`: the TypeScript event name and the JSON
/// array of its arguments (`emit("changed", state)` is `("changed", [state])`).
#[derive(Default)]
pub struct Events {
    listeners: Mutex<Vec<(u64, Listener)>>,
    next: AtomicU64,
}

impl Events {
    /// Calls `listener` for every event until the returned [`Subscription`] is dropped (or kept with
    /// [`Subscription::keep`]). A listener must not block: it runs on the publisher's thread.
    pub fn subscribe(self: &Arc<Self>, listener: impl Fn(&str, &Value) + Send + Sync + 'static) -> Subscription {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.listeners.lock().unwrap_or_else(PoisonError::into_inner).push((id, Arc::new(listener)));
        Subscription { events: Arc::downgrade(self), id }
    }

    /// Sends an event to the listeners (outside the lock, so a listener may subscribe or unsubscribe).
    pub fn publish(&self, name: &str, args: &Value) {
        let listeners: Vec<Listener> = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, listener)| Arc::clone(listener))
            .collect();
        for listener in listeners {
            listener(name, args);
        }
    }

    pub fn listener_count(&self) -> usize {
        self.listeners.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

/// A listener of [`Events`]; dropping it removes the listener (`off`).
#[must_use = "dropping a subscription removes the listener; call keep() to listen until the process ends"]
pub struct Subscription {
    events: Weak<Events>,
    id: u64,
}

impl Subscription {
    /// Listens until the process ends.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(events) = self.events.upgrade() {
            events.listeners.lock().unwrap_or_else(PoisonError::into_inner).retain(|(id, _)| *id != self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn listeners_get_the_events_until_they_unsubscribe() {
        let events = Arc::new(Events::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let first = Arc::clone(&seen);
        let one = events.subscribe(move |name, args| first.lock().unwrap().push(format!("one {name} {args}")));
        let second = Arc::clone(&seen);
        events.subscribe(move |name, _| second.lock().unwrap().push(format!("two {name}"))).keep();
        events.publish("changed", &json!([1]));
        drop(one);
        events.publish("changed", &json!([2]));
        assert_eq!(*seen.lock().unwrap(), ["one changed [1]", "two changed", "two changed"]);
        assert_eq!(events.listener_count(), 1);
    }

    #[test]
    fn a_listener_may_subscribe_while_an_event_is_sent() {
        let events = Arc::new(Events::default());
        let inner = Arc::clone(&events);
        events.subscribe(move |_, _| inner.subscribe(|_, _| {}).keep()).keep();
        events.publish("changed", &json!([]));
        assert_eq!(events.listener_count(), 2);
    }
}
