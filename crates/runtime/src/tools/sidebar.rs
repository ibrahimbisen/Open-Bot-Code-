//! The sidebar section tools (`list_sections`, `create_section`, `rename_section`, `delete_section`,
//! `assign_agent_section`) of `agent/sidebar-tools.ts`.

use super::router::{Ctx, Handler};
use super::zod::S;
use super::{HandlerResult, ToolCall, ToolError, tool_failure, tool_result};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const SIDEBAR_TOOL_NAMES: [&str; 5] = [
    "list_sections",
    "create_section",
    "rename_section",
    "delete_section",
    "assign_agent_section",
];

/// The sidebar layout store (`AgentSidebar`).
pub trait AgentSidebar {
    /// `getSnapshot()`: `{ sections: [{ id, ... }], ... }` as the TypeScript store returns it.
    fn snapshot(&mut self) -> Value;
    /// `mutate(action, knownIds)`: the new layout, or the message of the failure.
    fn mutate(&mut self, action: &Value, known_ids: &BTreeSet<String>) -> Result<Value, String>;
}

fn section_id() -> S {
    S::bounded(1, 128)
}

fn name() -> S {
    S::trimmed(1, 40)
}

fn parse(schema: S, args: &Value) -> Result<Value, ToolError> {
    schema.safe_parse(Some(args)).map_err(ToolError::Invalid)
}

/// `handleSidebarTool(tool, args, sidebar, agentIds, channelIds)`: `Ok(None)` for another tool.
pub fn handle_sidebar_tool(
    tool: &str,
    args: &Value,
    sidebar: Option<&mut dyn AgentSidebar>,
    agent_ids: &dyn Fn() -> BTreeSet<String>,
    channel_ids: &dyn Fn() -> BTreeSet<String>,
) -> HandlerResult {
    let action: Option<Value> = match tool {
        "list_sections" => None,
        "create_section" => {
            let input = parse(S::strict(vec![("name", name())]), args)?;
            Some(json!({ "type": "create", "name": input["name"] }))
        }
        "rename_section" => {
            let input = parse(
                S::strict(vec![("sectionId", section_id()), ("name", name())]),
                args,
            )?;
            Some(
                json!({ "type": "rename", "sectionId": input["sectionId"], "name": input["name"] }),
            )
        }
        "delete_section" => {
            let input = parse(S::strict(vec![("sectionId", section_id())]), args)?;
            Some(json!({ "type": "delete", "sectionId": input["sectionId"] }))
        }
        "assign_agent_section" => {
            let input = parse(
                S::strict(vec![
                    ("agentId", S::bounded(1, 128)),
                    ("sectionId", section_id().nullable()),
                ]),
                args,
            )?;
            let agent_id = input["agentId"].as_str().unwrap_or_default();
            if !agent_ids().contains(agent_id) && !channel_ids().contains(agent_id) {
                return Ok(Some(tool_failure(
                    "Unknown agent or channel. Use an id from codebot.list_agents or codebot.list_channels.",
                )));
            }
            Some(
                json!({ "type": "assign", "agentId": input["agentId"], "sectionId": input["sectionId"] }),
            )
        }
        _ => return Ok(None),
    };
    let Some(sidebar) = sidebar else {
        return Err(ToolError::failed("Sidebar sections are unavailable."));
    };
    let target = action
        .as_ref()
        .and_then(|a| a.get("sectionId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(target) = &target {
        let known = sidebar.snapshot()["sections"]
            .as_array()
            .is_some_and(|s| s.iter().any(|x| x["id"].as_str() == Some(target)));
        if !known {
            return Ok(Some(tool_failure(&format!(
                "Unknown sidebar section \"{target}\". Use a sectionId from codebot.list_sections, not a section name."
            ))));
        }
    }
    let layout = match &action {
        Some(action) => {
            let mut ids = agent_ids();
            ids.extend(channel_ids());
            sidebar.mutate(action, &ids).map_err(ToolError::Failed)?
        }
        None => sidebar.snapshot(),
    };
    Ok(Some(tool_result(&layout)))
}

/// The router handler of the sidebar tools.
pub struct SidebarTools<S: AgentSidebar> {
    pub sidebar: Option<S>,
    pub agent_ids: Box<dyn Fn() -> BTreeSet<String> + Send>,
    pub channel_ids: Box<dyn Fn() -> BTreeSet<String> + Send>,
}

impl<S: AgentSidebar> Handler for SidebarTools<S> {
    fn tools(&self) -> Vec<String> {
        SIDEBAR_TOOL_NAMES.iter().map(|t| t.to_string()).collect()
    }

    fn handle(&mut self, call: &ToolCall, _ctx: &Ctx<'_>) -> HandlerResult {
        let sidebar = self.sidebar.as_mut().map(|s| s as &mut dyn AgentSidebar);
        handle_sidebar_tool(
            &call.tool,
            call.args(),
            sidebar,
            &*self.agent_ids,
            &*self.channel_ids,
        )
    }
}
