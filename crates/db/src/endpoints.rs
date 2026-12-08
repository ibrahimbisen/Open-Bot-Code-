//! The `db:*` endpoint set: JSON in, JSON out, no transport. `codebot-core` registers every name in
//! `METHODS` and calls `MainDb::call` on a blocking thread; the TypeScript facade
//! (`src/main/rust-bridge/db-main.ts`) sits on the other side.
//!
//! One connection, one writer: `MainDb` holds the only `CodeBotDb` of the process behind a mutex, opened
//! lazily by the first call (or by `db:init`) with the pre-upgrade backup. Agents, payloads and every other
//! value TypeScript needs byte-exact travel as JSON text inside the params (see `roster.rs`).

use crate::memory::{AgentMemoryStore, SelectionChange};
use crate::roster::AgentRoster;
use crate::schema::DbError;
use crate::store::CodeBotDb;
use crate::usage::{AgentUsage, SkillLoadSample};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

pub const METHODS: &[&str] = &[
    "db:init",
    "db:memory.list",
    "db:memory.get",
    "db:memory.count",
    "db:memory.createManual",
    "db:memory.updateManual",
    "db:memory.saveAutomatic",
    "db:memory.delete",
    "db:memory.clear",
    "db:memory.duplicate",
    "db:memory.listForSites",
    "db:memory.listSelections",
    "db:memory.selectionState",
    "db:memory.setInclusions",
    "db:memory.search",
    "db:memory.listPage",
    "db:roster.list",
    "db:roster.get",
    "db:roster.unclaimedThreads",
    "db:roster.latest",
    "db:roster.replace",
    "db:usage.collectionStartedAt",
    "db:usage.reroute",
    "db:usage.turnModel",
    "db:usage.startTurn",
    "db:usage.recordSkillLoad",
    "db:usage.readTurn",
];

pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL: i64 = -32603;
pub const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone)]
pub struct EndpointError {
    pub code: i64,
    pub message: String,
    /// The memory selection code (`budget`, `conflict`, `user-controlled`, `query`, `missing`) when there is one.
    pub reason: Option<String>,
}

impl EndpointError {
    fn invalid(message: impl Into<String>) -> Self {
        Self { code: INVALID_PARAMS, message: message.into(), reason: None }
    }
}

impl From<DbError> for EndpointError {
    fn from(error: DbError) -> Self {
        match &error {
            DbError::Memory { code, message } => {
                Self { code: INTERNAL, message: message.clone(), reason: Some((*code).to_string()) }
            }
            other => Self { code: INTERNAL, message: other.to_string(), reason: None },
        }
    }
}

type Reply = Result<Value, EndpointError>;

/// `Some(None)` = JSON null, `None` = field absent.
fn double_option<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn params<T: DeserializeOwned>(value: &Value) -> Result<T, EndpointError> {
    serde_json::from_value(value.clone()).map_err(|e| EndpointError::invalid(format!("Invalid params: {e}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    agent_id: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentMemory {
    agent_id: String,
    memory_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Init {
    #[serde(default)]
    user_data: Option<String>,
    #[serde(default)]
    app_version: Option<String>,
}

pub struct MainDb {
    default_user_data: Option<PathBuf>,
    db: Mutex<Option<CodeBotDb>>,
}

impl MainDb {
    /// `default_user_data` is the app data folder when `db:init` does not carry one (`CODEBOT_USER_DATA`).
    pub fn new(default_user_data: Option<PathBuf>) -> Self {
        Self { default_user_data, db: Mutex::new(None) }
    }

    pub fn from_env() -> Self {
        Self::new(std::env::var_os("CODEBOT_USER_DATA").filter(|v| !v.is_empty()).map(PathBuf::from))
    }

    fn init(&self, user_data: Option<String>, app_version: Option<String>) -> Reply {
        let mut slot = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let folder = user_data
                .map(PathBuf::from)
                .or_else(|| self.default_user_data.clone())
                .ok_or_else(|| EndpointError::invalid("No app data folder: set CODEBOT_USER_DATA or send userData."))?;
            let version = app_version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
            *slot = Some(CodeBotDb::open_for_app(&folder, &version)?);
        }
        let path = slot.as_ref().map(|db| db.path.display().to_string()).unwrap_or_default();
        Ok(json!({ "path": path }))
    }

    /// Runs `work` on the open connection (tests and tools; `None` before the first call opened it).
    pub fn with_db<T>(&self, work: impl FnOnce(&CodeBotDb) -> T) -> Option<T> {
        let slot = self.db.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().map(work)
    }

    pub fn call(&self, method: &str, input: &Value) -> Reply {
        if method == "db:init" {
            let init: Init = params(input)?;
            return self.init(init.user_data, init.app_version);
        }
        if !METHODS.contains(&method) {
            return Err(EndpointError { code: METHOD_NOT_FOUND, message: format!("Unknown method {method}"), reason: None });
        }
        self.init(None, None)?;
        let slot = self.db.lock().unwrap_or_else(|e| e.into_inner());
        let db = slot.as_ref().ok_or_else(|| EndpointError::invalid("The database is not open."))?;
        let name = method.strip_prefix("db:").unwrap_or(method);
        match name.split_once('.') {
            Some(("memory", op)) => memory_call(db, op, input),
            Some(("roster", op)) => roster_call(db, op, input),
            Some(("usage", op)) => usage_call(db, op, input),
            _ => Err(EndpointError { code: METHOD_NOT_FOUND, message: format!("Unknown method {method}"), reason: None }),
        }
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> Reply {
    serde_json::to_value(value).map_err(|e| EndpointError { code: INTERNAL, message: e.to_string(), reason: None })
}

fn memory_call(db: &CodeBotDb, op: &str, input: &Value) -> Reply {
    let limit_of = |p: &Agent| p.limit;
    match op {
        "list" | "count" | "clear" | "listSelections" | "selectionState" => {
            let p: Agent = params(input)?;
            let store = store(db, limit_of(&p));
            match op {
                "list" => to_json(&store.list(&p.agent_id)?),
                "count" => Ok(json!(store.count(&p.agent_id)?)),
                "clear" => Ok(json!(store.clear(&p.agent_id)?)),
                "listSelections" => to_json(&store.list_selections(&p.agent_id)?),
                _ => to_json(&store.selection_state(&p.agent_id)?),
            }
        }
        "get" => {
            let p: AgentMemory = params(input)?;
            to_json(&store(db, None).get(&p.agent_id, &p.memory_id)?)
        }
        "createManual" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                text: String,
                #[serde(default)]
                limit: Option<usize>,
            }
            let p: P = params(input)?;
            to_json(&store(db, p.limit).create_manual(&p.agent_id, &p.text)?)
        }
        "updateManual" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                memory_id: String,
                text: String,
                #[serde(default)]
                limit: Option<usize>,
            }
            let p: P = params(input)?;
            to_json(&store(db, p.limit).update_manual(&p.agent_id, &p.memory_id, &p.text)?)
        }
        "saveAutomatic" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                #[serde(default)]
                memory_id: Option<String>,
                text: String,
                source_turn_id: String,
                #[serde(default, deserialize_with = "double_option")]
                expected_updated_at: Option<Option<String>>,
                #[serde(default)]
                expected_selection_revision: Option<i64>,
                #[serde(default, deserialize_with = "double_option")]
                site: Option<Option<String>>,
                #[serde(default)]
                limit: Option<usize>,
            }
            let p: P = params(input)?;
            let saved = store(db, p.limit).save_automatic(
                &p.agent_id,
                p.memory_id.as_deref(),
                &p.text,
                &p.source_turn_id,
                p.expected_updated_at.as_ref().map(|o| o.as_deref()),
                p.expected_selection_revision,
                p.site.as_ref().map(|o| o.as_deref()),
            )?;
            to_json(&saved)
        }
        "delete" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                memory_id: String,
                #[serde(default, deserialize_with = "double_option")]
                expected_updated_at: Option<Option<String>>,
            }
            let p: P = params(input)?;
            Ok(json!(store(db, None).delete(&p.agent_id, &p.memory_id, p.expected_updated_at.as_ref().map(|o| o.as_deref()))?))
        }
        "duplicate" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                source_agent_id: String,
                target_agent_id: String,
            }
            let p: P = params(input)?;
            to_json(&store(db, None).duplicate(&p.source_agent_id, &p.target_agent_id)?)
        }
        "listForSites" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                sites: Vec<String>,
                limit: usize,
            }
            let p: P = params(input)?;
            to_json(&store(db, None).list_for_sites(&p.agent_id, &p.sites, p.limit)?)
        }
        "setInclusions" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Change {
                memory_id: String,
                inclusion: String,
                expected_revision: i64,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                changes: Vec<Change>,
                actor: String,
            }
            let p: P = params(input)?;
            if p.actor != "user" && p.actor != "agent" {
                return Err(EndpointError::invalid("actor must be user or agent."));
            }
            let changes: Vec<SelectionChange> = p
                .changes
                .into_iter()
                .map(|c| SelectionChange { memory_id: c.memory_id, inclusion: c.inclusion, expected_revision: c.expected_revision })
                .collect();
            to_json(&store(db, None).set_inclusions(&p.agent_id, &changes, p.actor == "user")?)
        }
        "search" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                query: String,
                #[serde(default = "default_search_limit")]
                limit: usize,
            }
            let p: P = params(input)?;
            to_json(&store(db, None).search(&p.agent_id, &p.query, p.limit)?)
        }
        "listPage" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                #[serde(default)]
                after: Option<String>,
            }
            let p: P = params(input)?;
            to_json(&store(db, None).list_page(&p.agent_id, p.after.as_deref())?)
        }
        _ => Err(EndpointError { code: METHOD_NOT_FOUND, message: format!("Unknown method db:memory.{op}"), reason: None }),
    }
}

fn default_search_limit() -> usize {
    5
}

fn store(db: &CodeBotDb, limit: Option<usize>) -> AgentMemoryStore<'_> {
    match limit {
        Some(limit) => AgentMemoryStore::with_limit(db, limit),
        None => AgentMemoryStore::new(db),
    }
}

fn roster_call(db: &CodeBotDb, op: &str, input: &Value) -> Reply {
    let roster = AgentRoster::new(db);
    match op {
        // Agents come back as JSON text so the TypeScript side parses the exact stored bytes.
        "list" => Ok(json!({ "agentsJson": roster.list_agents()? })),
        "latest" => Ok(json!({ "agentsJson": roster.latest_roster_agents()? })),
        "get" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
            }
            let p: P = params(input)?;
            Ok(json!({ "agentJson": roster.get_agent(&p.agent_id)? }))
        }
        "unclaimedThreads" => to_json(&roster.unclaimed_threads()?),
        "replace" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                command_id: String,
                agents_json: Vec<String>,
                event_type: String,
                payload_json: String,
            }
            let p: P = params(input)?;
            roster.replace_agents(&p.command_id, &p.agents_json, &p.event_type, &p.payload_json)?;
            Ok(Value::Null)
        }
        _ => Err(EndpointError { code: METHOD_NOT_FOUND, message: format!("Unknown method db:roster.{op}"), reason: None }),
    }
}

fn usage_call(db: &CodeBotDb, op: &str, input: &Value) -> Reply {
    let usage = AgentUsage::new(db);
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Turn {
        agent_id: String,
        session_id: String,
        turn_id: String,
        #[serde(default)]
        provider: String,
        #[serde(default)]
        model: String,
    }
    match op {
        "collectionStartedAt" => Ok(json!(usage.collection_started_at()?)),
        "reroute" => {
            let p: Turn = params(input)?;
            usage.reroute(&p.agent_id, &p.session_id, &p.turn_id, &p.model)?;
            Ok(Value::Null)
        }
        "turnModel" => {
            let p: Turn = params(input)?;
            Ok(json!(usage.turn_model(&p.agent_id, &p.session_id, &p.turn_id)?))
        }
        "startTurn" => {
            let p: Turn = params(input)?;
            usage.start_turn(&p.agent_id, &p.session_id, &p.turn_id, &p.provider, &p.model)?;
            Ok(Value::Null)
        }
        "recordSkillLoad" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                session_id: String,
                turn_id: String,
                item_id: String,
                provider: String,
                model: String,
                skill: String,
                tokens: Option<i64>,
                cost: Option<f64>,
                occurred_at: String,
            }
            let p: P = params(input)?;
            usage.record_skill_load(&SkillLoadSample {
                agent_id: p.agent_id,
                session_id: p.session_id,
                turn_id: p.turn_id,
                item_id: p.item_id,
                provider: p.provider,
                model: p.model,
                skill: p.skill,
                tokens: p.tokens,
                cost: p.cost,
                occurred_at: p.occurred_at,
            })?;
            Ok(Value::Null)
        }
        "readTurn" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct P {
                agent_id: String,
                turn_id: String,
                since: String,
            }
            let p: P = params(input)?;
            to_json(&usage.read_turn(&p.agent_id, &p.turn_id, &p.since)?)
        }
        _ => Err(EndpointError { code: METHOD_NOT_FOUND, message: format!("Unknown method db:usage.{op}"), reason: None }),
    }
}
