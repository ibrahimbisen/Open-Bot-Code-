//! Projects (`projects/project-store.ts`, `projects/project-chat-queries.ts`; tables `cb_projects`, `cb_project_chats`
//! and the chat reads over `projection_agent_threads`), behind `CODEBOT_RUST_DB_PROJECTS`.
//!
//! TypeScript validates (`isProjectSummary`), decodes rows, makes ids and the clock and builds the event payload text
//! (`payloadJson`, `JSON.stringify` of the payload, stored byte for byte). Rust runs the SQL. Reads are the statement
//! catalogue (`db:projects.q`, `{op, args}`). Each TS `dispatch` is one endpoint: `create`, `update`, `delete`,
//! `setChat`, `forgetChats` (event, projection write and receipt in one transaction; a repeated command id replays the
//! stored result). `chatSearch` builds the message filter from the item type lists TypeScript sends (they come from the
//! contracts), so the type names live in one place.

use crate::area_sql::{Mode, delete_aggregate_history, flag, opt, run_catalogue, s};
use crate::schema::{DbError, Result, now_iso};
use crate::store::{CodeBotDb, DispatchOutcome, EventInput};
use crate::store::{COLLAPSE_WHITESPACE_FUNCTION, LOWERCASE_FUNCTION};
use rusqlite::{params, types::Value as Sql};
use serde_json::{Value, json};

pub const METHODS: &[&str] = &["q", "create", "update", "delete", "setChat", "forgetChats", "chatSearch"];

const CHAT_COLUMNS: &str = "thread.thread_id, COALESCE(thread.legacy_task_id, thread.thread_id) AS task_id, thread.agent_id,
  thread.title, thread.outcome, thread.error, thread.created_at, thread.updated_at, thread.archived_at,
  COALESCE(chat.user_archived, 0) AS user_archived, COALESCE(chat.pinned, 0) AS pinned,
  chat.unseen_outcome, chat.runtime_json";

const CHAT_SOURCE: &str = "projection_agent_threads thread
  LEFT JOIN cb_project_chats chat ON chat.thread_id = thread.thread_id";

const PROJECT_CHAT: &str = "thread.routine_id IS NULL AND thread.agent_id IN (SELECT value FROM json_each(?))";

pub fn statement(op: &str) -> Option<(Mode, String)> {
    let get = |sql: &str| Some((Mode::Get, sql.to_string()));
    let all = |sql: &str| Some((Mode::All, sql.to_string()));
    match op {
        // project-store.ts
        "list" => all("SELECT * FROM cb_projects ORDER BY created_at, project_id"),
        "get" => get("SELECT * FROM cb_projects WHERE project_id = ?"),
        "count" => get("SELECT COUNT(*) AS count FROM cb_projects"),
        "chat" => get("SELECT * FROM cb_project_chats WHERE thread_id = ?"),
        "chatsWithoutThread" => all(
            "SELECT thread_id FROM cb_project_chats
             WHERE thread_id NOT IN (SELECT thread_id FROM projection_agent_threads)
             ORDER BY thread_id LIMIT 500",
        ),
        // project-chat-queries.ts
        "cqPage" => all(&format!(
            "SELECT {CHAT_COLUMNS} FROM {CHAT_SOURCE}
           WHERE {PROJECT_CHAT}
             AND (? = 'include' OR COALESCE(chat.user_archived, 0) = ?)
             AND (? IS NULL
               OR COALESCE(chat.pinned, 0) < ?
               OR (COALESCE(chat.pinned, 0) = ?
                 AND (thread.updated_at < ? OR (thread.updated_at = ? AND thread.thread_id > ?))))
           ORDER BY COALESCE(chat.pinned, 0) DESC, thread.updated_at DESC, thread.thread_id
           LIMIT ?"
        )),
        "cqChat" => get(&format!(
            "SELECT {CHAT_COLUMNS} FROM {CHAT_SOURCE}
           WHERE thread.agent_id = ? AND thread.routine_id IS NULL
             AND (thread.legacy_task_id = ? OR (thread.legacy_task_id IS NULL AND thread.thread_id = ?))"
        )),
        "cqChatsOfThreads" => all(&format!(
            "SELECT {CHAT_COLUMNS} FROM {CHAT_SOURCE}
           WHERE thread.routine_id IS NULL AND thread.thread_id IN (SELECT value FROM json_each(?))"
        )),
        "cqCounts" => all(&format!(
            "SELECT thread.agent_id, COUNT(*) AS count FROM projection_agent_threads thread
             WHERE {PROJECT_CHAT} GROUP BY thread.agent_id"
        )),
        "cqThreadIds" => all("SELECT thread_id FROM projection_agent_threads WHERE agent_id IN (SELECT value FROM json_each(?))"),
        "cqUnseen" => all(
            "SELECT chat.thread_id, thread.agent_id, chat.unseen_outcome
           FROM cb_project_chats chat
           JOIN projection_agent_threads thread ON thread.thread_id = chat.thread_id
           WHERE chat.unseen_outcome IS NOT NULL AND chat.user_archived = 0 AND thread.routine_id IS NULL",
        ),
        _ => None,
    }
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn list(value: &Value, key: &str) -> Vec<String> {
    value.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// `search`: `{agents, pattern, textFilter, textArgs, limit, offset, excludedTypes, excludedPrefixes}`. The SQL is the
/// TypeScript text; TypeScript decides the text filter (one or several terms) and sends its arguments.
fn chat_search(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let types = list(input, "excludedTypes").iter().map(|t| quoted(t)).collect::<Vec<_>>().join(", ");
    let prefixes: String = list(input, "excludedPrefixes")
        .iter()
        .map(|p| format!("\n  AND COALESCE(message.item_type, '') NOT LIKE {}", quoted(&format!("{p}%"))))
        .collect();
    let searched = format!(
        "COALESCE(json_extract(message.message_json, '$.delivery.status'), '') NOT IN ('queued', 'cancelled')
  AND message.author IN ('user', 'assistant')
  AND COALESCE(message.item_type, '') NOT IN ({types}){prefixes}"
    );
    let text = "json_extract(message.message_json, '$.text')";
    let text_match = format!("LOWER({text}) LIKE ? ESCAPE '\\'");
    let multiple = input.get("multipleTerms").and_then(Value::as_bool).unwrap_or(false);
    let text_filter = if multiple {
        format!("{text_match} AND LOWER({COLLAPSE_WHITESPACE_FUNCTION}({text})) LIKE ? ESCAPE '\\'")
    } else {
        text_match
    };
    let sql = format!(
        "WITH matches AS MATERIALIZED (
             SELECT thread.thread_id AS match_thread_id, 'title' AS kind, NULL AS message_id, thread.title AS text,
               thread.updated_at AS at, 0 AS ordinal
             FROM projection_agent_threads thread
             WHERE {PROJECT_CHAT}
               AND {LOWERCASE_FUNCTION}({COLLAPSE_WHITESPACE_FUNCTION}(thread.title)) LIKE ? ESCAPE '\\'
             UNION ALL
             SELECT thread.thread_id, 'message', message.message_id, {text}, message.created_at, message.ordinal
             FROM projection_thread_messages message
             JOIN projection_agent_threads thread ON thread.thread_id = message.thread_id
             WHERE {PROJECT_CHAT}
               AND {text_filter}
               AND {searched}
           )
           SELECT found.kind, found.message_id, found.text, found.at, {CHAT_COLUMNS}
           FROM (
             SELECT * FROM matches
             ORDER BY at DESC, kind DESC, ordinal DESC, match_thread_id, message_id
             LIMIT ? OFFSET ?
           ) found
           JOIN projection_agent_threads thread ON thread.thread_id = found.match_thread_id
           LEFT JOIN cb_project_chats chat ON chat.thread_id = thread.thread_id
           ORDER BY found.at DESC, found.kind DESC, found.ordinal DESC, found.match_thread_id, found.message_id"
    );
    let args: Vec<Sql> = input.get("args").and_then(Value::as_array).map(|a| a.iter().map(crate::area_sql::sql_arg).collect()).unwrap_or_default();
    Ok(Value::Array(crate::area_sql::query(db.connection(), &sql, args)?))
}

fn event(input: &Value, aggregate_type: &str, aggregate_id: &str, event_type: &str) -> EventInput {
    EventInput {
        aggregate_type: aggregate_type.into(),
        aggregate_id: aggregate_id.into(),
        event_type: event_type.into(),
        payload_json: s(input, "payloadJson").to_string(),
        occurred_at: opt(input, "occurredAt").map(String::from),
    }
}

fn outcome(result: DispatchOutcome<Value>) -> Value {
    match result {
        DispatchOutcome::Done(value) | DispatchOutcome::Replayed(value) => value,
    }
}

fn nullable(value: &Value, key: &str) -> Option<String> {
    opt(value, key).map(String::from)
}

fn create(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let project = input.get("project").cloned().unwrap_or(Value::Null);
    let id = s(&project, "id").to_string();
    let created = db.dispatch(s(input, "commandId"), &[event(input, "project", &id, "project.created")], |db, sequences| {
        db.connection().execute(
            "INSERT INTO cb_projects
               (project_id, name, color, main_folder, additional_folders_json, access_level, default_runtime_json,
                reply_rule, instructions, agent_ids_json, agent_workspaces_json, owner_id, created_at, updated_at,
                archived_at, last_event_sequence)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                id,
                s(&project, "name"),
                nullable(&project, "color"),
                s(&project, "mainFolder"),
                s(&project, "additionalFoldersJson"),
                s(&project, "accessLevel"),
                nullable(&project, "defaultRuntimeJson"),
                nullable(&project, "replyRule"),
                s(&project, "instructions"),
                s(&project, "agentIdsJson"),
                s(&project, "agentWorkspacesJson"),
                nullable(&project, "ownerId"),
                s(&project, "createdAt"),
                s(&project, "updatedAt"),
                nullable(&project, "archivedAt"),
                sequences.first().copied().unwrap_or(0),
            ],
        )?;
        Ok(json!({ "projectId": id }))
    })?;
    Ok(outcome(created))
}

fn update(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let project = input.get("project").cloned().unwrap_or(Value::Null);
    let id = s(input, "projectId").to_string();
    let result = db.dispatch(s(input, "commandId"), &[event(input, "project", &id, s(input, "eventType"))], |db, sequences| {
        db.connection().execute(
            "UPDATE cb_projects
             SET name = ?, color = ?, main_folder = ?, additional_folders_json = ?, access_level = ?,
                 default_runtime_json = ?, reply_rule = ?, instructions = ?, agent_ids_json = ?,
                 agent_workspaces_json = ?, updated_at = ?, archived_at = ?, last_event_sequence = ?
             WHERE project_id = ?",
            params![
                s(&project, "name"),
                nullable(&project, "color"),
                s(&project, "mainFolder"),
                s(&project, "additionalFoldersJson"),
                s(&project, "accessLevel"),
                nullable(&project, "defaultRuntimeJson"),
                nullable(&project, "replyRule"),
                s(&project, "instructions"),
                s(&project, "agentIdsJson"),
                s(&project, "agentWorkspacesJson"),
                s(&project, "updatedAt"),
                nullable(&project, "archivedAt"),
                sequences.first().copied().unwrap_or(0),
                id,
            ],
        )?;
        Ok(Value::Null)
    })?;
    Ok(outcome(result))
}

fn delete(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let id = s(input, "projectId").to_string();
    let result = db.dispatch(s(input, "commandId"), &[event(input, "projects", "projects", "project.deleted")], |db, _| {
        let conn = db.connection();
        delete_aggregate_history(conn, "project", std::slice::from_ref(&id))?;
        conn.execute("DELETE FROM cb_projects WHERE project_id = ?", [&id])?;
        Ok(Value::Null)
    })?;
    Ok(outcome(result))
}

fn set_chat(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let thread_id = s(input, "threadId").to_string();
    let now = opt(input, "now").map_or_else(now_iso, str::to_string);
    let result = db.dispatch(s(input, "commandId"), &[event(input, "project-chat", &thread_id, "project-chat.changed")], |db, sequences| {
        db.connection().execute(
            "INSERT INTO cb_project_chats
               (thread_id, runtime_json, user_archived, pinned, unseen_outcome, updated_at, last_event_sequence)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(thread_id) DO UPDATE SET
               runtime_json = excluded.runtime_json,
               user_archived = excluded.user_archived,
               pinned = excluded.pinned,
               unseen_outcome = excluded.unseen_outcome,
               updated_at = excluded.updated_at,
               last_event_sequence = excluded.last_event_sequence",
            params![thread_id, nullable(input, "runtimeJson"), flag(input, "archived"), flag(input, "pinned"), nullable(input, "unseenOutcome"), now, sequences.first().copied().unwrap_or(0)],
        )?;
        Ok(Value::Null)
    })?;
    Ok(outcome(result))
}

fn forget_chats(db: &CodeBotDb, input: &Value) -> Result<Value> {
    let thread_ids = list(input, "threadIds");
    let result = db.dispatch(s(input, "commandId"), &[event(input, "projects", "projects", "project-chat.forgotten")], |db, _| {
        let conn = db.connection();
        delete_aggregate_history(conn, "project-chat", &thread_ids)?;
        for thread_id in &thread_ids {
            conn.execute("DELETE FROM cb_project_chats WHERE thread_id = ?", [thread_id])?;
        }
        Ok(Value::Null)
    })?;
    Ok(outcome(result))
}

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    match op {
        "q" => run_catalogue(db.connection(), statement, input),
        "create" => create(db, input),
        "update" => update(db, input),
        "delete" => delete(db, input),
        "setChat" => set_chat(db, input),
        "forgetChats" => forget_chats(db, input),
        "chatSearch" => chat_search(db, input),
        other => Err(DbError::Message(format!("Unknown method db:projects.{other}"))),
    }
}
