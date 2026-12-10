//! `ProviderSignInWaits` (`src/backend/agent/provider-sign-in-waits.ts`): the agents whose work waits for a provider
//! sign-in. The drain scheduler notes a wait (`hooks.signInWait`), the push notifications listen for new waits
//! (`signInWait` event), and a status change forgets the waits whose provider is available again or whose agent is
//! gone (`#providerStatusChanged`).
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// One wait (`ProviderSignInWait`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInWait {
    pub agent_id: String,
    pub provider: String,
}

/// A `signInWait` listener.
pub type SignInWaitListener = Arc<dyn Fn(&SignInWait) + Send + Sync>;

#[derive(Default)]
struct Waits {
    /// The `#waits` map: agent id to provider, in insertion order.
    waits: Vec<(String, String)>,
    listeners: Vec<(u64, SignInWaitListener)>,
    next_listener: u64,
}

#[derive(Default)]
pub struct SignInWaits {
    state: Mutex<Waits>,
}

impl SignInWaits {
    fn lock(&self) -> MutexGuard<'_, Waits> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `note(agentId, provider)`: a new wait, or a wait for another provider, tells the listeners.
    pub fn note(&self, agent_id: &str, provider: &str) {
        let listeners: Vec<SignInWaitListener> = {
            let mut state = self.lock();
            match state.waits.iter_mut().find(|(agent, _)| agent == agent_id) {
                Some((_, kept)) if kept == provider => return,
                Some((_, kept)) => *kept = provider.to_string(),
                None => state.waits.push((agent_id.to_string(), provider.to_string())),
            }
            state.listeners.iter().map(|(_, listener)| Arc::clone(listener)).collect()
        };
        let wait = SignInWait { agent_id: agent_id.to_string(), provider: provider.to_string() };
        for listener in listeners {
            listener(&wait);
        }
    }

    /// `statusChanged(status)`: forgets the waits whose provider is available or whose agent no longer exists.
    pub fn status_changed(&self, status: &Value, agent_exists: impl Fn(&str) -> bool) {
        let providers = status.get("providers").and_then(Value::as_array).cloned().unwrap_or_default();
        let available = |provider: &str| {
            providers.iter().any(|entry| {
                entry.get("id").and_then(Value::as_str) == Some(provider)
                    && entry.get("state").and_then(Value::as_str) == Some("available")
            })
        };
        let waits = self.lock().waits.clone();
        let gone: Vec<String> = waits
            .into_iter()
            .filter(|(agent_id, provider)| available(provider) || !agent_exists(agent_id))
            .map(|(agent_id, _)| agent_id)
            .collect();
        self.lock().waits.retain(|(agent_id, _)| !gone.contains(agent_id));
    }

    /// The waits, in the order they came.
    pub fn waits(&self) -> Vec<SignInWait> {
        self.lock()
            .waits
            .iter()
            .map(|(agent_id, provider)| SignInWait { agent_id: agent_id.clone(), provider: provider.clone() })
            .collect()
    }

    /// `on("signInWait", listener)`: gives the id for [`SignInWaits::off`].
    pub fn on(&self, listener: SignInWaitListener) -> u64 {
        let mut state = self.lock();
        state.next_listener += 1;
        let id = state.next_listener;
        state.listeners.push((id, listener));
        id
    }

    /// `off("signInWait", listener)`.
    pub fn off(&self, id: u64) {
        self.lock().listeners.retain(|(listener, _)| *listener != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_wait_is_told_once_per_provider_and_forgotten_when_the_provider_is_back() {
        let waits = SignInWaits::default();
        let told = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&told);
        let id = waits.on(Arc::new(move |wait: &SignInWait| sink.lock().unwrap().push(wait.clone())));
        waits.note("a1", "codex");
        waits.note("a1", "codex");
        waits.note("a2", "claude");
        waits.note("a1", "grok");
        assert_eq!(told.lock().unwrap().len(), 3);
        assert_eq!(waits.waits()[0], SignInWait { agent_id: "a1".into(), provider: "grok".into() });
        waits.status_changed(&json!({ "providers": [{ "id": "grok", "state": "available" }] }), |_| true);
        assert_eq!(waits.waits(), vec![SignInWait { agent_id: "a2".into(), provider: "claude".into() }]);
        waits.status_changed(&json!({ "providers": [] }), |agent| agent != "a2");
        assert!(waits.waits().is_empty());
        waits.off(id);
        waits.note("a3", "codex");
        assert_eq!(told.lock().unwrap().len(), 3);
    }
}
