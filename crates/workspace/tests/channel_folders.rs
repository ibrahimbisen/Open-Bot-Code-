//! Replays the channel folder cases recorded from the TypeScript `ChannelStore.memberFolders`
//! (tools/record-channel-folders.ts) against `channel_member_folders`, on the same table and the same stored JSON.
use codebot_workspace::channel_folders::channel_member_folders;
use rusqlite::Connection;
use serde_json::Value;
use std::path::PathBuf;

/// The table of migration 18 (`CHANNEL_SCHEMA_SQL`), the part this reads.
const TABLE: &str = "CREATE TABLE projection_channels (channel_id TEXT PRIMARY KEY, channel_json TEXT NOT NULL CHECK(json_valid(channel_json)))";

#[test]
fn recorded_channel_folders_replay() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/channel-folders.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 6);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let connection = Connection::open_in_memory().unwrap();
        connection.execute(TABLE, []).unwrap();
        for (index, row) in case["rows"].as_array().unwrap().iter().enumerate() {
            connection.execute("INSERT INTO projection_channels (channel_id, channel_json) VALUES (?1, ?2)", (format!("row-{index}"), row.as_str().unwrap())).unwrap();
        }
        let folders = channel_member_folders(&connection).unwrap();
        for (agent, expected) in case["folders"].as_object().unwrap() {
            let expected: Vec<String> = serde_json::from_value(expected.clone()).unwrap();
            let got = folders.get(agent).cloned().unwrap_or_default();
            assert_eq!(got, expected, "{name}: folders of {agent}");
        }
    }
}
