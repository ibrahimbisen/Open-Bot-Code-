//! Data ports that Rust answers from the app database (`codebot-db`'s `MainDb`) instead of calling the TypeScript side.
//!
//! The engines read the conversation and session tables through ports such as `store.database.readRunningTurnIds`. When
//! the sidecar holds the app database (core passes its `MainDb`) and the app turned these ports on
//! (`runtime:data.init`, sub-flag `data` of `CODEBOT_RUST_RUNTIME`), the reads below run on that database directly.
//!
//! Rules:
//! - Reads only. Writes (`persistConversationChanges`, `deactivateProviderSessions`, `usage.recordSkillLoad`) stay on the
//!   TypeScript side: it owns caches and events around them.
//! - Each port maps to the `db:*` method that the TypeScript facade itself uses for the same call when its
//!   `CODEBOT_RUST_DB_<AREA>` switch is on (`provider-sessions.ts`, `conversation-queries.ts`, `agent-history-queries.ts`,
//!   `db-usage.ts`), with the same parameter names. So the answer is the one TypeScript would give.
//! - A port whose database area is off (`METHOD_NOT_FOUND`) goes to the host as before. So does a port whose read failed:
//!   the host answer is the reference, and the failure is counted (`runtime:data.status`).
//! - The database reads committed rows only. TypeScript writes in synchronous save steps that end before the next port
//!   call can arrive, so a read never misses a write that the loop made before it.
use crate::service::METHOD_NOT_FOUND;
use crate::turn_lifecycle::PortResult;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The app database as the data ports see it: `MainDb::call`.
pub trait DataSource: Send + Sync {
    /// `Err((code, message))`; `code` is [`METHOD_NOT_FOUND`] when the method or its area is off.
    fn call(&self, method: &str, params: &Value) -> Result<Value, (i64, String)>;
}

/// Port name, database method, parameter names of the positional arguments.
pub const DATA_PORTS: &[(&str, &str, &[&str])] = &[
    ("store.database.activeProviderSession", "db:threads.sessions.active", &["threadId", "provider"]),
    ("store.database.listProviderSessions", "db:threads.sessions.list", &["threadId"]),
    ("store.database.readActiveTurnId", "db:threads.queries.activeTurnId", &["agentId", "threadId"]),
    ("store.database.readRunningTurnIds", "db:threads.queries.runningTurnIds", &[]),
    ("store.database.readConversationRuntime", "db:threads.queries.runtime", &["agentId", "threadId"]),
    (
        "store.database.readConversationRecoveryMessages",
        "db:threads.queries.recoveryMessages",
        &["agentId", "threadId", "activeTurnId"],
    ),
    ("store.database.readConversationMessages", "db:threads.queries.messages", &["agentId", "threadId", "messageIds"]),
    ("store.database.readAgentHistory", "db:threads.history.read", &["agentId", "threadId", "selection"]),
    ("store.database.usage.turnModel", "db:usage.turnModel", &["agentId", "sessionId", "turnId"]),
    ("store.database.usage.readTurnTotals", "db:usage.readTurnTotals", &["agentId", "turnId", "since"]),
];

#[derive(Default)]
struct Counts {
    answered: AtomicU64,
    /// Area off: the host answered.
    passed: AtomicU64,
    /// The read failed: the host answered.
    failed: AtomicU64,
}

/// The data ports of the engines. One per sidecar; cheap to share.
#[derive(Default)]
pub struct DataPorts {
    source: Option<Arc<dyn DataSource>>,
    enabled: AtomicBool,
    counts: Counts,
    last_error: Mutex<Option<String>>,
}

impl DataPorts {
    /// No database: every data port goes to the host.
    pub fn none() -> Self {
        Self::default()
    }

    pub fn new(source: Arc<dyn DataSource>) -> Self {
        Self { source: Some(source), ..Self::default() }
    }

    pub fn has_source(&self) -> bool {
        self.source.is_some()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// `runtime:data.init {userData?, appVersion?}`: open the database when the app names its data folder (`db:init`),
    /// then answer the data ports natively. `{enabled, reason?, path?}`.
    pub fn init(&self, params: &Value) -> Value {
        let Some(source) = &self.source else {
            return json!({ "enabled": false, "reason": "The sidecar has no app database." });
        };
        let mut path = Value::Null;
        if let Some(user_data) = params.get("userData").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let mut init = Map::new();
            init.insert("userData".into(), json!(user_data));
            if let Some(version) = params.get("appVersion").and_then(Value::as_str) {
                init.insert("appVersion".into(), json!(version));
            }
            match source.call("db:init", &Value::Object(init)) {
                Ok(reply) => path = reply.get("path").cloned().unwrap_or(Value::Null),
                Err((_, message)) => {
                    self.enabled.store(false, Ordering::SeqCst);
                    return json!({ "enabled": false, "reason": message });
                }
            }
        }
        self.enabled.store(params.get("enabled") != Some(&Value::Bool(false)), Ordering::SeqCst);
        json!({ "enabled": self.enabled(), "path": path })
    }

    /// `runtime:data.status`.
    pub fn status(&self) -> Value {
        json!({
            "database": self.has_source(),
            "enabled": self.enabled(),
            "answered": self.counts.answered.load(Ordering::SeqCst),
            "passed": self.counts.passed.load(Ordering::SeqCst),
            "failed": self.counts.failed.load(Ordering::SeqCst),
            "lastError": self.last_error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        })
    }

    /// `Some` when `name` is a data port and the database answered it.
    pub fn call(&self, name: &str, args: &[Value]) -> Option<PortResult> {
        if !self.enabled() {
            return None;
        }
        let source = self.source.as_ref()?;
        let (_, method, keys) = DATA_PORTS.iter().find(|(port, _, _)| *port == name)?;
        let params: Map<String, Value> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| ((*key).to_string(), args.get(i).cloned().unwrap_or(Value::Null)))
            .collect();
        match source.call(method, &Value::Object(params)) {
            Ok(answer) => {
                self.counts.answered.fetch_add(1, Ordering::SeqCst);
                Some(Ok(answer))
            }
            Err((code, _)) if code == METHOD_NOT_FOUND => {
                self.counts.passed.fetch_add(1, Ordering::SeqCst);
                None
            }
            Err((_, message)) => {
                self.counts.failed.fetch_add(1, Ordering::SeqCst);
                *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{name}: {message}"));
                None
            }
        }
    }
}

#[cfg(feature = "rpc")]
impl DataSource for codebot_db::endpoints::MainDb {
    fn call(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        codebot_db::endpoints::MainDb::call(self, method, params).map_err(|e| (e.code, e.message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake database: the `threads` area is on, `usage` is off; `fail` makes every read fail.
    struct Fake {
        calls: Mutex<Vec<(String, Value)>>,
        fail: bool,
    }

    impl DataSource for Fake {
        fn call(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
            self.calls.lock().unwrap().push((method.to_string(), params.clone()));
            if method.starts_with("db:usage.") {
                return Err((METHOD_NOT_FOUND, format!("{method} is off")));
            }
            if self.fail {
                return Err((-32603, "disk I/O error".to_string()));
            }
            Ok(match method {
                "db:init" => json!({ "path": "/data/codebot.db" }),
                "db:threads.queries.runningTurnIds" => json!({ "a1": ["t1"] }),
                _ => json!(params),
            })
        }
    }

    fn ports(fail: bool) -> (Arc<Fake>, DataPorts) {
        let fake = Arc::new(Fake { calls: Mutex::new(Vec::new()), fail });
        (Arc::clone(&fake), DataPorts::new(fake))
    }

    #[test]
    fn data_ports_wait_for_init_then_read_the_database() {
        let (fake, data) = ports(false);
        assert!(data.call("store.database.readRunningTurnIds", &[]).is_none(), "off until runtime:data.init");
        assert_eq!(
            data.init(&json!({ "userData": "/data", "appVersion": "1.2.3" })),
            json!({ "enabled": true, "path": "/data/codebot.db" })
        );
        assert_eq!(data.call("store.database.readRunningTurnIds", &[]), Some(Ok(json!({ "a1": ["t1"] }))));
        // Positional arguments become the facade's parameter names; a missing one is null.
        assert_eq!(
            data.call("store.database.readConversationRecoveryMessages", &[json!("a1"), json!("th1")]),
            Some(Ok(json!({ "agentId": "a1", "threadId": "th1", "activeTurnId": null })))
        );
        // Not a data port, or a write: the host answers.
        assert!(data.call("store.database.persistConversationChanges", &[json!({})]).is_none());
        assert!(data.call("mailbox.getDelivery", &[json!("d1")]).is_none());
        // Area off: the host answers.
        assert!(data.call("store.database.usage.turnModel", &[json!("a1"), json!("s1"), json!("t1")]).is_none());
        let calls = fake.calls.lock().unwrap().clone();
        assert_eq!(calls[0], ("db:init".to_string(), json!({ "userData": "/data", "appVersion": "1.2.3" })));
        assert_eq!(
            calls.last().unwrap(),
            &("db:usage.turnModel".to_string(), json!({ "agentId": "a1", "sessionId": "s1", "turnId": "t1" }))
        );
        assert_eq!(data.status()["answered"], json!(2));
        assert_eq!(data.status()["passed"], json!(1));
    }

    #[test]
    fn a_failed_read_goes_to_the_host_and_is_counted() {
        let (_, data) = ports(true);
        assert_eq!(data.init(&json!({})), json!({ "enabled": true, "path": null }));
        assert!(data.call("store.database.listProviderSessions", &[json!("th1")]).is_none());
        let status = data.status();
        assert_eq!(status["failed"], json!(1));
        assert_eq!(status["lastError"], json!("store.database.listProviderSessions: disk I/O error"));
        // A failed `db:init` leaves the ports off.
        assert_eq!(data.init(&json!({ "userData": "/data" }))["enabled"], json!(false));
        assert!(!data.enabled());
    }

    #[test]
    fn without_a_database_nothing_is_native() {
        let data = DataPorts::none();
        assert_eq!(data.init(&json!({ "userData": "/data" }))["enabled"], json!(false));
        assert!(data.call("store.database.readRunningTurnIds", &[]).is_none());
        assert_eq!(data.status()["database"], json!(false));
    }

    #[test]
    fn every_data_port_is_a_read_the_facade_routes() {
        for (port, method, _) in DATA_PORTS {
            assert!(port.starts_with("store.database."), "{port}");
            assert!(method.starts_with("db:threads.") || method.starts_with("db:usage."), "{method}");
            for write in ["persist", "deactivate", "record", "bind", "delete"] {
                assert!(!port.to_lowercase().contains(write), "{port} writes");
            }
        }
    }
}
