//! The channel folders of each agent: port of `ChannelStore.memberFolders` (src/backend/channel-store.ts).
//!
//! A channel can name up to 8 folders; every member agent of a channel that is not archived gets them, after its own
//! folders (`effectiveAgentFolders` in src/backend/agent/workspace-sandbox.ts), so they are in its explorer scope too
//! (`explorerScopeFolders`: working folder, project folders, extra folders, channel folders, first one wins).
//!
//! The TypeScript app sends the folders of a scope with every explorer request. This is for hosts that read the app
//! data themselves (the sidecar and the Tauri shell, crates/core `app_config`). Same query and same checks as the
//! TypeScript code; tests/channel_folders.rs replays cases recorded from it (tools/record-channel-folders.ts).
use crate::limits;
use rusqlite::Connection;
use rusqlite::types::Value as SqlValue;
use serde_json::Value;
use std::collections::HashMap;

/// The query of `#readMemberFolders`.
pub const MEMBER_FOLDERS_SQL: &str = "SELECT json_extract(channel_json, '$.folders') AS folders, json_extract(channel_json, '$.members') AS members, json_extract(channel_json, '$.archived') AS archived FROM projection_channels WHERE json_array_length(channel_json, '$.folders') > 0 ORDER BY rowid";

/// `CHANNEL_FOLDER_LIMIT` of packages/contracts/src/ipc-channel-folders.ts.
pub const CHANNEL_FOLDER_LIMIT: usize = 8;

/// The JSON of a column, read like `JSON.parse`: the app stores `JSON.stringify` text, which keeps a lone UTF-16
/// surrogate (possible in a Windows path) as an escape that serde_json refuses; it becomes U+FFFD here.
fn parse_json(text: &str) -> Option<Value> {
    codebot_bridge::line_json::parse_value(text.as_bytes()).ok()
}

/// `storedFolders`: a JSON array of at most 8 paths, each 1 to 4096 UTF-16 units long; anything else counts as none.
fn stored_folders(value: &SqlValue) -> Option<Vec<String>> {
    let SqlValue::Text(text) = value else { return None };
    let Some(Value::Array(items)) = parse_json(text) else { return None };
    if items.len() > CHANNEL_FOLDER_LIMIT {
        return None;
    }
    items
        .into_iter()
        .map(|item| match item {
            Value::String(path) if !path.is_empty() && path.encode_utf16().count() <= limits::INPUT_PATH => Some(path),
            _ => None,
        })
        .collect()
}

/// `storedMemberAgentIds`: the string `agentId` of every member object.
fn stored_member_ids(value: &SqlValue) -> Vec<String> {
    let SqlValue::Text(text) = value else { return Vec::new() };
    match parse_json(text) {
        Some(Value::Array(members)) => members.iter().filter_map(|member| member.as_object()?.get("agentId")?.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// `row.archived === true || row.archived === 1`: SQLite gives JSON `true` as the integer 1.
fn archived(value: &SqlValue) -> bool {
    match value {
        SqlValue::Integer(number) => *number == 1,
        SqlValue::Real(number) => *number == 1.0,
        _ => false,
    }
}

/// The channel folders of every agent that has some. A database without the channel table (older than the
/// channels migration) has none.
pub fn channel_member_folders(connection: &Connection) -> rusqlite::Result<HashMap<String, Vec<String>>> {
    let mut folders: HashMap<String, Vec<String>> = HashMap::new();
    let has_table: bool =
        connection.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'projection_channels')", [], |row| row.get(0))?;
    if !has_table {
        return Ok(folders);
    }
    let mut statement = connection.prepare(MEMBER_FOLDERS_SQL)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (paths, members, flag): (SqlValue, SqlValue, SqlValue) = (row.get(0)?, row.get(1)?, row.get(2)?);
        // `memberFolderSource`: an archived channel or one without valid folders gives nothing.
        let Some(paths) = stored_folders(&paths).filter(|paths| !paths.is_empty()) else { continue };
        if archived(&flag) {
            continue;
        }
        for agent in stored_member_ids(&members) {
            let known = folders.entry(agent).or_default();
            // Checked against the folders before this channel, like the TypeScript filter.
            let added: Vec<String> = paths.iter().filter(|path| !known.contains(path)).cloned().collect();
            known.extend(added);
        }
    }
    Ok(folders)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nothing_without_the_channel_table() {
        let connection = Connection::open_in_memory().unwrap();
        assert!(channel_member_folders(&connection).unwrap().is_empty());
    }

    #[test]
    fn checks_folders_members_and_archived_like_the_ts_code() {
        let text = |value: &str| SqlValue::Text(value.to_owned());
        assert_eq!(stored_folders(&text(r#"["/a","/b"]"#)), Some(vec!["/a".to_owned(), "/b".to_owned()]));
        assert_eq!(stored_folders(&text(r#"["/a",""]"#)), None, "an empty path spoils the list");
        assert_eq!(stored_folders(&text(r#"["/a",1]"#)), None);
        assert_eq!(stored_folders(&text(&serde_json::to_string(&vec!["/x"; 9]).unwrap())), None, "more than 8");
        assert_eq!(stored_folders(&SqlValue::Integer(1)), None);
        // 4096 UTF-16 units: an emoji counts twice, like `string.length`.
        let long = "\u{1f600}".repeat(2048);
        assert!(stored_folders(&text(&serde_json::to_string(&vec![long.clone()]).unwrap())).is_some());
        assert!(stored_folders(&text(&serde_json::to_string(&vec![format!("{long}a")]).unwrap())).is_none());
        // `JSON.stringify` of a path with a lone surrogate: JS keeps the channel, so it is kept here too.
        assert_eq!(stored_folders(&text(r#"["/ok","/bad\ud800"]"#)), Some(vec!["/ok".to_owned(), "/bad\u{fffd}".to_owned()]));
        assert_eq!(stored_member_ids(&text(r#"[{"agentId":"a"},{"agentId":2},"b",null,[{"agentId":"c"}],{"agentId":"d"}]"#)), ["a", "d"]);
        assert!(stored_member_ids(&text(r#"{"agentId":"a"}"#)).is_empty());
        assert!(archived(&SqlValue::Integer(1)) && archived(&SqlValue::Real(1.0)));
        assert!(!archived(&SqlValue::Integer(0)) && !archived(&text("true")) && !archived(&SqlValue::Null));
    }
}
