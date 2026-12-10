//! The tool name sets of the router (`codebot-tool-router.ts` and the files it imports).

/// `CODEBOT_BROWSER_NAMESPACE`.
pub const CODEBOT_BROWSER_NAMESPACE: &str = "codebot_browser";

/// `API_KEY_TOOLS`.
pub const API_KEY_TOOLS: [&str; 4] = ["request_api_key", "list_api_keys", "remove_api_key", "save_api_key"];

/// `VAULT_ITEM_TOOLS`.
pub const VAULT_ITEM_TOOLS: [&str; 7] = [
    "list_logins",
    "submit_secret",
    "request_takeover",
    "list_vault_items",
    "request_vault_item",
    "save_vault_item",
    "delete_vault_item",
];

/// `AGENT_MEMORY_TOOLS`.
pub const AGENT_MEMORY_TOOLS: [&str; 5] = ["search_memories", "list_memories", "set_memory_inclusion", "remember", "forget_memory"];

/// `PROFILE_TOOL_NAMES`.
pub const PROFILE_TOOL_NAMES: [&str; 8] = [
    "list_models",
    "read_agent",
    "create_agent",
    "update_profile",
    "update_agents",
    "set_browser_profile",
    "set_commit_co_author",
    "delete_agent",
];

/// `CHANNEL_AGENT_TOOL_NAMES`.
pub const CHANNEL_AGENT_TOOL_NAMES: [&str; 2] = ["create_channel", "update_channel"];

/// `SIDEBAR_TOOL_NAMES`.
pub const SIDEBAR_TOOL_NAMES: [&str; 5] = ["list_sections", "create_section", "rename_section", "delete_section", "assign_agent_section"];

/// `CRM_TOOL_NAMES` (`CRM_TOOL_DEFINITIONS`).
pub const CRM_TOOL_NAMES: [&str; 4] = ["crm_find", "crm_customer", "crm_payments", "crm_propose"];

/// `WORKFLOW_TOOL_NAMES` (`WORKFLOW_TOOL_DEFINITIONS`; `workflow_answer` is `WORKFLOW_ANSWER_TOOL`).
pub const WORKFLOW_TOOL_NAMES: [&str; 6] =
    ["list_workflows", "read_workflow", "edit_workflow", "delete_workflow", "run_workflow", "read_workflow_runs"];

/// `WORKFLOW_CHANGE_TOOL_NAMES`.
pub const WORKFLOW_CHANGE_TOOL_NAMES: [&str; 3] = ["edit_workflow", "delete_workflow", "run_workflow"];

/// `WORKFLOW_ANSWER_TOOL`.
pub const WORKFLOW_ANSWER_TOOL: &str = "workflow_answer";

/// `MCP_SERVER_TOOL_DEFINITIONS` names.
pub const MCP_SERVER_TOOLS: [&str; 5] =
    ["list_mcp_servers", "save_mcp_server", "test_mcp_server", "set_mcp_server_enabled", "remove_mcp_server"];

/// `LOCAL_SKILL_TOOL_DEFINITIONS` names.
pub const LOCAL_SKILL_TOOLS: [&str; 7] = [
    "create_skill",
    "revise_skill",
    "list_local_skills",
    "read_local_skill",
    "install_local_skill",
    "set_skill_enabled",
    "uninstall_skill",
];

/// The tools of `RoutineScheduler.handleTool` (it answers `null` for any other tool).
pub const ROUTINE_TOOLS: [&str; 7] = [
    "list_routines",
    "create_routine",
    "create_webhook_routine",
    "update_webhook_routine",
    "update_routine",
    "delete_routine",
    "test_routine",
];

/// The tools of `handleRoutineFlowTool`.
pub const ROUTINE_FLOW_TOOLS: [&str; 3] = ["list_routine_flows", "connect_routine_agents", "disconnect_routine_agents"];

/// The tools of `AgentWaits.handleTool`.
pub const WAIT_TOOLS: [&str; 3] = ["await_event", "close_wait", "list_waits"];

/// The tools of `AgentTasks.handleTool`.
pub const TASK_TOOLS: [&str; 3] = ["start_task", "message_task", "close_task"];

/// `ROUTINE_NO_UPDATE_TOOL`, `ROUTINE_REPORT_FAILURE_TOOL`.
pub const ROUTINE_NO_UPDATE_TOOL: &str = "routine_no_update";
pub const ROUTINE_REPORT_FAILURE_TOOL: &str = "routine_report_failure";

/// `isMcpServerTool(tool)`.
pub fn is_mcp_server_tool(tool: &str) -> bool {
    MCP_SERVER_TOOLS.contains(&tool)
}

/// `correctableTool` of `handle`.
pub fn correctable_tool(tool: &str) -> bool {
    PROFILE_TOOL_NAMES.contains(&tool)
        || CHANNEL_AGENT_TOOL_NAMES.contains(&tool)
        || SIDEBAR_TOOL_NAMES.contains(&tool)
        || tool.starts_with("channel_")
        || matches!(
            tool,
            "list_channels"
                | "attach_files_to_response"
                | "read_image"
                | "list_library_folders"
                | "organize_library"
                | "send_message"
                | "messaging_post"
                | "web_search"
        )
}
