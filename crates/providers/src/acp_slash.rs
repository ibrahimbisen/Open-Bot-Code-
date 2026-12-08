//! Slash command rows an ACP agent announces (`available_commands_update`), ported from
//! `decodeAcpAvailableCommands` in `src/backend/slash-commands/slash-command-rows.ts`.

use serde::Serialize;
use serde_json::Value;

use crate::acp_config::js_trim;

const MAX_COMMANDS: usize = 2_000;
const MAX_NAME: usize = 200;
const MAX_DESCRIPTION: usize = 2_000;
const MAX_ARGUMENT_HINT: usize = 400;

/// One slash command row (same JSON as the TS `EngineSlashCommand`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub aliases: Vec<String>,
    pub builtin: bool,
    pub terminal_only: bool,
    pub skill: bool,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Trim, then cut to `limit` UTF-16 units (limit - 1 units plus an ellipsis).
fn bounded(value: Option<&Value>, limit: usize) -> String {
    let Some(text) = value.and_then(Value::as_str) else { return String::new() };
    let text = js_trim(text);
    if utf16_len(text) <= limit {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        used += c.len_utf16();
        if used > limit - 1 {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

fn command_name(value: Option<&Value>) -> Option<String> {
    let name = js_trim(value?.as_str()?).trim_start_matches('/');
    let bad = name.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}');
    (!name.is_empty() && utf16_len(name) <= MAX_NAME && !bad).then(|| name.to_string())
}

/// Rows from the agent's `availableCommands` value; unnamed or odd rows are dropped,
/// the first row of a name wins, and at most 2000 rows are kept.
pub fn decode_acp_available_commands(value: &Value) -> Vec<SlashCommand> {
    let Some(rows) = value.as_array() else { return Vec::new() };
    let mut out: Vec<SlashCommand> = Vec::new();
    for row in rows {
        if !row.is_object() {
            continue;
        }
        let Some(name) = command_name(row.get("name")) else { continue };
        let input = row.get("input").filter(|v| v.is_object());
        if out.iter().any(|known| known.name == name) {
            continue;
        }
        out.push(SlashCommand {
            name,
            description: bounded(row.get("description"), MAX_DESCRIPTION),
            argument_hint: bounded(input.and_then(|i| i.get("hint")), MAX_ARGUMENT_HINT),
            aliases: Vec::new(),
            builtin: false,
            terminal_only: false,
            skill: false,
        });
        if out.len() == MAX_COMMANDS {
            break;
        }
    }
    out
}

/// The rows the ACP SDK hands to the client: a row without a text `name` and a text `description` fails the
/// SDK's schema and is dropped before `decodeAcpAvailableCommands` sees the list (seen with the TS client).
pub fn sdk_available_commands(value: &Value) -> Value {
    match value.as_array() {
        Some(rows) => Value::Array(
            rows.iter()
                .filter(|row| row.get("name").is_some_and(Value::is_string) && row.get("description").is_some_and(Value::is_string))
                .cloned()
                .collect(),
        ),
        None => value.clone(),
    }
}
