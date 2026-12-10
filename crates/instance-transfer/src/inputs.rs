//! The request checks of the `instanceTransfer` channels (`packages/contracts/src/ipc-instance-transfer.ts` and
//! `stringPayload("token")` of `src/main/ipc/validation.ts`): the request as the TS handler gets it, or the error
//! text it throws.
use codebot_app_catalog::import::manifest::is_import_key;
use codebot_app_catalog::js::{is_identifier, js_len, js_trim};
use serde_json::{Map, Value, json};

const AGENTS: usize = 100;
const IDENTIFIER: usize = 128;

fn invalid<T>(label: &str) -> Result<T, String> {
    Err(format!("Invalid {label}."))
}

fn record<'v>(value: &'v Value, label: &str) -> Result<&'v Map<String, Value>, String> {
    value.as_object().map_or_else(|| invalid(label), Ok)
}

/// `isUniqueList(value, maximum, item)`.
fn unique_list(value: Option<&Value>, maximum: usize, item: fn(Option<&Value>) -> bool) -> bool {
    let Some(items) = value.and_then(Value::as_array) else { return false };
    let mut seen = std::collections::HashSet::new();
    items.len() <= maximum && items.iter().all(|entry| item(Some(entry))) && items.iter().all(|entry| seen.insert(entry.as_str()))
}

fn boolean(input: &Map<String, Value>, key: &str) -> Option<bool> {
    input.get(key).and_then(Value::as_bool)
}

/// `input[key] !== undefined && !isBoolean(input[key])`. JSON has no `undefined`; a missing key is one.
fn optional_boolean_bad(input: &Map<String, Value>, key: &str) -> bool {
    input.get(key).is_some_and(|value| !value.is_boolean())
}

fn non_empty(value: Option<&Value>) -> bool {
    value.and_then(Value::as_array).is_some_and(|items| !items.is_empty())
}

/// `parseExportInstanceInput`.
pub fn parse_export_input(value: &Value) -> Result<Value, String> {
    let input = record(value, "export request")?;
    if !unique_list(input.get("agentIds"), AGENTS, is_identifier) || !non_empty(input.get("agentIds")) {
        return invalid("agent selection");
    }
    let (Some(files), Some(settings)) = (boolean(input, "includeFiles"), boolean(input, "includeSettings")) else {
        return invalid("export request");
    };
    if ["includeHistory", "includeChannelMessages", "includeServerPreferences"]
        .iter()
        .any(|key| optional_boolean_bad(input, key))
    {
        return invalid("export request");
    }
    let mut out = Map::new();
    out.insert("agentIds".to_owned(), input["agentIds"].clone());
    out.insert("includeFiles".to_owned(), json!(files));
    out.insert("includeSettings".to_owned(), json!(settings));
    if boolean(input, "includeHistory") == Some(true) {
        out.insert("includeHistory".to_owned(), json!(true));
    }
    if let Some(messages) = boolean(input, "includeChannelMessages") {
        out.insert("includeChannelMessages".to_owned(), json!(messages));
    }
    if boolean(input, "includeServerPreferences") == Some(true) {
        out.insert("includeServerPreferences".to_owned(), json!(true));
    }
    Ok(Value::Object(out))
}

/// `parseApplyInstanceTransferInput`.
pub fn parse_apply_input(value: &Value) -> Result<Value, String> {
    let input = record(value, "import request")?;
    if !is_identifier(input.get("token")) {
        return invalid("import token");
    }
    if !unique_list(input.get("keys"), AGENTS, is_import_key) {
        return invalid("agent selection");
    }
    let Some(settings) = boolean(input, "includeSettings") else { return invalid("import request") };
    if optional_boolean_bad(input, "includeServerPreferences") {
        return invalid("import request");
    }
    let server_preferences = boolean(input, "includeServerPreferences") == Some(true);
    if !non_empty(input.get("keys")) && !settings && !server_preferences {
        return invalid("import request");
    }
    let mut out = Map::new();
    out.insert("token".to_owned(), input["token"].clone());
    out.insert("keys".to_owned(), input["keys"].clone());
    out.insert("includeSettings".to_owned(), json!(settings));
    if server_preferences {
        out.insert("includeServerPreferences".to_owned(), json!(true));
    }
    Ok(Value::Object(out))
}

/// `parseCopyInstanceAgentsInput`.
pub fn parse_copy_input(value: &Value) -> Result<Value, String> {
    let input = record(value, "copy request")?;
    if !is_identifier(input.get("fromServerId")) {
        return invalid("source server");
    }
    if !unique_list(input.get("agentIds"), AGENTS, is_identifier) || !non_empty(input.get("agentIds")) {
        return invalid("agent selection");
    }
    Ok(json!({ "fromServerId": input["fromServerId"], "agentIds": input["agentIds"] }))
}

/// `stringPayload("token")`: `requireString(value, "token", INPUT_LIMITS.identifier)`.
pub fn parse_token(value: &Value) -> Result<String, String> {
    let Some(text) = value.as_str().filter(|text| !js_trim(text).is_empty()) else {
        return Err("token is required.".to_owned());
    };
    if js_len(text) > IDENTIFIER {
        return Err("token is too long.".to_owned());
    }
    Ok(text.to_owned())
}
