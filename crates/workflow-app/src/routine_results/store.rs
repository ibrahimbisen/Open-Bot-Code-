//! `RoutineResultStore` (src/backend/routine-results/routine-result-store.ts): the result destinations of routines and
//! the deliveries of their answers, on `codebot.db` through the catalogue of `codebot_db::routine_extras`.
use crate::db::Database;
use crate::fail::{Failure, Outcome};
use crate::js;
use serde_json::{Value, json};

/// `ROUTINE_RESULT_EXPIRY_MS`.
const EXPIRY_MS: i64 = 24 * 60 * 60 * 1000;
/// `DELIVERY_LIST_LIMIT`.
const DELIVERY_LIST_LIMIT: i64 = 50;

/// `MESSAGING_PLATFORMS`.
pub const MESSAGING_PLATFORMS: &[&str] = &["slack", "discord", "telegram", "whatsapp"];
/// `ROUTINE_RESULT_DELIVERY_STATUSES`.
pub const DELIVERY_STATUSES: &[&str] = &["pending", "sending", "sent", "failed", "uncertain"];
/// `ROUTINE_RESULT_DELIVERY_REASONS`.
pub const DELIVERY_REASONS: &[&str] = &["expired", "connection-gone", "refused", "send-failed", "restart", "stopped"];

/// `RoutineResultOutgoing`.
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    pub run_id: String,
    pub agent_id: String,
    pub destination: Value,
    pub text: String,
    pub attempts: f64,
    pub expires_at: String,
}

/// `RoutineResultPendingRun`.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingRun {
    pub run_id: String,
    pub routine_id: String,
    pub agent_id: String,
    pub routine_name: String,
    pub delivery_id: Option<String>,
    pub ended_at: String,
    pub destination: Value,
}

#[derive(Clone)]
pub struct RoutineResultStore {
    db: Database,
}

/// `String(value)` of a column: text as it is, numbers as JavaScript writes them, `null` as "null".
fn string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        Value::Number(number) => number.as_f64().map_or_else(|| number.to_string(), js_number_text),
        other => other.to_string(),
    }
}

fn js_number_text(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e21 { format!("{}", number as i64) } else { number.to_string() }
}

/// `nullableString`.
fn nullable_string(value: &Value) -> Option<String> {
    if value.is_null() { None } else { Some(string(value)) }
}

/// `expiry(now)`.
fn expiry(now: &str) -> String {
    let at = codebot_db::schema::parse_iso_millis(now).unwrap_or_else(js::now_ms);
    js::iso(at + EXPIRY_MS)
}

/// `toDestination(row)`.
pub fn to_destination(row: &Value) -> Value {
    let platform = row["platform"].as_str().filter(|platform| MESSAGING_PLATFORMS.contains(platform)).unwrap_or("slack");
    json!({
        "connectionId": string(&row["connection_id"]),
        "platform": platform,
        "connectionName": string(&row["connection_name"]),
        "placeId": string(&row["place_id"]),
        "placeName": string(&row["place_name"]),
    })
}

/// `toDelivery(row)`.
fn to_delivery(row: &Value) -> Value {
    let status = row["status"].as_str().filter(|status| DELIVERY_STATUSES.contains(status)).unwrap_or("failed");
    let reason = row["reason"].as_str().filter(|reason| DELIVERY_REASONS.contains(reason));
    json!({
        "runId": string(&row["run_id"]),
        "status": status,
        "reason": reason,
        "attempts": crate::js::number(row["attempts"].as_f64().unwrap_or(f64::NAN)),
        "destination": to_destination(row),
        "updatedAt": string(&row["updated_at"]),
        "sentAt": nullable_string(&row["sent_at"]),
    })
}

impl RoutineResultStore {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    fn q(&self, op: &str, args: Vec<Value>) -> Outcome<Value> {
        self.db.run(|db| {
            codebot_db::routine_extras::call(db, "q", &json!({ "op": op, "args": args })).map_err(Failure::from)
        })
    }

    fn rows(&self, op: &str, args: Vec<Value>) -> Outcome<Vec<Value>> {
        Ok(self.q(op, args)?.as_array().cloned().unwrap_or_default())
    }

    fn row(&self, op: &str, args: Vec<Value>) -> Outcome<Option<Value>> {
        Ok(Some(self.q(op, args)?).filter(|row| !row.is_null()))
    }

    fn changes(&self, op: &str, args: Vec<Value>) -> Outcome<u64> {
        Ok(self.q(op, args)?.as_u64().unwrap_or(0))
    }

    /// `routineOwner(routineId)`.
    pub fn routine_owner(&self, routine_id: &str) -> Outcome<Option<String>> {
        Ok(self.row("routineOwner", vec![json!(routine_id)])?.map(|row| string(&row["agent_id"])))
    }

    /// `destination(routineId)`.
    pub fn destination(&self, routine_id: &str) -> Outcome<Option<Value>> {
        Ok(self.row("rDestination", vec![json!(routine_id)])?.map(|row| to_destination(&row)))
    }

    /// `setDestination(routineId, destination, now)`.
    pub fn set_destination(&self, routine_id: &str, destination: Option<&Value>, now: &str) -> Outcome<Option<Value>> {
        let Some(destination) = destination else {
            self.db.run(|db| {
                codebot_db::routine_extras::call(db, "clearDestination", &json!({ "routineId": routine_id, "now": now }))
                    .map_err(Failure::from)
            })?;
            return Ok(None);
        };
        self.q(
            "rUpsertDestination",
            vec![
                json!(routine_id),
                destination["connectionId"].clone(),
                destination["platform"].clone(),
                destination["connectionName"].clone(),
                destination["placeId"].clone(),
                destination["placeName"].clone(),
                json!(now),
            ],
        )?;
        self.destination(routine_id)
    }

    /// `runsWithoutDelivery(since)`.
    pub fn runs_without_delivery(&self, since: &str) -> Outcome<Vec<PendingRun>> {
        Ok(self
            .rows("rRunsWithoutDelivery", vec![json!(since)])?
            .iter()
            .map(|row| PendingRun {
                run_id: string(&row["run_id"]),
                routine_id: string(&row["routine_id"]),
                agent_id: string(&row["agent_id"]),
                routine_name: string(&row["routine_name"]),
                delivery_id: nullable_string(&row["delivery_id"]),
                ended_at: string(&row["run_updated_at"]),
                destination: to_destination(row),
            })
            .collect())
    }

    /// `createDelivery(run, text, now)`.
    pub fn create_delivery(&self, run: &PendingRun, text: Option<&str>, now: &str) -> Outcome<()> {
        let destination = &run.destination;
        let pending = text.is_some();
        self.q(
            "rCreateDelivery",
            vec![
                json!(run.run_id),
                json!(run.routine_id),
                json!(run.agent_id),
                destination["connectionId"].clone(),
                destination["platform"].clone(),
                destination["connectionName"].clone(),
                destination["placeId"].clone(),
                destination["placeName"].clone(),
                json!(text),
                json!(if pending { "pending" } else { "quiet" }),
                if pending { json!(now) } else { Value::Null },
                if pending { json!(expiry(now)) } else { Value::Null },
                json!(now),
                json!(now),
            ],
        )?;
        Ok(())
    }

    /// `due(now)`.
    pub fn due(&self, now: &str) -> Outcome<Vec<Outgoing>> {
        Ok(self
            .rows("rDue", vec![json!(now)])?
            .iter()
            .map(|row| Outgoing {
                run_id: string(&row["run_id"]),
                agent_id: string(&row["agent_id"]),
                destination: to_destination(row),
                text: string(&row["text"]),
                attempts: row["attempts"].as_f64().unwrap_or(f64::NAN),
                expires_at: string(&row["expires_at"]),
            })
            .collect())
    }

    /// `nextAttemptAt()`.
    pub fn next_attempt_at(&self) -> Outcome<Option<String>> {
        Ok(self.row("rNextAttemptAt", Vec::new())?.and_then(|row| nullable_string(&row["next"])))
    }

    /// `claim(runId, now)`.
    pub fn claim(&self, run_id: &str, now: &str) -> Outcome<bool> {
        Ok(self.changes("rClaim", vec![json!(now), json!(run_id)])? > 0)
    }

    /// `markSent(runId, now)`.
    pub fn mark_sent(&self, run_id: &str, now: &str) -> Outcome<()> {
        self.changes("rMarkSent", vec![json!(now), json!(now), json!(run_id)]).map(drop)
    }

    /// `retryAt(runId, nextAttemptAt, now)`.
    pub fn retry_at(&self, run_id: &str, next_attempt_at: &str, now: &str) -> Outcome<()> {
        self.changes("rRetryAt", vec![json!(next_attempt_at), json!(now), json!(run_id)]).map(drop)
    }

    /// `end(runId, status, reason, now)`.
    pub fn end(&self, run_id: &str, status: &str, reason: &str, now: &str) -> Outcome<()> {
        self.changes("rEnd", vec![json!(status), json!(reason), json!(now), json!(run_id)]).map(drop)
    }

    /// `interruptSending(now)`: the agents of the deliveries that were being sent.
    pub fn interrupt_sending(&self, now: &str) -> Outcome<Vec<String>> {
        let agents = self.rows("rSendingAgents", Vec::new())?.iter().map(|row| string(&row["agent_id"])).collect();
        self.changes("rInterruptSending", vec![json!(now)])?;
        Ok(agents)
    }

    /// `deliveries(routineId)`.
    pub fn deliveries(&self, routine_id: &str) -> Outcome<Vec<Value>> {
        Ok(self.rows("rDeliveries", vec![json!(routine_id), json!(DELIVERY_LIST_LIMIT)])?.iter().map(to_delivery).collect())
    }

    /// `deliveryOwner(runId)`.
    pub fn delivery_owner(&self, run_id: &str) -> Outcome<Option<String>> {
        Ok(self.row("rDeliveryOwner", vec![json!(run_id)])?.map(|row| string(&row["agent_id"])))
    }

    /// `resend(runId, now)`.
    pub fn resend(&self, run_id: &str, now: &str) -> Outcome<bool> {
        Ok(self.changes("rResend", vec![json!(now), json!(expiry(now)), json!(now), json!(run_id)])? > 0)
    }
}
