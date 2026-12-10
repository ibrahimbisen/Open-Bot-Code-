use crate::js;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub const IDENTIFIER_LIMIT: usize = 128;

pub fn require_string(value: Option<&Value>, field: &str, max_length: usize) -> Result<String, String> {
    let text = match value {
        Some(Value::String(text)) if !js::trim(text).is_empty() => text,
        _ => return Err(format!("{field} is required.")),
    };
    if js::length(text) > max_length {
        return Err(format!("{field} is too long."));
    }
    Ok(text.clone())
}

pub fn object(value: &Value, failure: &str) -> Result<serde_json::Map<String, Value>, String> {
    value.as_object().cloned().ok_or_else(|| failure.to_owned())
}

pub fn cloud_sync_connect(value: &Value) -> Result<String, String> {
    let input = object(value, "Invalid Cloud Sync connect input.")?;
    require_string(input.get("serverUrl"), "serverUrl", 2048)
}

const SHARE_INPUT: &str = "Invalid live page share input.";
static SHARE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{1,20}$").expect("pattern"));

fn unsafe_text(path: &str) -> bool {
    path.chars().any(|character| character.is_control() || character == '\\')
}

fn share_path(input: &serde_json::Map<String, Value>) -> Result<String, String> {
    let path = require_string(input.get("path"), "path", 4096)?;
    let mut parts = path.split('/');
    let root = parts.next().unwrap_or_default();
    let safe = root.is_empty() && parts.all(|name| !name.is_empty() && name != "." && name != "..");
    if !safe || unsafe_text(&path) || !path.to_lowercase().ends_with(".live") {
        return Err("path must be the absolute path of a live page.".to_owned());
    }
    Ok(path)
}

fn share_id(input: &serde_json::Map<String, Value>) -> Result<String, String> {
    let id = require_string(input.get("shareId"), "shareId", IDENTIFIER_LIMIT)?;
    if !SHARE_ID.is_match(&id) {
        return Err("shareId must be a number.".to_owned());
    }
    Ok(id)
}

fn can_edit(input: &serde_json::Map<String, Value>) -> Result<bool, String> {
    input.get("canEdit").and_then(Value::as_bool).ok_or_else(|| "canEdit must be a boolean.".to_owned())
}

pub fn shares_input(value: &Value) -> Result<String, String> {
    share_path(&object(value, SHARE_INPUT)?)
}

pub fn people_input(value: &Value) -> Result<(String, String), String> {
    let input = object(value, SHARE_INPUT)?;
    let query = js::trim(&require_string(input.get("query"), "query", 100)?).to_owned();
    if js::length(&query) < 2 {
        return Err("query is too short.".to_owned());
    }
    Ok((share_path(&input)?, query))
}

pub struct ShareAdd {
    pub path: String,
    pub target: &'static str,
    pub id: String,
    pub can_edit: bool,
}

pub fn share_add_input(value: &Value) -> Result<ShareAdd, String> {
    let input = object(value, SHARE_INPUT)?;
    let target = match input.get("target").and_then(Value::as_str) {
        Some("user") => "user",
        Some("group") => "group",
        _ => return Err("target must be a user or a group.".to_owned()),
    };
    let path = share_path(&input)?;
    let id = require_string(input.get("id"), "id", 255)?;
    Ok(ShareAdd { path, target, id, can_edit: can_edit(&input)? })
}

pub fn share_change_input(value: &Value) -> Result<(String, String, bool), String> {
    let input = object(value, SHARE_INPUT)?;
    let path = share_path(&input)?;
    let id = share_id(&input)?;
    Ok((path, id, can_edit(&input)?))
}

pub fn share_remove_input(value: &Value) -> Result<(String, String), String> {
    let input = object(value, SHARE_INPUT)?;
    let path = share_path(&input)?;
    Ok((path, share_id(&input)?))
}
