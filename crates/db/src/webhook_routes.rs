//! `WebhookRouteStore` (`webhook-route-store.ts`): the routes of agent routines, channel routines and workflow
//! triggers (`projection_*_webhooks`, `workflow_trigger_webhooks`), the revocation list, and the receipt list.
//! `db:routines.route*` endpoints; all ids and times come from TypeScript. Receipts are written by `routines.rs`
//! (`receive_webhook`), routes by `save`.

use crate::routines::{AGENT, CHANNEL, tables_for};
use crate::schema::{DbError, Result};
use crate::store::CodeBotDb;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

fn err(text: &str) -> DbError {
    DbError::Message(text.into())
}

fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The webhook tables in `ROUTE_TABLES` order.
const ROUTE_TABLES: [&str; 3] = [AGENT.webhook_table, CHANNEL.webhook_table, "workflow_trigger_webhooks"];

fn route_select() -> String {
    let mut parts: Vec<String> = [&AGENT, &CHANNEL]
        .iter()
        .map(|t| {
            format!(
                "SELECT webhook.route_id, '{}' AS owner_kind, routine.{} AS owner_id, routine.routine_id, webhook.url, webhook.secret_ciphertext
                 FROM {} webhook JOIN {} routine ON routine.routine_id = webhook.routine_id",
                t.owner_kind, t.owner_column, t.webhook_table, t.routine_table
            )
        })
        .collect();
    parts.push(
        "SELECT route_id, 'workflow' AS owner_kind, workflow_id AS owner_id, node_id AS routine_id, url, secret_ciphertext FROM workflow_trigger_webhooks"
            .into(),
    );
    parts.join(" UNION ALL ")
}

fn route(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "routeId": row.get::<_, String>(0)?,
        "owner": { "kind": row.get::<_, String>(1)?, "id": row.get::<_, String>(2)? },
        "routineId": row.get::<_, String>(3)?,
        "url": row.get::<_, Option<String>>(4)?,
        "secretCiphertext": row.get::<_, String>(5)?,
    }))
}

pub fn find(db: &CodeBotDb, route_id: &str) -> Result<Option<Value>> {
    let sql = format!("SELECT * FROM ({}) WHERE route_id = ?", route_select());
    Ok(db.connection().query_row(&sql, [route_id], route).optional()?)
}

pub fn list(db: &CodeBotDb) -> Result<Vec<Value>> {
    let sql = format!("{} ORDER BY route_id", route_select());
    let mut statement = db.connection().prepare(&sql)?;
    let rows = statement.query_map([], route)?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn set_url(db: &CodeBotDb, route_id: &str, url: Option<&str>) -> Result<()> {
    for table in ROUTE_TABLES {
        db.connection().execute(&format!("UPDATE {table} SET url = ? WHERE route_id = ?"), params![url, route_id])?;
    }
    Ok(())
}

/// `replaceRouteId`: the first table that holds the route gets the replacement id and no url.
pub fn replace_route_id(db: &CodeBotDb, route_id: &str, replacement: &str, now: &str) -> Result<Option<String>> {
    for table in ROUTE_TABLES {
        let changed = db.connection().execute(
            &format!("UPDATE {table} SET route_id = ?, url = NULL, updated_at = ? WHERE route_id = ?"),
            params![replacement, now, route_id],
        )?;
        if changed > 0 {
            return Ok(Some(replacement.to_string()));
        }
    }
    Ok(None)
}

pub fn rotate_secret(db: &CodeBotDb, kind: &str, owner_id: &str, routine_id: &str, secret: &str, now: &str) -> Result<()> {
    let t = tables_for(kind)?;
    let changed = db.connection().execute(
        &format!(
            "UPDATE {} SET secret_ciphertext = ?, updated_at = ? WHERE routine_id = ? AND routine_id IN (SELECT routine_id FROM {} WHERE {} = ?)",
            t.webhook_table, t.routine_table, t.owner_column
        ),
        params![secret, now, routine_id, owner_id],
    )?;
    if changed == 0 {
        return Err(err("This routine no longer exists."));
    }
    Ok(())
}

pub fn has_workflow_route(db: &CodeBotDb, workflow_id: &str, node_id: &str) -> Result<bool> {
    Ok(db
        .connection()
        .query_row("SELECT 1 FROM workflow_trigger_webhooks WHERE workflow_id = ? AND node_id = ?", [workflow_id, node_id], |_| Ok(()))
        .optional()?
        .is_some())
}

pub fn rotate_workflow_secret(db: &CodeBotDb, workflow_id: &str, node_id: &str, route_id: &str, secret: &str, now: &str) -> Result<bool> {
    let changed = db.connection().execute(
        "INSERT INTO workflow_trigger_webhooks (workflow_id, node_id, route_id, secret_ciphertext, url, created_at, updated_at)
         SELECT workflow_id, node_id, ?, ?, NULL, ?, ? FROM workflow_triggers
         WHERE workflow_id = ? AND node_id = ? AND kind = 'webhook'
         ON CONFLICT(workflow_id, node_id) DO UPDATE SET secret_ciphertext = excluded.secret_ciphertext, updated_at = excluded.updated_at",
        params![route_id, secret, now, now, workflow_id, node_id],
    )?;
    Ok(changed > 0)
}

pub fn pending_revocations(db: &CodeBotDb) -> Result<Vec<String>> {
    let mut statement = db.connection().prepare("SELECT route_id FROM projection_webhook_route_revocations ORDER BY created_at, route_id")?;
    let rows = statement.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn clear_revocation(db: &CodeBotDb, route_id: &str) -> Result<()> {
    db.connection().execute("DELETE FROM projection_webhook_route_revocations WHERE route_id = ?", [route_id])?;
    Ok(())
}

pub fn list_receipts(db: &CodeBotDb, owner_kind: &str, routine_id: &str, limit: i64) -> Result<Vec<Value>> {
    let mut statement = db.connection().prepare(
        "SELECT receipt_id, delivery_id, event_type, status, reason, run_id, received_at
         FROM projection_webhook_receipts WHERE owner_kind = ? AND routine_id = ?
         ORDER BY received_at DESC, receipt_id LIMIT ?",
    )?;
    let rows = statement
        .query_map(params![owner_kind, routine_id, limit], |r| {
            Ok(json!({
                "kind": "received",
                "id": r.get::<_, String>(0)?,
                "deliveryId": r.get::<_, String>(1)?,
                "eventType": r.get::<_, String>(2)?,
                "status": r.get::<_, String>(3)?,
                "reason": r.get::<_, Option<String>>(4)?,
                "runId": r.get::<_, Option<String>>(5)?,
                "occurredAt": r.get::<_, String>(6)?,
            }))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// `db:routines.route*` (the kind is not needed except for `routeRotateSecret`).
pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    let opt = |key: &str| input.get(key).and_then(Value::as_str);
    match op {
        "routeFind" => Ok(json!(find(db, s(input, "routeId"))?)),
        "routeList" => Ok(Value::Array(list(db)?)),
        "routeSetUrl" => {
            set_url(db, s(input, "routeId"), opt("url"))?;
            Ok(Value::Null)
        }
        "routeReplaceId" => Ok(json!(replace_route_id(db, s(input, "routeId"), s(input, "replacement"), s(input, "now"))?)),
        "routeRotateSecret" => {
            rotate_secret(db, s(input, "kind"), s(input, "ownerId"), s(input, "routineId"), s(input, "secretCiphertext"), s(input, "now"))?;
            Ok(Value::Null)
        }
        "routeHasWorkflow" => Ok(json!(has_workflow_route(db, s(input, "workflowId"), s(input, "nodeId"))?)),
        "routeRotateWorkflowSecret" => Ok(json!(rotate_workflow_secret(
            db,
            s(input, "workflowId"),
            s(input, "nodeId"),
            s(input, "routeId"),
            s(input, "secretCiphertext"),
            s(input, "now")
        )?)),
        "routePendingRevocations" => Ok(json!(pending_revocations(db)?)),
        "routeClearRevocation" => {
            clear_revocation(db, s(input, "routeId"))?;
            Ok(Value::Null)
        }
        "routeListReceipts" => Ok(Value::Array(list_receipts(
            db,
            s(input, "ownerKind"),
            s(input, "routineId"),
            input.get("limit").and_then(Value::as_i64).unwrap_or(50),
        )?)),
        other => Err(DbError::Message(format!("Unknown method db:routines.{other}"))),
    }
}

pub const METHODS: &[&str] = &[
    "routeFind", "routeList", "routeSetUrl", "routeReplaceId", "routeRotateSecret", "routeHasWorkflow",
    "routeRotateWorkflowSecret", "routePendingRevocations", "routeClearRevocation", "routeListReceipts",
];
