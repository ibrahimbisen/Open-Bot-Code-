//! `sharedTables` (`src/main/ipc/shared-table-handlers.ts` over `AgentService.listTables` / `deleteTable` and
//! `AgentTables`): the tables of `<codebot root>/Shared/Data/agent-data.db`. Listing fails with "Shared data is
//! unavailable." when the file cannot be read; removing fails with the reason (no such table, a file error).
use super::{AgentGroups, Answer, Failure, Outcome, inputs, json_value, local, local_query};
use codebot_db::agent_tables::AgentTables;
use serde_json::Value;
use std::path::Path;

/// The one `AgentTables` of the app (one call at a time, like the TypeScript schema lock).
pub struct SharedTables(AgentTables);

impl SharedTables {
    pub fn new(shared_root: &Path) -> Self {
        Self(AgentTables::new(shared_root))
    }
}

pub(super) fn answer(groups: &AgentGroups, method: &str, params: &Value) -> Outcome {
    match method {
        "shared:list-tables" => {
            local_query(params)?;
            let tables = groups.tables.0.list_shared().map_err(|error| Failure::tagged(error.0, "AgentTablesError"))?;
            Ok(Answer::value(json_value(serde_json::to_value(tables))?))
        }
        "shared:delete-table" => {
            let name = local(params, inputs::delete_shared_table)?;
            groups.tables.0.remove_as_user(&name).map_err(|error| Failure::tagged(error.0, "AgentTablesError"))?;
            Ok(Answer::value(Value::Null))
        }
        _ => Err(Failure::plain(format!("Unknown shared table channel {method}."))),
    }
}
