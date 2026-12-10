//! Host ports: how the Rust agent runtime reaches the parts of the app it does not own yet.
//!
//! The wave-1 ports of the agent brain (turn loop, boot recovery, thread rotation, drain holds, waits, compaction, usage
//! gate, tool router, approvals, queue controls, mailbox sync) are written against small traits (`TurnPorts`,
//! `CompactionHost`, `WaitStore`, ...). Their state lives in Rust; most of what they call (conversation snapshots, the
//! mailbox, provider clients, UI events) still lives in the TypeScript main process. This module is the one bridge
//! between the two:
//!
//! - [`HostLink`] is a reverse call over the sidecar connection. The bridge protocol only has client-to-server requests
//!   and server-to-client events, so a host call is the event `runtime:host.call` (`{id, scope, ctx, name, args}`) and
//!   its answer is the request `runtime:host.reply` (`{id, result}` or `{id, error}`) that the TypeScript side sends back.
//!   Every call has a time limit, so a lost answer can never hang the runtime.
//! - Native adapters answer a port in Rust when Rust owns the state: plan continuation ([`native`]) and the database
//!   reads of [`data`] (the app database that core passes in, when the app turned them on with `runtime:data.init`
//!   and the area of the table is switched on). Everything else is a host call.
//! - [`engines`] owns the stateful wave-1 objects and runs each request on a blocking thread, because the ported state
//!   machines call their ports synchronously.
//! - [`tools`] runs the CodeBot tool router for the app's tool calls (`runtime:tools.*`, port scope `tools`).
//!
//! Names and argument shapes of host calls are exactly the ones the TS recorders logged for each port (`dep.method`,
//! clients as `{"$client": id}`), so the TypeScript side can answer them by calling the same dependency objects it
//! already passes to its own classes.
pub mod data;
pub mod engines;
pub mod native;
pub mod remote;
pub mod timers;
pub mod tools;

use crate::provider_request::BoxFuture;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// Event name of a host call (server to client).
pub const HOST_CALL_EVENT: &str = "runtime:host.call";
/// Default time limit of one host call. Long enough for a provider history read, short enough that a lost answer
/// ends the engine call with an error instead of holding the engine.
pub const DEFAULT_HOST_TIMEOUT: Duration = Duration::from_secs(120);

/// Sends one event to the TypeScript side. The sidecar implements it over its `EventSink`; tests use a channel.
pub trait HostSink: Send + Sync {
    /// `false` when the connection is closed.
    fn emit(&self, event: &'static str, payload: Value) -> BoxFuture<'static, bool>;
}

/// One call to a host port.
#[derive(Debug, Clone, PartialEq)]
pub struct HostCall {
    /// Which object family answers it: `turns`, `boot`, `threads`, `drain`, `waits`, `compaction`, `usageGate`, `tools`,
    /// `memories`, `approvals`, `queue`, `mailboxSync`. The same `dep.method` name can mean different objects in
    /// different scopes (each TS class has its own `hooks`).
    pub scope: &'static str,
    /// The engine request this call belongs to (the TS side keeps per-request context, such as the client that sent
    /// the event, under it). `None` for calls made outside an engine request (timers).
    pub ctx: Option<String>,
    pub name: String,
    pub args: Vec<Value>,
}

impl HostCall {
    pub fn new(scope: &'static str, ctx: Option<&str>, name: &str, args: Vec<Value>) -> Self {
        Self { scope, ctx: ctx.map(str::to_string), name: name.to_string(), args }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostError {
    /// No TypeScript side has attached yet (no `runtime:*` request arrived, or `runtime:host.detach` was called).
    NotAttached,
    /// The connection closed before the call could be sent.
    Closed,
    /// No answer within the time limit.
    Timeout { name: String, after_ms: u128 },
    /// The host answered with an error (the dependency threw or its Effect failed). The text is the host's.
    Failed(String),
}

impl HostError {
    /// The text a port error carries (and that TS would show).
    pub fn message(&self) -> String {
        match self {
            HostError::NotAttached => "The app has not connected its runtime ports.".to_string(),
            HostError::Closed => "The app connection closed.".to_string(),
            HostError::Timeout { name, after_ms } => format!("The app did not answer {name} within {after_ms} ms."),
            HostError::Failed(message) => message.clone(),
        }
    }
}

type Pending = HashMap<u64, (String, oneshot::Sender<Result<Value, String>>)>;

/// The reverse-call channel to the TypeScript host. Cheap to share (`Arc`).
pub struct HostLink {
    sink: Mutex<Option<Arc<dyn HostSink>>>,
    pending: Mutex<Pending>,
    next: AtomicU64,
    timeout: Mutex<Duration>,
}

impl Default for HostLink {
    fn default() -> Self {
        Self::new(DEFAULT_HOST_TIMEOUT)
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl HostLink {
    pub fn new(timeout: Duration) -> Self {
        Self {
            sink: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            timeout: Mutex::new(timeout),
        }
    }

    /// Use `sink` for the next host calls. The sidecar has one client, so the newest request's sink is the client.
    pub fn attach(&self, sink: Arc<dyn HostSink>) {
        *lock(&self.sink) = Some(sink);
    }

    /// Forget the sink and fail every call that waits for an answer.
    pub fn detach(&self) {
        *lock(&self.sink) = None;
        // Dropping the senders ends every waiting call with `HostError::Closed`.
        lock(&self.pending).clear();
    }

    pub fn attached(&self) -> bool {
        lock(&self.sink).is_some()
    }

    pub fn set_timeout(&self, timeout: Duration) {
        *lock(&self.timeout) = timeout;
    }

    /// Calls that wait for an answer (for tests and diagnostics).
    pub fn pending(&self) -> usize {
        lock(&self.pending).len()
    }

    /// One host call. The future can be dropped: the waiting entry is removed then.
    pub async fn call(&self, call: HostCall) -> Result<Value, HostError> {
        let sink = lock(&self.sink).clone().ok_or(HostError::NotAttached)?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, (call.name.clone(), tx));
        // Removes the entry when the answer never comes (time limit, dropped future).
        struct Forget<'a>(&'a HostLink, u64);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                lock(&self.0.pending).remove(&self.1);
            }
        }
        let _forget = Forget(self, id);
        let payload = json!({ "id": id, "scope": call.scope, "ctx": call.ctx, "name": call.name, "args": call.args });
        if !sink.emit(HOST_CALL_EVENT, payload).await {
            return Err(HostError::Closed);
        }
        let limit = *lock(&self.timeout);
        match tokio::time::timeout(limit, rx).await {
            Err(_) => Err(HostError::Timeout { name: call.name, after_ms: limit.as_millis() }),
            Ok(Err(_)) => Err(HostError::Closed),
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(message))) => Err(HostError::Failed(message)),
        }
    }

    /// Send an event that needs no answer (engine changes the host did not ask for, such as a fired timer).
    /// `false` when no host is attached or the connection is closed.
    pub async fn notify(&self, event: &'static str, payload: Value) -> bool {
        let sink = lock(&self.sink).clone();
        match sink {
            Some(sink) => sink.emit(event, payload).await,
            None => false,
        }
    }

    /// [`HostLink::call`] from a blocking thread (`spawn_blocking`): the ported state machines call their ports
    /// synchronously. Never call this on an async worker thread.
    pub fn call_blocking(&self, handle: &tokio::runtime::Handle, call: HostCall) -> Result<Value, HostError> {
        handle.block_on(self.call(call))
    }

    /// The answer to call `id` (from `runtime:host.reply`). `false` when nobody waits for it (late or unknown).
    pub fn reply(&self, id: u64, result: Result<Value, String>) -> bool {
        match lock(&self.pending).remove(&id) {
            Some((_, tx)) => tx.send(result).is_ok(),
            None => false,
        }
    }

    /// `runtime:host.reply` params: `{id, result}` or `{id, error: {message} | string}`.
    pub fn reply_from_params(&self, params: &Value) -> Result<bool, String> {
        let id = params.get("id").and_then(Value::as_u64).ok_or("Missing number parameter id.")?;
        let result = match params.get("error") {
            Some(Value::Null) | None => Ok(params.get("result").cloned().unwrap_or(Value::Null)),
            Some(Value::String(message)) => Err(message.clone()),
            Some(error) => {
                Err(error.get("message").and_then(Value::as_str).unwrap_or("The app port failed.").to_string())
            }
        };
        Ok(self.reply(id, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    struct ChannelSink(mpsc::UnboundedSender<Value>);
    impl HostSink for ChannelSink {
        fn emit(&self, _event: &'static str, payload: Value) -> BoxFuture<'static, bool> {
            let ok = self.0.send(payload).is_ok();
            Box::pin(async move { ok })
        }
    }

    #[tokio::test]
    async fn a_call_waits_for_its_reply() {
        let link = Arc::new(HostLink::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        link.attach(Arc::new(ChannelSink(tx)));
        let caller = {
            let link = link.clone();
            tokio::spawn(
                async move { link.call(HostCall::new("turns", Some("c1"), "store.get", vec![json!("a1")])).await },
            )
        };
        let sent = rx.recv().await.unwrap();
        assert_eq!(sent["name"], "store.get");
        assert_eq!(sent["scope"], "turns");
        assert_eq!(sent["ctx"], "c1");
        assert_eq!(sent["args"], json!(["a1"]));
        assert!(link.reply_from_params(&json!({ "id": sent["id"], "result": { "id": "a1" } })).unwrap());
        assert_eq!(caller.await.unwrap(), Ok(json!({ "id": "a1" })));
        assert_eq!(link.pending(), 0);
        // A late answer finds nobody.
        assert!(!link.reply_from_params(&json!({ "id": sent["id"], "result": 1 })).unwrap());
    }

    #[tokio::test]
    async fn errors_time_limits_and_detach() {
        let link = Arc::new(HostLink::new(Duration::from_millis(30)));
        assert_eq!(link.call(HostCall::new("turns", None, "x.y", vec![])).await, Err(HostError::NotAttached));
        let (tx, mut rx) = mpsc::unbounded_channel();
        link.attach(Arc::new(ChannelSink(tx)));
        let failing = {
            let link = link.clone();
            tokio::spawn(async move { link.call(HostCall::new("turns", None, "client.readHistory", vec![])).await })
        };
        let sent = rx.recv().await.unwrap();
        link.reply_from_params(&json!({ "id": sent["id"], "error": { "message": "unreadable-history: too long" } }))
            .unwrap();
        assert_eq!(failing.await.unwrap(), Err(HostError::Failed("unreadable-history: too long".into())));
        let timed_out = link.call(HostCall::new("turns", None, "slow.call", vec![])).await;
        assert!(matches!(timed_out, Err(HostError::Timeout { ref name, .. }) if name == "slow.call"));
        assert_eq!(link.pending(), 0);
        link.set_timeout(Duration::from_secs(5));
        let detached = {
            let link = link.clone();
            tokio::spawn(async move { link.call(HostCall::new("turns", None, "never.answered", vec![])).await })
        };
        while rx.recv().await.unwrap()["name"] != "never.answered" {}
        link.detach();
        assert_eq!(detached.await.unwrap(), Err(HostError::Closed));
        assert!(!link.attached());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blocking_calls_work_from_a_blocking_thread() {
        let link = Arc::new(HostLink::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        link.attach(Arc::new(ChannelSink(tx)));
        let answerer = {
            let link = link.clone();
            tokio::spawn(async move {
                let sent = rx.recv().await.unwrap();
                link.reply(sent["id"].as_u64().unwrap(), Ok(json!(sent["args"][0].as_i64().unwrap() + 1)));
            })
        };
        let handle = tokio::runtime::Handle::current();
        let link2 = link.clone();
        let got = tokio::task::spawn_blocking(move || {
            link2.call_blocking(&handle, HostCall::new("turns", None, "n.inc", vec![json!(41)]))
        })
        .await
        .unwrap();
        answerer.await.unwrap();
        assert_eq!(got, Ok(json!(42)));
    }
}
