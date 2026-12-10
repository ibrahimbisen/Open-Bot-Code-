//! The input checks and the remote decoders of the `storage` group (`packages/contracts/src/ipc-storage.ts`).
use super::library::utf16_len;
use serde_json::{Map, Value, json};

type Checked<T> = Result<T, String>;

const IDENTIFIER: usize = 128;
const TITLE: usize = 255;
const SCOPES: [&str; 4] = ["host", "agent", "conversation", "channel"];
const CATEGORIES: [&str; 8] = ["workspaces", "attachments", "generated", "chats", "downloads", "caches", "runtimes", "logs"];
const SOURCES: [&str; 4] = ["attachment", "generated", "workspace", "download"];
const STATUSES: [&str; 4] = ["available", "missing", "remote", "failed"];

fn invalid<T>(label: &str) -> Checked<T> {
    Err(format!("Invalid {label}."))
}

fn record<'a>(value: &'a Value, label: &str) -> Checked<&'a Map<String, Value>> {
    value.as_object().ok_or_else(|| format!("Invalid {label}."))
}

/// `isIdentifier`.
fn is_identifier(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::String(text)) if !text.is_empty() && utf16_len(text) <= IDENTIFIER)
}

fn identifier(value: Option<&Value>, label: &str) -> Checked<String> {
    match value {
        Some(Value::String(text)) if is_identifier(value) => Ok(text.clone()),
        _ => invalid(label),
    }
}

fn optional_identifier(value: Option<&Value>, label: &str) -> Checked<Option<String>> {
    match value {
        None => Ok(None),
        other => identifier(other, label).map(Some),
    }
}

/// `GetStorageUsageInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageInput {
    pub scope: String,
    pub agent_id: Option<String>,
    pub conversation_id: Option<String>,
    pub channel_id: Option<String>,
    pub force: Option<bool>,
}

impl UsageInput {
    pub fn to_value(&self) -> Value {
        let mut value = json!({ "scope": self.scope });
        for (key, field) in [("agentId", &self.agent_id), ("conversationId", &self.conversation_id), ("channelId", &self.channel_id)] {
            if let Some(field) = field {
                value[key] = json!(field);
            }
        }
        if let Some(force) = self.force {
            value["force"] = json!(force);
        }
        value
    }
}

/// `parseGetStorageUsageInput`.
pub fn parse_get_usage(value: &Value) -> Checked<UsageInput> {
    let input = record(value, "storage request")?;
    let scope = match input.get("scope").and_then(Value::as_str) {
        Some(scope) if SCOPES.contains(&scope) => scope.to_owned(),
        _ => return invalid("storage scope"),
    };
    let force = match input.get("force") {
        None => None,
        Some(Value::Bool(force)) => Some(*force),
        Some(_) => return invalid("storage refresh flag"),
    };
    let agent_id = optional_identifier(input.get("agentId"), "storage agent")?;
    let conversation_id = optional_identifier(input.get("conversationId"), "storage conversation")?;
    let channel_id = optional_identifier(input.get("channelId"), "storage channel")?;
    if scope == "agent" && agent_id.is_none() {
        return invalid("storage agent");
    }
    if scope == "conversation" && conversation_id.is_none() {
        return invalid("storage conversation");
    }
    if (scope == "channel") != channel_id.is_some() {
        return invalid("storage channel");
    }
    Ok(UsageInput { scope, agent_id, conversation_id, channel_id, force })
}

/// `parseDeleteStoredFileInput`: the file id.
pub fn parse_delete(value: &Value) -> Checked<String> {
    identifier(record(value, "file request")?.get("fileId"), "file")
}

/// `parseClearStorageInput`: `caches` or `logs`.
pub fn parse_clear(value: &Value) -> Checked<String> {
    match record(value, "clear request")?.get("category").and_then(Value::as_str) {
        Some(category @ ("caches" | "logs")) => Ok(category.to_owned()),
        _ => invalid("storage category"),
    }
}

/// `parseOpenStoredFileInput`: `(fileId, action)`.
pub fn parse_open_file(value: &Value) -> Checked<(String, String)> {
    let input = record(value, "file request")?;
    let action = match input.get("action").and_then(Value::as_str) {
        Some(action @ ("open" | "reveal" | "download" | "save")) => action.to_owned(),
        _ => return invalid("file action"),
    };
    Ok((identifier(input.get("fileId"), "file")?, action))
}

// ---------- the answers of other servers ----------

fn byte_count(value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64).is_some_and(|n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n))
}

fn bounded(value: Option<&Value>, max: usize) -> bool {
    matches!(value, Some(Value::String(text)) if utf16_len(text) <= max)
}

fn nullable_bounded(value: Option<&Value>, max: usize) -> bool {
    matches!(value, Some(Value::Null)) || bounded(value, max)
}

fn list<'a>(value: Option<&'a Value>, max: usize) -> Option<&'a Vec<Value>> {
    value.and_then(Value::as_array).filter(|items| items.len() <= max)
}

fn one_of(value: Option<&Value>, names: &[&str]) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| names.contains(&text))
}

fn file_row_fits(row: &Value) -> bool {
    let Some(row) = row.as_object() else { return false };
    let get = |key: &str| row.get(key);
    let summary = is_identifier(get("id"))
        && bounded(get("name"), 255)
        && get("size").and_then(Value::as_f64).is_some_and(|size| size >= 0.0)
        && one_of(get("kind"), &["image", "file"])
        && bounded(get("mimeType"), 255)
        && one_of(get("previewKind"), &["image", "pdf", "text", "none"])
        && (get("previewUrl") == Some(&Value::Null) || bounded(get("previewUrl"), 2048));
    let conversation = match get("conversation") {
        Some(Value::Null) => true,
        Some(Value::Object(entry)) => is_identifier(entry.get("id")) && bounded(entry.get("title"), TITLE),
        _ => false,
    };
    let workflow = match get("workflow") {
        None => true,
        Some(Value::Object(workflow)) => {
            is_identifier(workflow.get("id"))
                && bounded(workflow.get("name"), TITLE)
                && match workflow.get("folder") {
                    Some(Value::Null) => true,
                    Some(Value::Object(folder)) => is_identifier(folder.get("id")) && bounded(folder.get("name"), TITLE),
                    _ => false,
                }
        }
        Some(_) => false,
    };
    summary
        && one_of(get("source"), &SOURCES)
        && one_of(get("status"), &STATUSES)
        && get("deletable").is_some_and(Value::is_boolean)
        && get("createdAt").is_some_and(Value::is_string)
        && (get("agentId") == Some(&Value::Null) || is_identifier(get("agentId")))
        && (get("messageId") == Some(&Value::Null) || is_identifier(get("messageId")))
        && conversation
        && workflow
}

fn decoded_file(row: &Value) -> Value {
    let mut out = Map::new();
    for key in [
        "id", "name", "size", "kind", "mimeType", "previewKind", "previewUrl", "source", "agentId", "conversation", "messageId",
        "createdAt", "status", "deletable", "workflow",
    ] {
        if let Some(value) = row.get(key) {
            out.insert(key.to_owned(), value.clone());
        }
    }
    Value::Object(out)
}

fn files_of(usage: &Map<String, Value>) -> Option<Vec<Value>> {
    let files = list(usage.get("files"), 2_000)?;
    files.iter().all(file_row_fits).then(|| files.iter().map(decoded_file).collect())
}

/// `decodeStorageUsage`.
pub fn decode_usage(value: &Value) -> Checked<Value> {
    let usage = record(value, "storage usage")?;
    if !one_of(usage.get("scope"), &SCOPES) {
        return invalid("storage scope");
    }
    if !nullable_bounded(usage.get("agentId"), 128) || !nullable_bounded(usage.get("conversationId"), 128) {
        return invalid("storage scope");
    }
    if usage.get("channelId").is_some() && !nullable_bounded(usage.get("channelId"), 128) {
        return invalid("storage scope");
    }
    if !usage.get("scannedAt").is_some_and(Value::is_string) || !usage.get("truncated").is_some_and(Value::is_boolean) {
        return invalid("storage usage");
    }
    if usage.get("freeBytes") != Some(&Value::Null) && !byte_count(usage.get("freeBytes")) {
        return invalid("free space");
    }
    let breakdown = list(usage.get("breakdown"), CATEGORIES.len()).filter(|items| {
        items.iter().all(|entry| {
            entry.as_object().is_some_and(|entry| {
                one_of(entry.get("category"), &CATEGORIES)
                    && entry.get("removable").is_some_and(Value::is_boolean)
                    && byte_count(entry.get("bytes"))
            })
        })
    });
    let agents = list(usage.get("agents"), 500).filter(|items| {
        items.iter().all(|row| {
            row.as_object().is_some_and(|row| {
                is_identifier(row.get("agentId"))
                    && ["bytes", "fileCount", "conversationCount"].iter().all(|key| byte_count(row.get(*key)))
            })
        })
    });
    let conversations = list(usage.get("conversations"), 200).filter(|items| {
        items.iter().all(|row| {
            row.as_object().is_some_and(|row| {
                is_identifier(row.get("id"))
                    && bounded(row.get("title"), TITLE)
                    && is_identifier(row.get("agentId"))
                    && ["bytes", "fileCount", "messageCount"].iter().all(|key| byte_count(row.get(*key)))
            })
        })
    });
    let (Some(breakdown), Some(agents), Some(conversations), Some(files)) = (breakdown, agents, conversations, files_of(usage)) else {
        return invalid("storage usage");
    };
    let mut out = json!({
        "scope": usage["scope"], "agentId": usage["agentId"], "conversationId": usage["conversationId"],
        "scannedAt": usage["scannedAt"], "freeBytes": usage["freeBytes"],
        "breakdown": breakdown.iter().map(|e| json!({"category": e["category"], "bytes": e["bytes"], "removable": e["removable"]})).collect::<Vec<_>>(),
        "agents": agents.iter().map(|r| json!({"agentId": r["agentId"], "bytes": r["bytes"], "fileCount": r["fileCount"], "conversationCount": r["conversationCount"]})).collect::<Vec<_>>(),
        "conversations": conversations.iter().map(|r| json!({"id": r["id"], "title": r["title"], "agentId": r["agentId"], "bytes": r["bytes"], "fileCount": r["fileCount"], "messageCount": r["messageCount"]})).collect::<Vec<_>>(),
        "files": files,
        "truncated": usage["truncated"],
    });
    if let Some(channel) = usage.get("channelId").filter(|channel| channel.is_string()) {
        out["channelId"] = channel.clone();
    }
    Ok(out)
}

/// `decodeChannelStorageUsage`.
pub fn decode_channel_usage(value: &Value) -> Checked<Value> {
    let usage = record(value, "channel storage")?;
    if !is_identifier(usage.get("channelId")) {
        return invalid("storage channel");
    }
    if !usage.get("scannedAt").is_some_and(Value::is_string) || !usage.get("truncated").is_some_and(Value::is_boolean) {
        return invalid("storage usage");
    }
    let Some(files) = files_of(usage) else { return invalid("stored files") };
    Ok(json!({
        "scope": "channel", "agentId": null, "conversationId": null, "channelId": usage["channelId"],
        "scannedAt": usage["scannedAt"], "freeBytes": null, "breakdown": [], "agents": [], "conversations": [],
        "files": files, "truncated": usage["truncated"],
    }))
}

/// `assertStorageUsageScope`.
pub fn assert_scope(result: Value, input: &UsageInput) -> Result<Value, String> {
    let text = |key: &str| result.get(key).and_then(Value::as_str).map(str::to_owned);
    let same = text("scope").as_deref() == Some(input.scope.as_str())
        && text("agentId") == input.agent_id
        && text("conversationId") == input.conversation_id
        && text("channelId") == input.channel_id;
    if same { Ok(result) } else { Err("Storage response does not match the request.".to_owned()) }
}

/// `decodeStorageChange`: an empty answer.
pub fn decode_change(value: &Value) -> Result<Value, String> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::Object(fields) if fields.is_empty() => Ok(Value::Null),
        _ => Err("The remote server returned data.".to_owned()),
    }
}
