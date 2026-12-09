//! Agent waits (`agent-waits/agent-wait-store.ts`, table `agent_waits`), behind `CODEBOT_RUST_DB_AGENTSTATE`
//! (`db:agentstate.waits.*`). Row level: TypeScript keeps the tools (`await_event`, `close_wait`, `list_waits`), the id
//! maker and the clock; Rust does the SQL. Every `AgentWait` comes back as the TS shape, keys in the TS order:
//! `id, agentId, note, requestMessageId, requestText, routineId, createdAt, wokenAt, wakeDeliveryId`.
//!
//! Typed use from Rust (the runtime's wait tools):
//! ```ignore
//! let waits = AgentWaitStore::new(&db);
//! waits.open(&OpenWait { agent_id, request_message_id, request_text, note, routine_id }, wait_id, now_iso, AGENT_WAIT_LIMIT)?; // Opened(wait) | Limit
//! waits.list(agent_id)? / get(agent_id, wait_id)? / count(agent_id)? / count_by_agent()? / delete(agent_id, wait_id)?
//! waits.for_routine_run(agent_id, routine_id)? / mark_woken(agent_id, &wait_ids, delivery_id, now_iso)? / woken_by(delivery_id)?
//! ```

use crate::schema::{DbError, Result};
use crate::store::CodeBotDb;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};
use serde_json::{Value, json};

/// `INPUT_LIMITS.agentWaits` (packages/contracts/src/input-limits.ts).
pub const AGENT_WAIT_LIMIT: i64 = 20;

pub struct OpenWait<'a> {
    pub agent_id: &'a str,
    pub request_message_id: &'a str,
    pub request_text: &'a str,
    pub note: &'a str,
    pub routine_id: Option<&'a str>,
}

pub enum OpenOutcome {
    Opened(Value),
    /// The agent already has `limit` open waits (TS `AgentWaitLimitError`).
    Limit,
}

pub struct AgentWaitStore<'a> {
    db: &'a CodeBotDb,
}

/// `toWait`: a column that is not text (or null for the optional ones) fails like `requiredStringColumn`.
fn to_wait(row: &Row) -> rusqlite::Result<std::result::Result<Value, String>> {
    let required = |name: &str| -> rusqlite::Result<std::result::Result<String, String>> {
        Ok(match row.get::<_, Option<String>>(name) {
            Ok(Some(text)) => Ok(text),
            _ => Err(format!("Invalid SQLite column {name}.")),
        })
    };
    let optional = |name: &str| -> rusqlite::Result<std::result::Result<Option<String>, String>> {
        Ok(match row.get::<_, Option<String>>(name) {
            Ok(value) => Ok(value),
            Err(_) => Err(format!("Invalid SQLite column {name}.")),
        })
    };
    macro_rules! take {
        ($e:expr) => {
            match $e? {
                Ok(value) => value,
                Err(message) => return Ok(Err(message)),
            }
        };
    }
    let id = take!(required("wait_id"));
    let agent_id = take!(required("agent_id"));
    let note = take!(required("note"));
    let request = take!(required("request_delivery_id"));
    let request_text = take!(required("request_text"));
    let routine_id = take!(optional("routine_id"));
    let created_at = take!(required("created_at"));
    let woken_at = take!(optional("woken_at"));
    let wake_delivery_id = take!(optional("wake_delivery_id"));
    Ok(Ok(json!({
        "id": id,
        "agentId": agent_id,
        "note": note,
        "requestMessageId": request,
        "requestText": request_text,
        "routineId": routine_id,
        "createdAt": created_at,
        "wokenAt": woken_at,
        "wakeDeliveryId": wake_delivery_id,
    })))
}

fn waits_of(db: &CodeBotDb, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Value>> {
    let mut statement = db.connection().prepare(sql)?;
    let rows = statement
        .query_map(args, to_wait)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|row| row.map_err(DbError::Message))
        .collect()
}

impl<'a> AgentWaitStore<'a> {
    pub fn new(db: &'a CodeBotDb) -> Self {
        Self { db }
    }

    pub fn list(&self, agent_id: &str) -> Result<Vec<Value>> {
        waits_of(
            self.db,
            "SELECT * FROM agent_waits WHERE agent_id = ? ORDER BY created_at, wait_id",
            [agent_id],
        )
    }

    pub fn get(&self, agent_id: &str, wait_id: &str) -> Result<Option<Value>> {
        Ok(waits_of(
            self.db,
            "SELECT * FROM agent_waits WHERE agent_id = ? AND wait_id = ?",
            [agent_id, wait_id],
        )?
        .into_iter()
        .next())
    }

    /// One statement: the insert runs only while the agent has fewer than `limit` waits.
    pub fn open(
        &self,
        input: &OpenWait,
        wait_id: &str,
        now: &str,
        limit: i64,
    ) -> Result<OpenOutcome> {
        let inserted = self.db.connection().execute(
            "INSERT INTO agent_waits (wait_id, agent_id, request_delivery_id, request_text, note, routine_id, created_at)
             SELECT ?, ?, ?, ?, ?, ?, ?
             WHERE (SELECT COUNT(*) FROM agent_waits WHERE agent_id = ?) < ?",
            params![wait_id, input.agent_id, input.request_message_id, input.request_text, input.note, input.routine_id, now, input.agent_id, limit],
        )?;
        if inserted == 0 {
            return Ok(OpenOutcome::Limit);
        }
        let wait = self
            .get(input.agent_id, wait_id)?
            .ok_or_else(|| DbError::Message("The new wait is missing.".into()))?;
        Ok(OpenOutcome::Opened(wait))
    }

    pub fn count(&self, agent_id: &str) -> Result<i64> {
        Ok(self.db.connection().query_row(
            "SELECT COUNT(*) AS waits FROM agent_waits WHERE agent_id = ?",
            [agent_id],
            |r| r.get(0),
        )?)
    }

    /// `[(agentId, waits)]` in the order SQLite gives the groups.
    pub fn count_by_agent(&self) -> Result<Vec<(String, i64)>> {
        let mut statement = self
            .db
            .connection()
            .prepare("SELECT agent_id, COUNT(*) AS waits FROM agent_waits GROUP BY agent_id")?;
        let rows = statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete(&self, agent_id: &str, wait_id: &str) -> Result<bool> {
        Ok(self.db.connection().execute(
            "DELETE FROM agent_waits WHERE agent_id = ? AND wait_id = ?",
            [agent_id, wait_id],
        )? > 0)
    }

    pub fn for_routine_run(&self, agent_id: &str, routine_id: &str) -> Result<Vec<Value>> {
        waits_of(
            self.db,
            "SELECT * FROM agent_waits WHERE agent_id = ? AND (routine_id IS NULL OR routine_id = ?)
           ORDER BY created_at, wait_id",
            [agent_id, routine_id],
        )
    }

    pub fn mark_woken(
        &self,
        agent_id: &str,
        wait_ids: &[String],
        delivery_id: &str,
        now: &str,
    ) -> Result<()> {
        if wait_ids.is_empty() {
            return Ok(());
        }
        let marks = vec!["?"; wait_ids.len()].join(", ");
        let mut args: Vec<&str> = vec![now, delivery_id, agent_id];
        args.extend(wait_ids.iter().map(String::as_str));
        self.db.connection().execute(
            &format!("UPDATE agent_waits SET woken_at = ?, wake_delivery_id = ? WHERE agent_id = ? AND wait_id IN ({marks})"),
            params_from_iter(args),
        )?;
        Ok(())
    }

    pub fn woken_by(&self, delivery_id: &str) -> Result<Vec<Value>> {
        waits_of(
            self.db,
            "SELECT * FROM agent_waits WHERE wake_delivery_id = ? ORDER BY created_at, wait_id",
            [delivery_id],
        )
    }

    /// Whether any wait of the agent is stored (used by `hardDelete` checks and tests).
    pub fn exists(&self, wait_id: &str) -> Result<bool> {
        Ok(self
            .db
            .connection()
            .query_row(
                "SELECT 1 FROM agent_waits WHERE wait_id = ?",
                [wait_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }
}

fn s<'a>(input: &'a Value, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `db:agentstate.waits.<op>`.
pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    let store = AgentWaitStore::new(db);
    match op {
        "list" => Ok(Value::Array(store.list(s(input, "agentId"))?)),
        "get" => Ok(store
            .get(s(input, "agentId"), s(input, "waitId"))?
            .unwrap_or(Value::Null)),
        "open" => {
            let routine = input.get("routineId").and_then(Value::as_str);
            let limit = input
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(AGENT_WAIT_LIMIT);
            let open = OpenWait {
                agent_id: s(input, "agentId"),
                request_message_id: s(input, "requestMessageId"),
                request_text: s(input, "requestText"),
                note: s(input, "note"),
                routine_id: routine,
            };
            Ok(
                match store.open(&open, s(input, "waitId"), s(input, "now"), limit)? {
                    OpenOutcome::Opened(wait) => json!({ "status": "ok", "wait": wait }),
                    OpenOutcome::Limit => json!({ "status": "limit" }),
                },
            )
        }
        "count" => Ok(json!(store.count(s(input, "agentId"))?)),
        "countByAgent" => Ok(Value::Array(
            store
                .count_by_agent()?
                .into_iter()
                .map(|(agent, waits)| json!([agent, waits]))
                .collect(),
        )),
        "delete" => Ok(json!(
            store.delete(s(input, "agentId"), s(input, "waitId"))?
        )),
        "forRoutineRun" => Ok(Value::Array(
            store.for_routine_run(s(input, "agentId"), s(input, "routineId"))?,
        )),
        "markWoken" => {
            let ids: Vec<String> = input
                .get("waitIds")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            store.mark_woken(
                s(input, "agentId"),
                &ids,
                s(input, "deliveryId"),
                s(input, "now"),
            )?;
            Ok(Value::Null)
        }
        "wokenBy" => Ok(Value::Array(store.woken_by(s(input, "deliveryId"))?)),
        other => Err(DbError::Message(format!(
            "Unknown method db:agentstate.waits.{other}"
        ))),
    }
}

pub const METHODS: &[&str] = &[
    "list",
    "get",
    "open",
    "count",
    "countByAgent",
    "delete",
    "forRoutineRun",
    "markWoken",
    "wokenBy",
];
