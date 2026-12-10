//! `ConversationReadStore` (`src/backend/conversation-read-store.ts`): the read cursor of each member in each thread
//! (`projection_thread_reads`), the unread count after it, and the `thread-read.initialized` / `thread-read.marked`
//! events of each saved cursor.
//!
//! The SQL is the statement catalogue of `codebot_db::channels` (`db:channels.q` and `db:channels.saveThreadRead`),
//! the same statements that the TypeScript store runs (directly, or through Rust when the channels area goes to Rust).
//! Each function runs on the open database, in one call of [`crate::store::StoreDb::with`], as the TypeScript store
//! runs synchronously. A failure is the TypeScript error: the store's own texts for a malformed row, the catalogue text
//! of `error.backend.readBoundaryUnavailable`, or the SQLite error.
use crate::admin::js_object::JsObject;
use codebot_db::schema::{DbError, Result};
use codebot_db::store::CodeBotDb;
use serde_json::{Value, json};

/// `READ_EXCLUDED_ITEM_TYPES` (`@codebot/contracts/conversation-read`).
pub const READ_EXCLUDED_ITEM_TYPES: [&str; 11] = [
    "commentary",
    "plan",
    "subagents",
    "memory-changes",
    "plan-continuation",
    "no-answer-notice",
    "instructions-change",
    "routine_quiet_answer",
    "agent_attachment",
    "agent-exchange",
    "context-reset",
];

/// `READ_EXCLUDED_ITEM_TYPE_PREFIXES`.
pub const READ_EXCLUDED_ITEM_TYPE_PREFIXES: [&str; 9] = [
    "visual-reply:",
    "skill-event:",
    "routine-event:",
    "routine-run-event:",
    "hosted-site-event:",
    "marketplace-suggestion:",
    "setting-link:",
    "model-switch:",
    "sign-in-failure:",
];

/// `itemTypeCountsAsUnread(itemType)`: a message with no item type counts.
pub fn item_type_counts_as_unread(item_type: Option<&str>) -> bool {
    let Some(item_type) = item_type else { return true };
    !READ_EXCLUDED_ITEM_TYPES.contains(&item_type)
        && !READ_EXCLUDED_ITEM_TYPE_PREFIXES.iter().any(|prefix| item_type.starts_with(prefix))
}

/// `UNREAD_FILTER`.
fn unread_filter() -> String {
    let mut parts = vec!["author != 'user'".to_string()];
    parts.extend(READ_EXCLUDED_ITEM_TYPES.iter().map(|item_type| format!("COALESCE(item_type, '') != '{item_type}'")));
    parts.extend(READ_EXCLUDED_ITEM_TYPE_PREFIXES.iter().map(|prefix| format!("COALESCE(item_type, '') NOT LIKE '{prefix}%'")));
    parts.join(" AND ")
}

/// `ConversationReadState`: `{ unreadCount, firstUnreadMessageId, throughMessageId }`.
fn read_state(unread_count: Value, first_unread_message_id: Option<String>, through_message_id: Option<String>) -> Value {
    json!({ "unreadCount": unread_count, "firstUnreadMessageId": first_unread_message_id, "throughMessageId": through_message_id })
}

/// `emptyReadState()`.
pub fn empty_read_state() -> Value {
    read_state(json!(0), None, None)
}

fn malformed(text: &str) -> DbError {
    DbError::Message(text.to_string())
}

/// A JavaScript truthy text (`threadId`, a cursor): present and not empty.
fn truthy(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// One statement of the catalogue: the row (`get`), or `Value::Null` when there is none.
fn query(db: &CodeBotDb, op: &str, args: Vec<Value>) -> Result<Value> {
    codebot_db::channels::call(db, "q", &json!({ "op": op, "args": args }))
}

/// `MessageOrderKey`: `[groupStart, groupFirst, groupId, turnRank, createdAt, ordinal, messageId]`.
type OrderKey = Vec<Value>;

/// `#storedCursor(threadId, memberId)`: `None` when there is no row (TS `undefined`), else the cursor.
fn stored_cursor(db: &CodeBotDb, thread_id: &str, member_id: &str) -> Result<Option<Option<String>>> {
    let row = query(db, "readStored", vec![json!(thread_id), json!(member_id)])?;
    if row.is_null() {
        return Ok(None);
    }
    let Some(fields) = row.as_object() else {
        return Err(malformed("The stored conversation read state is malformed."));
    };
    match fields.get("through_message_id") {
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(cursor)) => Ok(Some(Some(cursor.clone()))),
        _ => Err(malformed("The stored conversation read cursor is malformed.")),
    }
}

/// `#messageExists(threadId, messageId)`.
fn message_exists(db: &CodeBotDb, thread_id: &str, message_id: &str) -> Result<bool> {
    Ok(!query(db, "messageExists", vec![json!(thread_id), json!(message_id)])?.is_null())
}

/// `#messageOrderKey(threadId, messageId)`.
fn message_order_key(db: &CodeBotDb, thread_id: &str, message_id: &str) -> Result<Option<OrderKey>> {
    let row = query(db, "orderKey", vec![json!(thread_id), json!(message_id)])?;
    if row.is_null() {
        return Ok(None);
    }
    let invalid = || malformed("The conversation message order is malformed.");
    let fields = row.as_object().ok_or_else(invalid)?;
    let columns = [
        ("group_start", true),
        ("group_first", false),
        ("group_id", true),
        ("turn_rank", false),
        ("created_at", true),
        ("ordinal", false),
        ("message_id", true),
    ];
    let mut key = Vec::with_capacity(columns.len());
    for (column, text) in columns {
        let value = fields.get(column).ok_or_else(invalid)?;
        if (text && !value.is_string()) || (!text && !value.is_number()) {
            return Err(invalid());
        }
        key.push(value.clone());
    }
    Ok(Some(key))
}

/// `#isAfter(threadId, candidateMessageId, boundary)`.
fn is_after(db: &CodeBotDb, thread_id: &str, candidate: &str, boundary: Option<&OrderKey>) -> Result<bool> {
    let Some(boundary) = boundary else { return Ok(false) };
    let mut args = vec![json!(thread_id), json!(candidate)];
    args.extend(boundary.iter().cloned());
    Ok(!query(db, "isAfter", args)?.is_null())
}

/// A row with a `message_id` text, or `None` for no row.
fn message_id_of(row: Value, text: &str) -> Result<Option<String>> {
    if row.is_null() {
        return Ok(None);
    }
    match row.get("message_id") {
        Some(Value::String(id)) if row.is_object() => Ok(Some(id.clone())),
        _ => Err(malformed(text)),
    }
}

/// `#messageBefore(threadId, boundary)`.
fn message_before(db: &CodeBotDb, thread_id: &str, boundary: &OrderKey) -> Result<Option<String>> {
    let mut args = vec![json!(thread_id)];
    args.extend(boundary.iter().cloned());
    message_id_of(query(db, "messageBefore", args)?, "The previous conversation message is malformed.")
}

/// `#latestMessageId(threadId)`.
fn latest_message_id(db: &CodeBotDb, thread_id: &str) -> Result<Option<String>> {
    message_id_of(query(db, "latestMessage", vec![json!(thread_id)])?, "The latest conversation message is malformed.")
}

/// `#stateFromDatabase(threadId, throughMessageId)`.
fn state_from_database(db: &CodeBotDb, thread_id: &str, through: Option<&str>) -> Result<Value> {
    let boundary = match truthy(through) {
        Some(through) => message_order_key(db, thread_id, through)?,
        None => None,
    };
    let mut args = vec![json!(thread_id)];
    let op = match &boundary {
        Some(boundary) => {
            args.extend(boundary.iter().cloned());
            "unreadFirstAfter"
        }
        None => "unreadFirst",
    };
    let row = codebot_db::channels::call(db, "q", &json!({ "op": op, "args": args, "filter": unread_filter() }))?;
    let through = through.map(str::to_string);
    if row.is_null() {
        return Ok(read_state(json!(0), None, through));
    }
    match (row.as_object(), row.get("message_id"), row.get("unread_count")) {
        (Some(_), Some(Value::String(first)), Some(count)) if count.is_number() => {
            Ok(read_state(count.clone(), Some(first.clone()), through))
        }
        _ => Err(malformed("The conversation unread count is malformed.")),
    }
}

/// `#migrationCursor(threadId)`.
fn migration_cursor(db: &CodeBotDb, thread_id: &str) -> Result<Option<String>> {
    let row = query(db, "readBaseline", vec![json!(thread_id)])?;
    if row.is_null() {
        return Ok(None);
    }
    if !row.is_object() {
        return Err(malformed("The conversation read baseline is malformed."));
    }
    match row.get("through_message_id") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(cursor)) => Ok(Some(cursor.clone())),
        _ => Err(malformed("The conversation read baseline cursor is malformed.")),
    }
}

/// `#saveCursor(threadId, memberId, throughMessageId, event)`: nothing when the stored cursor is the same.
fn save_cursor(db: &CodeBotDb, thread_id: &str, member_id: &str, through: Option<&str>, event: &str) -> Result<()> {
    if stored_cursor(db, thread_id, member_id)? == Some(through.map(str::to_string)) {
        return Ok(());
    }
    let updated_at = codebot_db::schema::now_iso();
    codebot_db::channels::call(
        db,
        "saveThreadRead",
        &json!({
            "commandId": format!("thread-read:{event}:{thread_id}:{member_id}:{}", uuid::Uuid::new_v4()),
            "event": event,
            "threadId": thread_id,
            "memberId": member_id,
            "throughMessageId": through,
            "updatedAt": updated_at,
            "payloadJson": json!({ "threadId": thread_id, "memberId": member_id, "throughMessageId": through }).to_string(),
        }),
    )?;
    Ok(())
}

/// `#withSupportedCursor(threadId, state, options)`: the cursor moves back to the last message that the page shows.
fn with_supported_cursor(db: &CodeBotDb, thread_id: &str, mut state: Value, options: &Value) -> Result<Value> {
    let through = state.get("throughMessageId").and_then(Value::as_str).map(str::to_string);
    let supported =
        codebot_db::conversation_queries::supported_conversation_cursor(db.connection(), thread_id, through.as_deref(), options)?;
    state["throughMessageId"] = json!(supported);
    Ok(state)
}

/// The messages of a `ConversationSnapshot`.
fn snapshot_messages(snapshot: &Value) -> &[Value] {
    snapshot.get("messages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn message_id(message: &Value) -> Option<&str> {
    message.get("id").and_then(Value::as_str)
}

/// `snapshot.messages.findIndex((message) => message.id === id)`, `-1` when there is none.
fn index_of(messages: &[Value], id: &str) -> i64 {
    messages.iter().position(|message| message_id(message) == Some(id)).map_or(-1, |index| index as i64)
}

/// `stateFromSnapshot(snapshot, throughMessageId)`.
fn state_from_snapshot(snapshot: &Value, through: Option<&str>) -> Value {
    let messages = snapshot_messages(snapshot);
    let through_index = truthy(through).map_or(-1, |through| index_of(messages, through));
    let start = usize::try_from(through_index + 1).unwrap_or(0);
    let unread: Vec<&Value> = messages
        .iter()
        .skip(start)
        .filter(|message| {
            message.get("author").and_then(Value::as_str) != Some("user")
                && item_type_counts_as_unread(message.get("itemType").and_then(Value::as_str))
        })
        .collect();
    let first = unread.first().and_then(|message| message_id(message)).map(str::to_string);
    read_state(json!(unread.len()), first, through.map(str::to_string))
}

/// The thread of a snapshot, when it has one (`snapshot.threadId` truthy).
fn snapshot_thread(snapshot: &Value) -> Option<&str> {
    truthy(snapshot.get("threadId").and_then(Value::as_str))
}

/// The id of the last message of a snapshot (`snapshot.messages.at(-1)?.id ?? null`).
fn last_message_id(snapshot: &Value) -> Option<String> {
    snapshot_messages(snapshot).last().and_then(message_id).map(str::to_string)
}

/// `listStates(memberId, agents, options)`: each agent's state (`agents`: `(id, threadId)`), in the key order of
/// `Object.fromEntries`.
pub fn list_states(db: &CodeBotDb, member_id: &str, agents: &[(String, Option<String>)], options: &Value) -> Result<Value> {
    let mut states = JsObject::new();
    for (agent_id, thread_id) in agents {
        states.insert(agent_id.clone(), read_state_for_thread(db, member_id, thread_id.as_deref(), options)?);
    }
    Ok(states.to_json())
}

/// `readStateForThread(memberId, threadId, options)`: the stored cursor (a new member starts at the migration
/// baseline, or at the latest message when the baseline is gone; a cursor whose message is gone moves to the latest).
pub fn read_state_for_thread(db: &CodeBotDb, member_id: &str, thread_id: Option<&str>, options: &Value) -> Result<Value> {
    let Some(thread_id) = truthy(thread_id) else { return Ok(empty_read_state()) };
    let state = match stored_cursor(db, thread_id, member_id)? {
        None => {
            let baseline = migration_cursor(db, thread_id)?;
            let initial = match truthy(baseline.as_deref()) {
                Some(cursor) if !message_exists(db, thread_id, cursor)? => latest_message_id(db, thread_id)?,
                _ => baseline,
            };
            save_cursor(db, thread_id, member_id, initial.as_deref(), "initialized")?;
            state_from_database(db, thread_id, initial.as_deref())?
        }
        Some(Some(stored)) if !message_exists(db, thread_id, &stored)? => {
            let latest = latest_message_id(db, thread_id)?;
            save_cursor(db, thread_id, member_id, latest.as_deref(), "initialized")?;
            state_from_database(db, thread_id, latest.as_deref())?
        }
        Some(stored) => state_from_database(db, thread_id, stored.as_deref())?,
    };
    with_supported_cursor(db, thread_id, state, options)
}

/// `adoptMemberState(sourceMemberId, targetMemberId)`: the target gets each cursor of the source that it lacks.
pub fn adopt_member_state(db: &CodeBotDb, source_member_id: &str, target_member_id: &str) -> Result<()> {
    if source_member_id == target_member_id {
        return Ok(());
    }
    let rows = codebot_db::channels::call(db, "q", &json!({ "op": "readOfMember", "args": [source_member_id] }))?;
    let Some(rows) = rows.as_array() else {
        return Err(malformed("The conversation read states are malformed."));
    };
    for row in rows {
        let Some(thread_id) = row.as_object().and_then(|_| row.get("thread_id")).and_then(Value::as_str) else {
            return Err(malformed("The conversation read state is malformed."));
        };
        let cursor = match row.get("through_message_id") {
            Some(Value::Null) => None,
            Some(Value::String(cursor)) => Some(cursor.as_str()),
            _ => return Err(malformed("The conversation read cursor is malformed.")),
        };
        if stored_cursor(db, thread_id, target_member_id)?.is_none() {
            save_cursor(db, thread_id, target_member_id, cursor, "initialized")?;
        }
    }
    Ok(())
}

/// `readState(memberId, snapshot)`: the state of a conversation snapshot (its messages give the count).
pub fn read_state_of_snapshot(db: &CodeBotDb, member_id: &str, snapshot: &Value) -> Result<Value> {
    let Some(thread_id) = snapshot_thread(snapshot) else { return Ok(empty_read_state()) };
    let messages = snapshot_messages(snapshot);
    let initial = match stored_cursor(db, thread_id, member_id)? {
        None => {
            let baseline = migration_cursor(db, thread_id)?;
            match truthy(baseline.as_deref()) {
                Some(cursor) if index_of(messages, cursor) < 0 => last_message_id(snapshot),
                _ => baseline,
            }
        }
        Some(Some(stored)) if index_of(messages, &stored) < 0 => last_message_id(snapshot),
        Some(stored) => return Ok(state_from_snapshot(snapshot, stored.as_deref())),
    };
    save_cursor(db, thread_id, member_id, initial.as_deref(), "initialized")?;
    Ok(state_from_snapshot(snapshot, initial.as_deref()))
}

/// The text of `error.backend.readBoundaryUnavailable`.
fn boundary_unavailable() -> DbError {
    DbError::Message(crate::texts::text("error.backend.readBoundaryUnavailable"))
}

/// `markRead(memberId, snapshot, throughMessageId, options)`: the cursor never moves back.
pub fn mark_read(db: &CodeBotDb, member_id: &str, snapshot: &Value, through: Option<&str>, options: &Value) -> Result<Value> {
    let Some(thread_id) = snapshot_thread(snapshot) else { return Ok(empty_read_state()) };
    let messages = snapshot_messages(snapshot);
    let requested_index = truthy(through).map_or(-1, |through| index_of(messages, through));
    if truthy(through).is_some() && requested_index < 0 {
        return Err(boundary_unavailable());
    }
    let stored = stored_cursor(db, thread_id, member_id)?.flatten();
    let stored_index = truthy(stored.as_deref()).map_or(-1, |stored| index_of(messages, stored));
    let next = if stored_index > requested_index { stored } else { through.map(str::to_string) };
    save_cursor(db, thread_id, member_id, next.as_deref(), "marked")?;
    with_supported_cursor(db, thread_id, state_from_snapshot(snapshot, next.as_deref()), options)
}

/// `markReadForThread(memberId, threadId, throughMessageId, options)`: an unknown message changes nothing; the
/// cursor never moves back.
pub fn mark_read_for_thread(
    db: &CodeBotDb,
    member_id: &str,
    thread_id: Option<&str>,
    through: Option<&str>,
    options: &Value,
) -> Result<Value> {
    let Some(thread_id) = truthy(thread_id) else { return Ok(empty_read_state()) };
    let requested = match truthy(through) {
        Some(through) => message_order_key(db, thread_id, through)?,
        None => None,
    };
    if truthy(through).is_some() && requested.is_none() {
        return read_state_for_thread(db, member_id, Some(thread_id), options);
    }
    let stored = stored_cursor(db, thread_id, member_id)?.flatten();
    let mut next = through.map(str::to_string);
    if let Some(stored) = truthy(stored.as_deref())
        && (truthy(through).is_none() || is_after(db, thread_id, stored, requested.as_ref())?)
    {
        next = Some(stored.to_string());
    }
    save_cursor(db, thread_id, member_id, next.as_deref(), "marked")?;
    let state = state_from_database(db, thread_id, next.as_deref())?;
    with_supported_cursor(db, thread_id, state, options)
}

/// `markUnread(memberId, snapshot)`: no message is read.
pub fn mark_unread(db: &CodeBotDb, member_id: &str, snapshot: &Value) -> Result<Value> {
    let Some(thread_id) = snapshot_thread(snapshot) else { return Ok(empty_read_state()) };
    save_cursor(db, thread_id, member_id, None, "marked")?;
    Ok(state_from_snapshot(snapshot, None))
}

/// `markUnreadForThread(memberId, threadId, fromMessageId, options)`: the messages from `fromMessageId` on (all with
/// none) are unread.
pub fn mark_unread_for_thread(
    db: &CodeBotDb,
    member_id: &str,
    thread_id: Option<&str>,
    from: Option<&str>,
    options: &Value,
) -> Result<Value> {
    let Some(thread_id) = truthy(thread_id) else { return Ok(empty_read_state()) };
    let from_key = match truthy(from) {
        Some(from) => message_order_key(db, thread_id, from)?,
        None => None,
    };
    if truthy(from).is_some() && from_key.is_none() {
        return Err(boundary_unavailable());
    }
    let through = match &from_key {
        Some(key) => message_before(db, thread_id, key)?,
        None => None,
    };
    save_cursor(db, thread_id, member_id, through.as_deref(), "marked")?;
    let state = state_from_database(db, thread_id, through.as_deref())?;
    with_supported_cursor(db, thread_id, state, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_types_that_count() {
        assert!(item_type_counts_as_unread(None));
        assert!(item_type_counts_as_unread(Some("message")));
        assert!(!item_type_counts_as_unread(Some("commentary")));
        assert!(!item_type_counts_as_unread(Some("visual-reply:chart")));
        assert!(unread_filter().starts_with("author != 'user' AND COALESCE(item_type, '') != 'commentary'"));
        assert!(unread_filter().ends_with("COALESCE(item_type, '') NOT LIKE 'sign-in-failure:%'"));
    }

    #[test]
    fn snapshot_states() {
        let snapshot = json!({ "threadId": "t", "messages": [
            { "id": "m1", "author": "user" },
            { "id": "m2", "author": "assistant", "itemType": "commentary" },
            { "id": "m3", "author": "assistant" },
            { "id": "m4", "author": "assistant" },
        ]});
        assert_eq!(state_from_snapshot(&snapshot, None), json!({ "unreadCount": 2, "firstUnreadMessageId": "m3", "throughMessageId": null }));
        assert_eq!(state_from_snapshot(&snapshot, Some("m3")), json!({ "unreadCount": 1, "firstUnreadMessageId": "m4", "throughMessageId": "m3" }));
        assert_eq!(state_from_snapshot(&snapshot, Some("gone")), json!({ "unreadCount": 2, "firstUnreadMessageId": "m3", "throughMessageId": "gone" }));
    }
}
