//! The agent import contract (`ipc-agent-import.ts`, `ipc-hermes-import.ts`, `team-protocol/hermes-import-v1.ts`,
//! `decodeAgentSummary` of `remote-agent-decoding.ts`): the payload checks and the decoders of a host's answers.
use serde_json::{Map, Value, json};

use super::hermes::Choice;
use super::hermes_reader::{is_profile_key, limits as hermes};
use super::manifest::{is_import_key, limits};
use crate::error::{ChannelError, Outcome};
use crate::js::{is_bounded_string, is_identifier, js_len};

/// `AGENT_IMPORT_SKILL_SOURCES`.
pub const SKILL_SOURCES: &[&str] = &["grok-bot", "hermes-agent"];
const ITEM_KINDS: &[&str] = &[
    "instructions", "memories", "skills", "skill", "builtInSkills", "mcpServer", "routines", "routine", "terminal",
    "gateway", "secrets", "history",
];
const ITEM_STATUSES: &[&str] = &["ready", "approve", "skipped"];
const REASONS: &[&str] = &[
    "defaultSoul", "scripts", "unsafeFile", "invalidSkill", "duplicateSkill", "builtIn", "mcpOff", "mcpNameTaken",
    "routineSchedule", "routineScript", "terminalBackend", "gateway", "secrets", "history",
];

fn invalid<T>(label: &str) -> Outcome<T> {
    Err(ChannelError::plain(format!("Invalid {label}.")))
}

fn strings(value: &[Value]) -> Vec<String> {
    value.iter().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn unique(values: &[String]) -> bool {
    values.iter().enumerate().all(|(at, value)| !values[..at].contains(value))
}

/// `isKeyList(value, maximum)`.
fn key_list(value: Option<&Value>, maximum: usize) -> Option<Vec<String>> {
    let items = value?.as_array()?;
    let keys = strings(items);
    (items.len() <= maximum && items.iter().all(|item| is_import_key(Some(item))) && unique(&keys)).then_some(keys)
}

/// `parseApplyAgentImportInput(value)`: the token, the agent keys and the channel keys.
pub fn parse_apply(value: Option<&Value>) -> Outcome<(String, Vec<String>, Vec<String>)> {
    let Some(input) = value.and_then(Value::as_object) else { return invalid("import request") };
    if !is_identifier(input.get("token")) {
        return invalid("import token");
    }
    let keys = match key_list(input.get("keys"), limits::AGENTS) {
        Some(keys) if !keys.is_empty() => keys,
        _ => return invalid("agent selection"),
    };
    let Some(channel_keys) = key_list(input.get("channelKeys"), limits::CHANNELS) else {
        return invalid("channel selection");
    };
    Ok((input["token"].as_str().unwrap_or_default().to_owned(), keys, channel_keys))
}

/// `parseAgentImportSkillSource(value)`.
pub fn parse_skill_source(value: Option<&Value>) -> Outcome<&'static str> {
    let wanted = value.and_then(Value::as_str);
    match SKILL_SOURCES.iter().find(|source| Some(**source) == wanted) {
        Some(source) => Ok(source),
        None => invalid("export skill"),
    }
}

fn is_item_id(value: &Value) -> bool {
    is_bounded_string(Some(value), hermes::NAME + 16) && value.as_str().is_some_and(|text| !text.is_empty())
}

/// `parseApplyHermesImportInput(value)`.
pub fn parse_apply_hermes(value: Option<&Value>) -> Outcome<(String, Vec<Choice>, Value)> {
    let Some(input) = value.and_then(Value::as_object) else { return invalid("Hermes import request") };
    if !is_identifier(input.get("token")) {
        return invalid("Hermes import token");
    }
    let profiles = match input.get("profiles") {
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= hermes::PROFILES => items,
        _ => return invalid("Hermes profile selection"),
    };
    let mut choices = Vec::new();
    let mut wire = Vec::new();
    for profile in profiles {
        let Some(entry) = profile.as_object() else { return invalid("Hermes profile selection") };
        let key = entry.get("key").and_then(Value::as_str).filter(|key| is_profile_key(key));
        let allow = match entry.get("allow") {
            Some(Value::Array(allow)) if allow.len() <= hermes::ITEMS && allow.iter().all(is_item_id) => strings(allow),
            _ => return invalid("Hermes profile selection"),
        };
        let Some(key) = key.filter(|_| unique(&allow)) else { return invalid("Hermes profile selection") };
        wire.push(json!({ "key": key, "allow": allow }));
        choices.push(Choice { key: key.to_owned(), allow });
    }
    let keys: Vec<String> = choices.iter().map(|choice| choice.key.clone()).collect();
    if !unique(&keys) {
        return invalid("Hermes profile selection");
    }
    let token = input["token"].as_str().unwrap_or_default().to_owned();
    let body = json!({ "token": token, "profiles": wire });
    Ok((token, choices, body))
}

fn record<'v>(value: &'v Value, label: &str) -> Result<&'v Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("Invalid {label}."))
}

/// `decodeAgentImportSkipped(value, label)`.
fn decode_skipped(value: Option<&Value>, label: &str) -> Result<Value, String> {
    let Some(items) = value.and_then(Value::as_array) else { return Err("Invalid import result.".to_owned()) };
    let mut skipped = Vec::new();
    for item in items {
        let entry = record(item, label)?;
        if !is_import_key(entry.get("key"))
            || !is_bounded_string(entry.get("name"), limits::AGENT_NAME)
            || !is_bounded_string(entry.get("reason"), super::archive::MESSAGE_LIMIT)
        {
            return Err(format!("Invalid {label}."));
        }
        skipped.push(json!({ "key": entry["key"], "name": entry["name"], "reason": entry["reason"] }));
    }
    Ok(Value::Array(skipped))
}

/// `messages(value, label)`.
fn messages(value: Option<&Value>, label: &str) -> Result<Value, String> {
    match value {
        Some(Value::Array(items))
            if items.len() <= limits::WARNINGS
                && items.iter().all(|item| is_bounded_string(Some(item), super::archive::MESSAGE_LIMIT)) =>
        {
            Ok(Value::Array(items.clone()))
        }
        _ => Err(format!("Invalid {label}.")),
    }
}

/// `decodeRemoteAgentImportResult(value)`: the result of a host, its agents as `{ agentId, name }`.
pub fn decode_remote_result(value: &Value) -> Result<Value, String> {
    let result = record(value, "import result")?;
    let Some(items) = result.get("agents").and_then(Value::as_array) else { return Err("Invalid import result.".into()) };
    let mut agents = Vec::new();
    for item in items {
        let entry = record(item, "imported agent")?;
        if !is_identifier(entry.get("agentId")) || !is_bounded_string(entry.get("name"), limits::AGENT_NAME) {
            return Err("Invalid imported agent.".to_owned());
        }
        agents.push(json!({ "agentId": entry["agentId"], "name": entry["name"] }));
    }
    let Some(channel_items) = result.get("channels").and_then(Value::as_array) else {
        return Err("Invalid import result.".to_owned());
    };
    let mut channels = Vec::new();
    for item in channel_items {
        let entry = record(item, "imported channel")?;
        if !is_identifier(entry.get("id")) || !is_bounded_string(entry.get("name"), limits::AGENT_NAME) {
            return Err("Invalid imported channel.".to_owned());
        }
        channels.push(json!({ "id": entry["id"], "name": entry["name"] }));
    }
    Ok(json!({
        "agents": agents,
        "skipped": decode_skipped(result.get("skipped"), "skipped agent")?,
        "channels": channels,
        "skippedChannels": decode_skipped(result.get("skippedChannels"), "skipped channel")?,
        "warnings": messages(result.get("warnings"), "import warnings")?,
    }))
}

/// `resolveRemoteAgentImportResult(result, agents)`: the agents of the result as the host's agent list has them.
pub fn resolve_remote_result(mut result: Value, agents: &Value) -> Value {
    let ids: Vec<String> = result["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|agent| agent.get("agentId").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let kept: Vec<Value> = agents
        .as_array()
        .into_iter()
        .flatten()
        .filter(|agent| agent.get("id").and_then(Value::as_str).is_some_and(|id| ids.iter().any(|known| known == id)))
        .cloned()
        .collect();
    result["agents"] = Value::Array(kept);
    result
}

/// `decodeMarketplaceSource(value)`.
fn marketplace_source(value: &Value) -> Result<Value, String> {
    let fail = || "Invalid agent marketplace source.".to_owned();
    let source = value.as_object().ok_or_else(|| "Invalid agent marketplace source.".to_owned())?;
    let ids = |key: &str| source.get(key).and_then(Value::as_array).filter(|items| items.iter().all(Value::is_string));
    let version = source.get("version").and_then(Value::as_f64).filter(|version| version.fract() == 0.0);
    match (source.get("listingId"), source.get("versionId"), version, ids("skillIds"), ids("routineIds")) {
        (Some(Value::String(listing)), Some(Value::String(version_id)), Some(_), Some(skills), Some(routines)) => Ok(json!({
            "listingId": listing,
            "versionId": version_id,
            "version": source["version"],
            "skillIds": skills,
            "routineIds": routines,
        })),
        _ => Err(fail()),
    }
}

/// `decodeAgentSummary(value)`: the client's fields of a host's agent. The checks of `isClientAgentSummary` beyond
/// the id are the team codec's (`crates/servers` does not repeat them either).
fn agent_summary(value: &Value) -> Result<Value, String> {
    let agent = value.as_object().ok_or_else(|| "Invalid agent.".to_owned())?;
    if !is_identifier(agent.get("id")) || !agent.get("name").is_some_and(Value::is_string) {
        return Err("Invalid agent.".to_owned());
    }
    let mut summary = Map::new();
    for key in [
        "id", "provider", "name", "title", "description", "notifications", "model", "reasoningEffort", "threadId",
        "workspacePath", "preview", "updatedAt", "avatarSeed", "avatarHue",
    ] {
        summary.insert(key.to_owned(), agent.get(key).cloned().unwrap_or(Value::Null));
    }
    summary.insert("avatarUrl".to_owned(), agent.get("avatarUrl").cloned().unwrap_or(Value::Null));
    if let Some(source) = agent.get("marketplaceSource") {
        summary.insert("marketplaceSource".to_owned(), marketplace_source(source)?);
    }
    if let Some(pending) = agent.get("pendingRuntime") {
        summary.insert("pendingRuntime".to_owned(), pending.clone());
    }
    Ok(Value::Object(summary))
}

/// `decodeAgentSummaries(value)`.
pub fn decode_agent_summaries(value: &Value) -> Result<Value, String> {
    let items = value.as_array().ok_or_else(|| "Invalid remote agent list.".to_owned())?;
    items.iter().map(agent_summary).collect::<Result<Vec<_>, _>>().map(Value::Array)
}

fn wire_text(value: Option<&Value>, maximum: usize) -> Result<Value, String> {
    match value {
        Some(Value::String(text)) if js_len(text) <= maximum => Ok(json!(text)),
        _ => Err("Invalid admin text.".to_owned()),
    }
}

fn wire_nullable_text(value: Option<&Value>, maximum: usize) -> Result<Value, String> {
    if value == Some(&Value::Null) { Ok(Value::Null) } else { wire_text(value, maximum) }
}

fn wire_identifier(value: Option<&Value>) -> Result<Value, String> {
    if is_identifier(value) { Ok(value.cloned().unwrap_or(Value::Null)) } else { Err("Invalid admin identifier.".into()) }
}

fn wire_one_of(value: Option<&Value>, choices: &[&str]) -> Result<Value, String> {
    match value.and_then(Value::as_str) {
        Some(text) if choices.contains(&text) => Ok(json!(text)),
        _ => Err("Invalid admin value.".to_owned()),
    }
}

fn wire_list(value: Option<&Value>, maximum: usize) -> Result<&Vec<Value>, String> {
    match value {
        Some(Value::Array(items)) if items.len() <= maximum => Ok(items),
        _ => Err("Invalid admin list.".to_owned()),
    }
}

fn wire_record(value: &Value) -> Result<&Map<String, Value>, String> {
    value.as_object().ok_or_else(|| "Invalid admin record.".to_owned())
}

fn wire_item(value: &Value) -> Result<Value, String> {
    let item = wire_record(value)?;
    let names = wire_list(item.get("names"), hermes::NAMES)?
        .iter()
        .map(|name| wire_text(Some(name), hermes::NAME))
        .collect::<Result<Vec<_>, _>>()?;
    let count = item.get("count").and_then(Value::as_f64).filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n <= crate::js::MAX_SAFE_INTEGER);
    let Some(_) = count else { return Err("Invalid admin count.".to_owned()) };
    let reason = match item.get("reason") {
        Some(Value::Null) => Value::Null,
        other => wire_one_of(other, REASONS)?,
    };
    Ok(json!({
        "id": wire_text(item.get("id"), hermes::NAME + 16)?,
        "kind": wire_one_of(item.get("kind"), ITEM_KINDS)?,
        "status": wire_one_of(item.get("status"), ITEM_STATUSES)?,
        "names": names,
        "count": item["count"],
        "reason": reason,
    }))
}

fn wire_profile(value: &Value) -> Result<Value, String> {
    let profile = wire_record(value)?;
    let agent = match profile.get("agent") {
        Some(Value::Null) => Value::Null,
        Some(agent) => {
            let agent = wire_record(agent)?;
            json!({ "id": wire_identifier(agent.get("id"))?, "name": wire_text(agent.get("name"), limits::AGENT_NAME)? })
        }
        None => return Err("Invalid admin record.".to_owned()),
    };
    let items = wire_list(profile.get("items"), hermes::ITEMS)?.iter().map(wire_item).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "key": wire_text(profile.get("key"), 64)?,
        "name": wire_text(profile.get("name"), limits::AGENT_NAME)?,
        "path": wire_text(profile.get("path"), hermes::PATH)?,
        "model": wire_nullable_text(profile.get("model"), hermes::MODEL)?,
        "agent": agent,
        "items": items,
    }))
}

/// `decodeHermesImportReadResponse(value)`: the preview of a host's Hermes profiles, or none.
pub fn decode_hermes_read(value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let preview = wire_record(value)?;
    let profiles =
        wire_list(preview.get("profiles"), hermes::PROFILES)?.iter().map(wire_profile).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "token": wire_identifier(preview.get("token"))?,
        "home": wire_text(preview.get("home"), hermes::PATH)?,
        "profiles": profiles,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_are_checked_as_the_contract_checks_them() {
        assert_eq!(parse_apply(Some(&json!({ "token": "t", "keys": ["a"], "channelKeys": [] }))).unwrap().1, ["a"]);
        let refused = |value: Value| parse_apply(Some(&value)).unwrap_err().message;
        assert_eq!(refused(json!(null)), "Invalid import request.");
        assert_eq!(refused(json!({ "token": "" })), "Invalid import token.");
        assert_eq!(refused(json!({ "token": "t", "keys": [] })), "Invalid agent selection.");
        assert_eq!(refused(json!({ "token": "t", "keys": ["a", "a"] })), "Invalid agent selection.");
        assert_eq!(refused(json!({ "token": "t", "keys": ["a"] })), "Invalid channel selection.");
        assert_eq!(parse_skill_source(Some(&json!("hermes-agent"))).unwrap(), "hermes-agent");
        assert_eq!(parse_skill_source(Some(&json!("x"))).unwrap_err().message, "Invalid export skill.");
        let (_, choices, body) =
            parse_apply_hermes(Some(&json!({ "token": "t", "profiles": [{ "key": "work", "allow": ["mcp:web"], "x": 1 }] })))
                .unwrap();
        assert_eq!(choices[0].allow, ["mcp:web"]);
        assert_eq!(body, json!({ "token": "t", "profiles": [{ "key": "work", "allow": ["mcp:web"] }] }));
        assert!(parse_apply_hermes(Some(&json!({ "token": "t", "profiles": [{ "key": "A", "allow": [] }] }))).is_err());
    }

    #[test]
    fn host_answers_are_decoded() {
        let result = json!({ "agents": [{ "agentId": "a1", "name": "A", "x": 1 }], "skipped": [], "channels": [],
            "skippedChannels": [], "warnings": ["w"] });
        let decoded = decode_remote_result(&result).unwrap();
        assert_eq!(decoded["agents"], json!([{ "agentId": "a1", "name": "A" }]));
        let agents = decode_agent_summaries(&json!([{ "id": "a1", "name": "A", "extra": 1 }, { "id": "a2", "name": "B" }]))
            .unwrap();
        assert_eq!(agents[0]["avatarUrl"], Value::Null);
        assert!(agents[0].get("extra").is_none());
        let resolved = resolve_remote_result(decoded, &agents);
        assert_eq!(resolved["agents"].as_array().unwrap().len(), 1);
        assert_eq!(decode_hermes_read(&Value::Null).unwrap(), Value::Null);
        let preview = json!({ "token": "t", "home": "~/.hermes", "profiles": [{ "key": "default", "name": "Hermes",
            "path": "~/.hermes", "model": null, "agent": null, "items": [{ "names": [], "count": 1, "reason": null,
            "id": "memories", "kind": "memories", "status": "ready" }] }] });
        assert_eq!(decode_hermes_read(&preview).unwrap()["profiles"][0]["items"][0]["kind"], "memories");
        assert!(decode_hermes_read(&json!({ "token": "t", "home": "h", "profiles": [{}] })).is_err());
    }
}
