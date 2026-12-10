//! The value checks of `packages/contracts` that these channels use (`ipc-projects.ts`, `ipc-agent-identity.ts`,
//! `ipc-agent-status.ts`, `agent-providers.ts`, `ipc-agent-folders.ts`, `input-limits.ts`).
use crate::js::{bounded, identifier, len};
use serde_json::Value;

/// `INPUT_LIMITS`.
pub mod limits {
    pub const IDENTIFIER: usize = 128;
    pub const PATH: usize = 4_096;
    pub const AGENTS: usize = 100;
    pub const AGENT_NAME: usize = 80;
    pub const AGENT_TITLE: usize = 120;
    pub const AGENT_INSTRUCTIONS_FILE: usize = 32_000;
}

/// `PROJECT_LIMITS`.
pub mod project_limits {
    pub const PROJECTS: usize = super::limits::AGENTS;
    pub const NAME: usize = 80;
    pub const INSTRUCTIONS: usize = 32_000;
    pub const REPLY_RULE: usize = 2_000;
    pub const FOLDERS: usize = 32;
    pub const AGENTS: usize = 16;
    pub const AGENT_NAME: usize = super::limits::AGENT_NAME;
    pub const AGENT_ROLE: usize = super::limits::AGENT_TITLE;
    pub const AGENT_INSTRUCTIONS: usize = super::limits::AGENT_INSTRUCTIONS_FILE;
    pub const CHATS_PAGE: usize = 100;
    pub const CHAT_CURSOR: usize = 512;
    pub const SEARCH_QUERY: usize = 200;
    pub const SEARCH_EXCERPT: usize = 320;
}

/// `AGENT_PROVIDERS`.
pub const AGENT_PROVIDERS: &[&str] = &[
    "codex",
    "claude",
    "grok",
    "opencode",
    "antigravity",
    "cursor",
    "cline",
    "pi",
    "muse",
    "inception",
    "deepseek",
    "openrouter",
    "hermes",
    "acp",
    "kimi",
    "devin",
    "copilot",
    "mistral",
];

/// `agentProviderName`: the display name of a provider (`AGENT_PROVIDER_DESCRIPTOR_TABLE[provider].displayName`).
pub fn provider_name(provider: &str) -> &str {
    match provider {
        "codex" => "ChatGPT",
        "claude" => "Claude",
        "grok" => "Grok",
        "opencode" => "OpenCode",
        "antigravity" => "Gemini",
        "cursor" => "Cursor",
        "cline" => "Cline",
        "kimi" => "Kimi",
        "devin" => "Devin",
        "copilot" => "GitHub Copilot",
        "mistral" => "Mistral",
        "pi" => "Pi",
        "muse" => "Muse",
        "inception" => "Inception",
        "deepseek" => "DeepSeek",
        "openrouter" => "OpenRouter",
        "hermes" => "Hermes",
        "acp" => "Custom agent",
        other => other,
    }
}

/// `AGENT_REASONING_EFFORTS`.
pub const REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

pub const PROJECT_ACCESS_LEVELS: &[&str] = &["strict", "normal", "edit", "open"];
pub const DEFAULT_PROJECT_ACCESS_LEVEL: &str = "normal";
/// `MAX_PROVIDER_ACCOUNTS`.
pub const MAX_PROVIDER_ACCOUNTS: usize = 20;
pub const DEFAULT_PROVIDER_ACCOUNT_ID: &str = "default";

pub fn is_agent_provider(value: &Value) -> bool {
    value.as_str().is_some_and(|provider| AGENT_PROVIDERS.contains(&provider))
}

/// `isAgentModel`: `^[A-Za-z0-9][A-Za-z0-9._:/[\],=-]*$`, 1 to 160 units.
pub fn is_agent_model(value: &Value) -> bool {
    let Some(model) = value.as_str() else { return false };
    let mut chars = model.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    first_ok
        && len(model) <= 160
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '[' | ']' | ',' | '=' | '-'))
}

pub fn is_reasoning_effort(value: &Value) -> bool {
    value.as_str().is_some_and(|effort| REASONING_EFFORTS.contains(&effort))
}

/// `isProviderAccountId`: `^(?:default|a[0-9a-f]{16})$`.
pub fn is_provider_account_id(value: &Value) -> bool {
    value.as_str().is_some_and(|id| {
        id == DEFAULT_PROVIDER_ACCOUNT_ID
            || (id.len() == 17 && id.starts_with('a') && id[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    })
}

/// `isAvatarColor`: `^#[0-9a-f]{6}$`.
pub fn is_avatar_color(value: &Value) -> bool {
    value.as_str().is_some_and(|color| {
        color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub fn is_project_access_level(value: &Value) -> bool {
    value.as_str().is_some_and(|level| PROJECT_ACCESS_LEVELS.contains(&level))
}

/// `isProjectRuntime`.
pub fn is_project_runtime(value: &Value) -> bool {
    value.is_object()
        && is_agent_provider(&value["provider"])
        && is_agent_model(&value["model"])
        && is_reasoning_effort(&value["reasoningEffort"])
        && value.get("providerAccountId").is_none_or(is_provider_account_id)
}

/// `isProjectProviderUse`.
pub fn is_project_provider_use(value: &Value) -> bool {
    let (Some(providers), Some(off)) = (value["providers"].as_object(), value["offAccounts"].as_object()) else {
        return false;
    };
    let provider_ok = |provider: &str| AGENT_PROVIDERS.contains(&provider) && provider != "acp";
    providers.len() <= AGENT_PROVIDERS.len()
        && providers.iter().all(|(provider, choice)| provider_ok(provider) && matches!(choice.as_str(), Some("on" | "off")))
        && off.len() <= AGENT_PROVIDERS.len()
        && off.iter().all(|(provider, accounts)| {
            provider_ok(provider)
                && accounts
                    .as_array()
                    .is_some_and(|list| list.len() <= MAX_PROVIDER_ACCOUNTS && list.iter().all(is_provider_account_id))
        })
}

/// `isAgentAdditionalFolders`.
pub fn is_additional_folders(value: &Value) -> bool {
    value.as_array().is_some_and(|folders| {
        folders.len() <= project_limits::FOLDERS
            && folders.iter().all(|path| bounded(path, limits::PATH) && path.as_str().is_some_and(|p| !p.is_empty()))
    })
}

/// `isProjectAgentWorkspaces`.
pub fn is_project_agent_workspaces(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.len() <= project_limits::AGENTS
            && map.iter().all(|(agent, folder)| !agent.is_empty() && len(agent) <= limits::IDENTIFIER && bounded(folder, limits::PATH))
    })
}

fn nullable_bounded(value: &Value, max: usize) -> bool {
    value.is_null() || bounded(value, max)
}

/// `isProjectSummary`.
pub fn is_project_summary(value: &Value) -> bool {
    let Some(object) = value.as_object() else { return false };
    let field = |key: &str| object.get(key).unwrap_or(&Value::Null);
    let absent = |key: &str| object.get(key).is_none();
    identifier(field("id"))
        && bounded(field("name"), project_limits::NAME)
        && (field("color").is_null() || is_avatar_color(field("color")))
        && object.contains_key("color")
        && bounded(field("mainFolder"), limits::PATH)
        && is_additional_folders(field("additionalFolders"))
        && is_project_access_level(field("accessLevel"))
        && (field("defaultRuntime").is_null() || is_project_runtime(field("defaultRuntime")))
        && object.contains_key("defaultRuntime")
        && nullable_bounded(field("replyRule"), project_limits::REPLY_RULE)
        && object.contains_key("replyRule")
        && bounded(field("instructions"), project_limits::INSTRUCTIONS)
        && field("agentIds").as_array().is_some_and(|ids| ids.len() <= project_limits::AGENTS && ids.iter().all(identifier))
        && (absent("agentWorkspaces") || is_project_agent_workspaces(field("agentWorkspaces")))
        && (absent("providerUse") || is_project_provider_use(field("providerUse")))
        && (field("ownerId").is_null() || identifier(field("ownerId")))
        && object.contains_key("ownerId")
        && bounded(field("createdAt"), 160)
        && bounded(field("updatedAt"), 160)
        && nullable_bounded(field("archivedAt"), 160)
        && object.contains_key("archivedAt")
}

/// `folderInside` of `ipc-agent-folders.ts`.
pub fn folder_inside(root: &str, path: &str) -> bool {
    codebot_workflows::project::folder_inside(root, path)
}

/// `projectFolders`.
pub fn project_folders(project: &Value) -> Vec<String> {
    let main = project["mainFolder"].as_str().unwrap_or_default();
    let extra = strings(&project["additionalFolders"]);
    codebot_workflows::project::project_folders(main, &extra)
}

/// `insideProjectFolders`.
pub fn inside_project_folders(project: &Value, path: &str) -> bool {
    project_folders(project).iter().any(|folder| folder_inside(folder, path))
}

/// `projectAgentWorkspace`.
pub fn project_agent_workspace(project: &Value, agent_id: &str) -> String {
    let main = project["mainFolder"].as_str().unwrap_or_default();
    let extra = strings(&project["additionalFolders"]);
    let chosen = project["agentWorkspaces"].get(agent_id).and_then(Value::as_str);
    codebot_workflows::project::agent_workspace(main, &extra, chosen)
}

/// The strings of a JSON array (other items are skipped).
pub fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|item| item.as_str().map(str::to_owned)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_runtime_and_identity_checks() {
        assert!(is_project_runtime(&json!({ "provider": "codex", "model": "gpt-5.1", "reasoningEffort": "high" })));
        assert!(!is_project_runtime(&json!({ "provider": "codex", "model": "-x", "reasoningEffort": "high" })));
        assert!(!is_project_runtime(&json!({ "provider": "nope", "model": "m", "reasoningEffort": "high" })));
        assert!(is_project_runtime(&json!({ "provider": "claude", "model": "m", "reasoningEffort": "max", "providerAccountId": "a0123456789abcdef" })));
        assert!(!is_project_runtime(&json!({ "provider": "claude", "model": "m", "reasoningEffort": "max", "providerAccountId": "A0123456789abcdef" })));
        assert!(is_avatar_color(&json!("#a1b2c3")));
        assert!(!is_avatar_color(&json!("#A1B2C3")));
        assert!(is_project_provider_use(&json!({ "providers": { "codex": "on" }, "offAccounts": { "claude": ["default"] } })));
        assert!(!is_project_provider_use(&json!({ "providers": { "acp": "on" }, "offAccounts": {} })));
    }
}
