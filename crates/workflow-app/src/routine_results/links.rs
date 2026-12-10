//! [`ResultLinks`] of the app: the messaging connections from `codebot.db` (`MessagingStore.connections`), the
//! messaging outbound when its owner gives one ([`Outbound`]; without it a post answers `not-running` and a place list
//! fails, as `MessagingThreads` does while messaging is not running), and the mailbox, the turn answers and the
//! `routines-changed` event from the agent service of `codebot_app_services`.
use super::{Posted, ResultLinks, RunTurns};
use crate::db::{Database, optional_string, required_number, required_string, text};
use crate::fail::{Failure, Outcome};
use crate::js;
use codebot_app_services::AppServices;
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};

/// `MESSAGING_LIMITS.name`.
const NAME_LIMIT: usize = 256;

/// The running messaging service (`MessagingThreads`' outbound): the places of a connection and the posting of an
/// answer.
pub trait Outbound: Send + Sync {
    /// `outbound.places(connectionId)`: `(id, name)` of each place, or an error (`MESSAGING_NOT_RUNNING`, a timeout).
    fn places(&self, connection_id: &str) -> Result<Vec<(String, String)>, String>;
    /// `outbound.post(connectionId, { platformChannelId: placeId, replyThreadId: null }, markdown, [])`.
    fn post(&self, connection_id: &str, place_id: &str, markdown: &str) -> Posted;
}

pub struct AppLinks {
    db: Database,
    services: AppServices,
    emit: crate::Emit,
    runtime: tokio::runtime::Handle,
    outbound: RwLock<Option<Arc<dyn Outbound>>>,
}

/// `MessagingConnectionRecord` (the fields used here).
struct Connection {
    connection_id: String,
    platform: String,
    workspace_name: String,
    enabled: bool,
}

/// `decodeConnection(row)`: a row of another platform is left out.
fn decode_connection(row: &Value) -> Outcome<Option<Connection>> {
    let platform = required_string(row, "platform")?;
    if !super::store::MESSAGING_PLATFORMS.contains(&platform.as_str()) {
        return Ok(None);
    }
    let connection = Connection {
        connection_id: required_string(row, "connection_id")?,
        platform,
        workspace_name: {
            required_string(row, "workspace_id")?;
            required_string(row, "workspace_name")?
        },
        enabled: required_number(row, "enabled")? == 1.0,
    };
    for key in ["bot_user_id", "app_id", "orchestrator_agent_id", "last_error_code"] {
        optional_string(row, key)?;
    }
    Ok(Some(connection))
}

impl AppLinks {
    /// Must be called inside a tokio runtime. `emit` sends `agent:event` to the app windows while the agent service
    /// is not there to send it.
    pub fn new(db: Database, services: AppServices, emit: crate::Emit) -> Self {
        Self { db, services, emit, runtime: tokio::runtime::Handle::current(), outbound: RwLock::new(None) }
    }

    /// Gives the running messaging outbound (its owner, once messaging runs).
    pub fn set_outbound(&self, outbound: Option<Arc<dyn Outbound>>) {
        *self.outbound.write().unwrap_or_else(std::sync::PoisonError::into_inner) = outbound;
    }

    fn outbound(&self) -> Option<Arc<dyn Outbound>> {
        self.outbound.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn record(&self, connection_id: &str) -> Outcome<Option<Connection>> {
        let row = self.db.get(
            "SELECT * FROM projection_messaging_connections WHERE connection_id = ?",
            vec![text(connection_id)],
        )?;
        match row {
            Some(row) => decode_connection(&row),
            None => Ok(None),
        }
    }

    fn records(&self) -> Outcome<Vec<Connection>> {
        let rows = self.db.all("SELECT * FROM projection_messaging_connections ORDER BY created_at", Vec::new())?;
        let mut out = Vec::new();
        for row in &rows {
            out.extend(decode_connection(row)?);
        }
        Ok(out)
    }
}

impl ResultLinks for AppLinks {
    fn connection(&self, connection_id: &str) -> Outcome<Option<(String, String)>> {
        Ok(self
            .record(connection_id)?
            .filter(|record| record.enabled)
            .map(|record| (record.platform, record.workspace_name)))
    }

    fn options(&self) -> Vec<Value> {
        let records = match self.records() {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(message = %error.message, "the messaging connections could not be read");
                return Vec::new();
            }
        };
        let outbound = self.outbound();
        records
            .into_iter()
            .filter(|record| record.enabled)
            .map(|record| {
                let answer = match &outbound {
                    Some(outbound) => outbound.places(&record.connection_id),
                    None => Err("not-running".to_owned()),
                };
                let failed = answer.is_err();
                let places: Vec<Value> = answer
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, name)| json!({ "id": id, "name": js::slice(&name, 0, NAME_LIMIT) }))
                    .collect();
                json!({
                    "connectionId": record.connection_id,
                    "platform": record.platform,
                    "connectionName": js::slice(&record.workspace_name, 0, NAME_LIMIT),
                    "places": places,
                    "placesFailed": failed,
                })
            })
            .collect()
    }

    fn post(&self, connection_id: &str, place_id: &str, markdown: &str) -> Posted {
        match self.record(connection_id) {
            Ok(Some(record)) if record.enabled => {}
            Ok(_) => return Posted::Failed("gone".to_owned()),
            Err(error) => {
                tracing::warn!(message = %error.message, "the messaging connection could not be read");
                return Posted::Failed("unknown".to_owned());
            }
        }
        match self.outbound() {
            Some(outbound) => outbound.post(connection_id, place_id, markdown),
            None => Posted::Failed("not-running".to_owned()),
        }
    }

    fn run_turns(&self, delivery_id: &str) -> Outcome<Option<RunTurns>> {
        let agents = self.services.agents();
        let found = self.runtime.block_on(agents.routine_run_turns(delivery_id)).map_err(Failure::from)?;
        Ok(found.map(|turns| RunTurns {
            turn_ids: turns["turnIds"]
                .as_array()
                .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
            waiting: turns["waiting"] == true,
        }))
    }

    fn turn_answer(&self, agent_id: &str, turn_id: &str) -> Outcome<Option<String>> {
        let agents = self.services.agents();
        self.runtime.block_on(agents.turn_answer(agent_id, turn_id)).map_err(Failure::from)
    }

    fn changed(&self, agent_ids: &[String]) {
        let agents = self.services.agents();
        for agent_id in agent_ids {
            let event = json!({ "type": "routines-changed", "agentId": agent_id });
            if !agents.emit_event(event.clone(), None) {
                (self.emit)("agent:event", json!({ "serverId": "local", "event": event }));
            }
        }
    }
}
