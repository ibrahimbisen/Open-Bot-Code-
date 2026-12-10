//! The payload parsers of the project channels (src/main/ipc/project-inputs.ts, and `parseStartAgentTask` of
//! agent-inputs.ts). Each gives the object the TypeScript parser gives (same keys, same order) or its error text.
use crate::contracts::{
    is_avatar_color, is_project_access_level, is_project_provider_use, is_project_runtime, limits, project_limits,
};
use crate::fail::{Failure, Outcome};
use crate::js::{self, is_record};
use crate::text::{text, text_with};
use serde_json::{Map, Value, json};

/// `INPUT_LIMITS.attachments`, `INPUT_LIMITS.messageText`.
const ATTACHMENTS: usize = 10;
const MESSAGE_TEXT: usize = 100_000;

pub const ARCHIVE_FILTERS: &[&str] = &["exclude", "include", "only"];

fn fail<T>(message: impl Into<String>) -> Outcome<T> {
    Err(Failure::text(message))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// `requireString(value, field, maxLength)`.
pub fn require_string(value: Option<&Value>, name: &str, max: usize) -> Outcome<String> {
    match value.and_then(Value::as_str) {
        Some(text) if !js::trim(text).is_empty() => {
            if js::len(text) > max {
                fail(format!("{name} is too long."))
            } else {
                Ok(text.to_owned())
            }
        }
        _ => fail(format!("{name} is required.")),
    }
}

/// `parseProjectId`.
pub fn project_id(value: Option<&Value>) -> Outcome<String> {
    require_string(value, "projectId", limits::IDENTIFIER)
}

fn project_name(value: Option<&Value>) -> Outcome<String> {
    let Some(name) = value.and_then(Value::as_str).filter(|n| !js::trim(n).is_empty()) else {
        return fail(text("error.project.nameRequired"));
    };
    if js::len(js::trim(name)) > project_limits::NAME {
        return fail("name is too long.");
    }
    Ok(js::trim(name).to_owned())
}

fn agent_name(value: Option<&Value>) -> Outcome<String> {
    let Some(name) = value.and_then(Value::as_str).filter(|n| !js::trim(n).is_empty()) else {
        return fail(text("error.project.agentNameRequired"));
    };
    if js::len(js::trim(name)) > project_limits::AGENT_NAME {
        return fail("name is too long.");
    }
    Ok(js::trim(name).to_owned())
}

fn folder_path(value: Option<&Value>, name: &str) -> Outcome<String> {
    require_string(value, name, limits::PATH)
}

fn limited_text(value: &Value, name: &str, limit: usize) -> Outcome<String> {
    let Some(text) = value.as_str() else { return fail(format!("Invalid {name}.")) };
    if js::len(text) > limit {
        return fail(format!("{name} is too long."));
    }
    Ok(text.to_owned())
}

/// `runtime(value)`: the runtime with its keys in the contract order.
pub fn runtime(value: &Value) -> Outcome<Value> {
    if !is_project_runtime(value) {
        return fail("Invalid runtime.");
    }
    let mut out = json!({
        "provider": value["provider"],
        "model": value["model"],
        "reasoningEffort": value["reasoningEffort"],
    });
    if let Some(account) = value.get("providerAccountId") {
        out["providerAccountId"] = account.clone();
    }
    Ok(out)
}

/// `projectFields`: color, accessLevel, defaultRuntime, replyRule, instructions.
fn project_fields(value: &Value, out: &mut Map<String, Value>) -> Outcome<()> {
    if let Some(color) = value.get("color") {
        if !color.is_null() && !is_avatar_color(color) {
            return fail("Invalid color.");
        }
        out.insert("color".into(), color.clone());
    }
    if let Some(level) = value.get("accessLevel") {
        if !is_project_access_level(level) {
            return fail("Invalid access level.");
        }
        out.insert("accessLevel".into(), level.clone());
    }
    if let Some(default) = value.get("defaultRuntime") {
        out.insert("defaultRuntime".into(), if default.is_null() { Value::Null } else { runtime(default)? });
    }
    if let Some(rule) = value.get("replyRule") {
        let rule = if rule.is_null() { String::new() } else { limited_text(rule, "replyRule", project_limits::REPLY_RULE)? };
        out.insert("replyRule".into(), if js::trim(&rule).is_empty() { Value::Null } else { json!(rule) });
    }
    if let Some(instructions) = value.get("instructions") {
        out.insert("instructions".into(), json!(limited_text(instructions, "instructions", project_limits::INSTRUCTIONS)?));
    }
    Ok(())
}

/// `agentInput`.
fn agent_input(value: &Value) -> Outcome<Map<String, Value>> {
    if !is_record(value) {
        return fail("Invalid project agent.");
    }
    let mut out = Map::new();
    out.insert("name".into(), json!(agent_name(value.get("name"))?));
    let role = match value.get("role") {
        None | Some(Value::Null) => json!(""),
        Some(role) => role.clone(),
    };
    out.insert("role".into(), json!(js::trim(&limited_text(&role, "role", project_limits::AGENT_ROLE)?)));
    if let Some(instructions) = value.get("instructions") {
        out.insert(
            "instructions".into(),
            json!(limited_text(instructions, "instructions", project_limits::AGENT_INSTRUCTIONS)?),
        );
    }
    if let Some(given) = value.get("runtime") {
        out.insert("runtime".into(), if given.is_null() { Value::Null } else { runtime(given)? });
    }
    Ok(out)
}

/// `parseCreateProject`.
pub fn create_project(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project creation request.");
    }
    let folders = nullish_default(value, "additionalFolders");
    let Some(folders) = folders.as_array().filter(|f| f.len() <= project_limits::FOLDERS) else {
        return fail("Invalid folders.");
    };
    let agents = nullish_default(value, "agents");
    let Some(agents) = agents.as_array().filter(|a| a.len() <= project_limits::AGENTS) else {
        return fail(text_with("error.project.agentLimit", &[("limit", &project_limits::AGENTS.to_string())]));
    };
    let mut out = Map::new();
    out.insert("name".into(), json!(project_name(value.get("name"))?));
    out.insert("mainFolder".into(), json!(folder_path(value.get("mainFolder"), "mainFolder")?));
    let folders = folders.iter().map(|f| folder_path(Some(f), "folder")).collect::<Outcome<Vec<_>>>()?;
    out.insert("additionalFolders".into(), json!(folders));
    project_fields(value, &mut out)?;
    let agents = agents.iter().map(agent_input).collect::<Outcome<Vec<_>>>()?;
    out.insert("agents".into(), json!(agents));
    if let Some(operation) = value.get("operationId") {
        out.insert("operationId".into(), json!(require_string(Some(operation), "operationId", limits::IDENTIFIER)?));
    }
    Ok(Value::Object(out))
}

/// `value.key ?? []`.
fn nullish_default(value: &Value, key: &str) -> Value {
    match value.get(key) {
        None | Some(Value::Null) => json!([]),
        Some(other) => other.clone(),
    }
}

/// `parseUpdateProject`.
pub fn update_project(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project update request.");
    }
    let mut out = Map::new();
    out.insert("projectId".into(), json!(project_id(value.get("projectId"))?));
    project_fields(value, &mut out)?;
    if value.get("name").is_some() {
        out.insert("name".into(), json!(project_name(value.get("name"))?));
    }
    if value.get("mainFolder").is_some() {
        out.insert("mainFolder".into(), json!(folder_path(value.get("mainFolder"), "mainFolder")?));
    }
    if out.len() == 1 {
        return fail("A project update is required.");
    }
    Ok(Value::Object(out))
}

/// `parseSetProjectProviderUse`: the off accounts without repeats (first copy kept).
pub fn set_provider_use(value: &Value) -> Outcome<Value> {
    if !is_record(value) || !is_project_provider_use(field(value, "providerUse")) {
        return fail("Invalid project provider settings.");
    }
    let use_ = &value["providerUse"];
    let off: Map<String, Value> = use_["offAccounts"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(provider, accounts)| {
            let mut unique: Vec<Value> = Vec::new();
            for account in accounts.as_array().into_iter().flatten() {
                if !unique.contains(account) {
                    unique.push(account.clone());
                }
            }
            (provider.clone(), Value::Array(unique))
        })
        .collect();
    Ok(json!({
        "projectId": project_id(value.get("projectId"))?,
        "providerUse": { "providers": use_["providers"], "offAccounts": off },
    }))
}

/// `parseChooseProjectFolder`.
pub fn choose_folder(value: &Value) -> Outcome<Value> {
    if value.is_null() {
        return Ok(json!({}));
    }
    if !is_record(value) {
        return fail("Invalid project folder request.");
    }
    match value.get("projectId") {
        None => Ok(json!({})),
        Some(id) => Ok(json!({ "projectId": project_id(Some(id))? })),
    }
}

/// `parseProjectFolder`.
pub fn project_folder(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project folder request.");
    }
    Ok(json!({ "projectId": project_id(value.get("projectId"))?, "path": folder_path(value.get("path"), "path")? }))
}

/// `parseCreateProjectAgent`.
pub fn create_project_agent(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project agent.");
    }
    let mut out = Map::new();
    out.insert("projectId".into(), json!(project_id(value.get("projectId"))?));
    out.extend(agent_input(value)?);
    Ok(Value::Object(out))
}

/// `parseProjectAgentRef`.
pub fn project_agent_ref(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project agent.");
    }
    Ok(json!({
        "projectId": project_id(value.get("projectId"))?,
        "agentId": require_string(value.get("agentId"), "agentId", limits::IDENTIFIER)?,
    }))
}

/// `parseSetProjectAgentWorkspace`.
pub fn set_agent_workspace(value: &Value) -> Outcome<Value> {
    let mut out = project_agent_ref(value)?;
    let path = field(value, "path");
    out["path"] = if path.is_null() && value.get("path").is_some() { Value::Null } else { json!(folder_path(value.get("path"), "path")?) };
    Ok(out)
}

/// `parseUpdateProjectAgent`.
pub fn update_project_agent(value: &Value) -> Outcome<Value> {
    let mut out = project_agent_ref(value)?;
    if value.get("name").is_some() {
        out["name"] = json!(agent_name(value.get("name"))?);
    }
    if let Some(role) = value.get("role") {
        out["role"] = json!(js::trim(&limited_text(role, "role", project_limits::AGENT_ROLE)?));
    }
    if let Some(instructions) = value.get("instructions") {
        out["instructions"] = json!(limited_text(instructions, "instructions", project_limits::AGENT_INSTRUCTIONS)?);
    }
    if let Some(given) = value.get("runtime") {
        out["runtime"] = runtime(given)?;
    }
    if out.as_object().is_some_and(|o| o.len() == 2) {
        return fail("A project agent update is required.");
    }
    Ok(out)
}

fn page_limit(value: Option<&Value>) -> Outcome<Option<u64>> {
    let Some(value) = value else { return Ok(None) };
    match value.as_f64() {
        Some(limit) if limit.fract() == 0.0 && (1.0..=project_limits::CHATS_PAGE as f64).contains(&limit) => {
            Ok(Some(limit as u64))
        }
        _ => fail(format!("The page limit must be between 1 and {}.", project_limits::CHATS_PAGE)),
    }
}

fn page(value: &Value, out: &mut Map<String, Value>) -> Outcome<()> {
    let cursor = match value.get("cursor") {
        None | Some(Value::Null) => None,
        Some(cursor) => Some(require_string(Some(cursor), "cursor", project_limits::CHAT_CURSOR)?),
    };
    let limit = page_limit(value.get("limit"))?;
    if let Some(cursor) = cursor {
        out.insert("cursor".into(), json!(cursor));
    }
    if let Some(limit) = limit {
        out.insert("limit".into(), json!(limit));
    }
    Ok(())
}

/// `parseListProjectChats`.
pub fn list_chats(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project chats request.");
    }
    if let Some(archived) = value.get("archived")
        && !archived.as_str().is_some_and(|a| ARCHIVE_FILTERS.contains(&a))
    {
        return fail("Invalid archive filter.");
    }
    let mut out = Map::new();
    out.insert("projectId".into(), json!(project_id(value.get("projectId"))?));
    page(value, &mut out)?;
    if let Some(archived) = value.get("archived") {
        out.insert("archived".into(), archived.clone());
    }
    Ok(Value::Object(out))
}

/// `parseSearchProjectChats`.
pub fn search_chats(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project chat search request.");
    }
    let query = require_string(value.get("query"), "query", project_limits::SEARCH_QUERY)?;
    let query = js::trim(&query).to_owned();
    if query.is_empty() {
        return fail(text("error.agent.searchQueryRequired"));
    }
    let mut out = Map::new();
    out.insert("query".into(), json!(query));
    if let Some(id) = value.get("projectId") {
        out.insert("projectId".into(), json!(project_id(Some(id))?));
    }
    page(value, &mut out)?;
    Ok(Value::Object(out))
}

/// `parseProjectChatRef`.
pub fn chat_ref(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project chat request.");
    }
    Ok(json!({
        "agentId": require_string(value.get("agentId"), "agentId", limits::IDENTIFIER)?,
        "taskId": require_string(value.get("taskId"), "taskId", limits::IDENTIFIER)?,
    }))
}

/// `parseSendMessage` as `parseStartAgentTask` uses it: agentId, text, attachmentDraftIds, clientMessageId.
fn start_agent_task(value: &Value) -> Outcome<Map<String, Value>> {
    if !is_record(value) {
        return fail("Invalid send message request.");
    }
    let drafts = nullish_default(value, "attachmentDraftIds");
    let Some(drafts) = drafts.as_array().filter(|d| {
        d.len() <= ATTACHMENTS && d.iter().all(|item| item.as_str().is_some_and(|i| js::len(i) <= limits::IDENTIFIER))
    }) else {
        return fail("Invalid attachment drafts.");
    };
    let Some(message) = value.get("text").and_then(Value::as_str) else { return fail("text is required.") };
    if js::len(message) > MESSAGE_TEXT {
        return fail(text("error.agent.messageTooLong"));
    }
    if js::trim(message).is_empty() && drafts.is_empty() {
        return fail(text("error.agent.messageOrAttachmentRequired"));
    }
    let reply = field(value, "replyToMessageId");
    if !reply.is_null() && !reply.as_str().is_some_and(|r| js::len(r) <= limits::IDENTIFIER) {
        return fail("Invalid reply target.");
    }
    let client = value.get("clientMessageId");
    if let Some(client) = client
        && !client.as_str().is_some_and(|c| !c.is_empty() && js::len(c) <= limits::IDENTIFIER)
    {
        return fail("Invalid client message id.");
    }
    if let Some(task) = value.get("taskId")
        && !task.as_str().is_some_and(|t| !t.is_empty() && js::len(t) <= limits::IDENTIFIER)
    {
        return fail("Invalid task id.");
    }
    if let Some(voice) = value.get("voiceRecordingDraftId")
        && !voice.as_str().is_some_and(|v| !v.is_empty() && js::len(v) <= limits::IDENTIFIER && !drafts.contains(voice))
    {
        return fail("Invalid voice recording draft.");
    }
    let agent_id = require_string(value.get("agentId"), "agentId", limits::IDENTIFIER)?;
    let mut out = Map::new();
    out.insert("agentId".into(), json!(agent_id));
    out.insert("text".into(), json!(message));
    out.insert("attachmentDraftIds".into(), Value::Array(drafts.clone()));
    if let Some(client) = client.and_then(Value::as_str).filter(|c| !c.is_empty()) {
        out.insert("clientMessageId".into(), json!(client));
    }
    Ok(out)
}

/// `parseStartProjectChat`.
pub fn start_chat(value: &Value) -> Outcome<Value> {
    if !is_record(value) {
        return fail("Invalid project chat request.");
    }
    let mut out = Map::new();
    out.insert("projectId".into(), json!(project_id(value.get("projectId"))?));
    out.extend(start_agent_task(value)?);
    if let Some(given) = value.get("runtime") {
        out.insert("runtime".into(), runtime(given)?);
    }
    Ok(Value::Object(out))
}

/// `parseSetProjectChatArchived`.
pub fn set_chat_archived(value: &Value) -> Outcome<Value> {
    let mut out = chat_ref(value)?;
    let Some(archived) = value.get("archived").and_then(Value::as_bool) else {
        return fail("archived must be a boolean.");
    };
    out["archived"] = json!(archived);
    Ok(out)
}

/// `parseSetProjectChatPinned`.
pub fn set_chat_pinned(value: &Value) -> Outcome<Value> {
    let mut out = chat_ref(value)?;
    let Some(pinned) = value.get("pinned").and_then(Value::as_bool) else { return fail("pinned must be a boolean.") };
    out["pinned"] = json!(pinned);
    Ok(out)
}

/// `parseSetProjectChatRuntime`.
pub fn set_chat_runtime(value: &Value) -> Outcome<Value> {
    let mut out = chat_ref(value)?;
    let Some(given) = value.get("runtime") else { return fail("runtime is required.") };
    out["runtime"] = if given.is_null() { Value::Null } else { runtime(given)? };
    Ok(out)
}
