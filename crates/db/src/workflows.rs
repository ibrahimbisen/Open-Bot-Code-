//! Workflow rows (`workflows/workflow-store.ts`), behind `CODEBOT_RUST_DB_WORKFLOWS`.
//!
//! The split (same as MCP): TypeScript validates and decodes (`workflowGraphProblem`, `isWorkflowGraph`, unknown values,
//! placeholders, `toGraph`, `toNode`, schedule parsing, next-due math, ids, clock); Rust runs the SQL and the
//! transactions. Reads return raw rows (`SELECT *` shapes). A graph write takes a plan built by TS:
//! `{ nodes: [{id, kind, agentId, x, y, width, height, font, locked, fieldsJson, scheduleJson}], edges: [{id, from, to,
//! type, branch}], triggers: [{nodeId, kind, timezone, scheduleJson, nextDueAt}], strokesJson }` (array order is the
//! stored `position`). `saveGraph` and `restore` check the revision inside the Rust transaction, so a write that lost a
//! race after TS validated is reported as a conflict instead of overwriting newer work.
//!
//! The run store (`workflow-run-store.ts`) and GitHub store live in `workflow_runs.rs` and `workflow_github.rs`.

use crate::mcp::row_json;
use crate::schema::{DbError, Result, with_transaction};
use crate::store::CodeBotDb;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};

pub fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn opt<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A JS number as SQLite stores it: whole numbers are integers, others are reals (what `node:sqlite` binds).
fn num(value: &Value, key: &str) -> Sql {
    match value.get(key) {
        Some(Value::Number(n)) if n.is_i64() => Sql::Integer(n.as_i64().unwrap_or(0)),
        Some(Value::Number(n)) => n.as_f64().map_or(Sql::Null, Sql::Real),
        _ => Sql::Null,
    }
}

pub fn flag(value: &Value, key: &str) -> i64 {
    i64::from(value.get(key).and_then(Value::as_bool).unwrap_or(false))
}

pub const SUMMARY_SELECT: &str = "
  SELECT w.workflow_id, w.title, w.graph_revision, w.strokes_json, w.updated_at, w.paused,
    (SELECT COUNT(*) FROM workflow_nodes AS n
      WHERE n.workflow_id = w.workflow_id AND n.kind NOT IN ('text', 'note', 'shape')) AS steps,
    (SELECT r.status FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id
      ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_status,
    (SELECT COALESCE(r.ended_at, r.started_at) FROM workflow_runs AS r WHERE r.workflow_id = w.workflow_id
      ORDER BY r.started_at DESC, r.run_id DESC LIMIT 1) AS last_run_at
  FROM workflows AS w";

const NO_OPEN_RUN: &str = "NOT EXISTS (SELECT 1 FROM workflow_runs AS r WHERE r.workflow_id = t.workflow_id
  AND r.status IN ('running', 'approval', 'stopping'))";

pub fn query(conn: &Connection, sql: &str, args: Vec<Sql>) -> Result<Vec<Value>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(params_from_iter(args), row_json)?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn text(v: &str) -> Sql {
    Sql::Text(v.to_string())
}

fn revision(conn: &Connection, workflow_id: &str) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT graph_revision FROM workflows WHERE workflow_id = ?", [workflow_id], |r| r.get(0)).optional()?)
}

/// `#writeGraph`.
fn write_graph(conn: &Connection, workflow_id: &str, plan: &Value, now: &str) -> Result<()> {
    let nodes = plan.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    let edges = plan.get("edges").and_then(Value::as_array).cloned().unwrap_or_default();
    let triggers = plan.get("triggers").and_then(Value::as_array).cloned().unwrap_or_default();
    let kept: Vec<&str> = nodes.iter().map(|n| s(n, "id")).collect();
    let desired = |id: &str| triggers.iter().find(|t| s(t, "nodeId") == id);
    let existing = query(
        conn,
        "SELECT node_id, kind, schedule_json, timezone FROM workflow_triggers WHERE workflow_id = ?",
        vec![text(workflow_id)],
    )?;
    for row in &existing {
        let node_id = s(row, "node_id");
        let next = desired(node_id);
        if row["kind"] == "webhook" && next.map(|t| s(t, "kind")) != Some("webhook") {
            conn.execute(
                "INSERT OR IGNORE INTO projection_webhook_route_revocations (route_id, created_at)
                 SELECT route_id, ? FROM workflow_trigger_webhooks WHERE workflow_id = ? AND node_id = ?",
                params![now, workflow_id, node_id],
            )?;
            conn.execute(
                "DELETE FROM workflow_trigger_webhooks WHERE workflow_id = ? AND node_id = ?",
                params![workflow_id, node_id],
            )?;
        }
        if next.is_none() {
            conn.execute("DELETE FROM workflow_triggers WHERE workflow_id = ? AND node_id = ?", params![workflow_id, node_id])?;
        }
    }
    let stored: Vec<String> = {
        let mut statement = conn.prepare("SELECT node_id FROM workflow_nodes WHERE workflow_id = ?")?;
        statement.query_map([workflow_id], |r| r.get::<_, String>(0))?.collect::<std::result::Result<_, _>>()?
    };
    for node_id in stored {
        if !kept.contains(&node_id.as_str()) {
            conn.execute("DELETE FROM workflow_nodes WHERE workflow_id = ? AND node_id = ?", params![workflow_id, node_id])?;
        }
    }
    conn.execute("DELETE FROM workflow_edges WHERE workflow_id = ?", [workflow_id])?;
    for (position, node) in nodes.iter().enumerate() {
        conn.execute(
            "INSERT INTO workflow_nodes (workflow_id, node_id, position, kind, agent_id, x, y, width, height, font, locked,
               fields_json, schedule_json)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(workflow_id, node_id) DO UPDATE SET position = excluded.position, kind = excluded.kind,
               agent_id = excluded.agent_id, x = excluded.x, y = excluded.y, width = excluded.width,
               height = excluded.height, font = excluded.font, locked = excluded.locked,
               fields_json = excluded.fields_json, schedule_json = excluded.schedule_json",
            params![
                workflow_id,
                s(node, "id"),
                position as i64,
                s(node, "kind"),
                opt(node, "agentId"),
                num(node, "x"),
                num(node, "y"),
                num(node, "width"),
                num(node, "height"),
                num(node, "font"),
                flag(node, "locked"),
                s(node, "fieldsJson"),
                opt(node, "scheduleJson"),
            ],
        )?;
    }
    for (position, edge) in edges.iter().enumerate() {
        conn.execute(
            "INSERT INTO workflow_edges (workflow_id, edge_id, position, from_node_id, to_node_id, port_type, branch)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![workflow_id, s(edge, "id"), position as i64, s(edge, "from"), s(edge, "to"), s(edge, "type"), opt(edge, "branch")],
        )?;
    }
    for trigger in &triggers {
        let node_id = s(trigger, "nodeId");
        if let Some(before) = existing.iter().find(|r| s(r, "node_id") == node_id)
            && before["kind"] == trigger["kind"]
            && before["schedule_json"] == trigger["scheduleJson"]
            && before["timezone"] == trigger["timezone"]
        {
            continue;
        }
        conn.execute(
            "INSERT INTO workflow_triggers (workflow_id, node_id, kind, timezone, schedule_json, next_due_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(workflow_id, node_id) DO UPDATE SET kind = excluded.kind, timezone = excluded.timezone,
               schedule_json = excluded.schedule_json, next_due_at = excluded.next_due_at, updated_at = excluded.updated_at",
            params![workflow_id, node_id, s(trigger, "kind"), opt(trigger, "timezone"), opt(trigger, "scheduleJson"), opt(trigger, "nextDueAt"), now],
        )?;
    }
    conn.execute(
        "UPDATE workflows SET strokes_json = ?, updated_at = ? WHERE workflow_id = ?",
        params![s(plan, "strokesJson"), now, workflow_id],
    )?;
    Ok(())
}

/// `#addVersion`: insert, then keep the newest `max` versions.
#[allow(clippy::too_many_arguments)]
fn add_version(conn: &Connection, workflow_id: &str, version_id: &str, revision: i64, kind: &str, graph_json: &str, now: &str, max: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO workflow_versions (version_id, workflow_id, graph_revision, kind, graph_json, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        params![version_id, workflow_id, revision, kind, graph_json, now],
    )?;
    conn.execute(
        "DELETE FROM workflow_versions WHERE workflow_id = ? AND version_id NOT IN (
           SELECT version_id FROM workflow_versions WHERE workflow_id = ? ORDER BY created_at DESC, version_id DESC LIMIT ?)",
        params![workflow_id, workflow_id, max],
    )?;
    Ok(())
}

fn bump(conn: &Connection, workflow_id: &str, now: &str) -> Result<i64> {
    conn.execute("UPDATE workflows SET graph_revision = graph_revision + 1, updated_at = ? WHERE workflow_id = ?", params![now, workflow_id])?;
    Ok(revision(conn, workflow_id)?.unwrap_or(0))
}

fn int(input: &Value, key: &str, default: i64) -> i64 {
    input.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn first(rows: Vec<Value>) -> Value {
    rows.into_iter().next().unwrap_or(Value::Null)
}

pub fn call(db: &CodeBotDb, op: &str, input: &Value) -> Result<Value> {
    if crate::workflow_runs::METHODS.contains(&op) {
        return crate::workflow_runs::call(db, op, input);
    }
    let conn = db.connection();
    let id = s(input, "workflowId");
    let now = s(input, "now");
    match op {
        "summaries" => Ok(Value::Array(query(conn, &format!("{SUMMARY_SELECT} ORDER BY w.updated_at DESC, w.workflow_id"), vec![])?)),
        "summary" => Ok(first(query(conn, &format!("{SUMMARY_SELECT} WHERE w.workflow_id = ?"), vec![text(id)])?)),
        "allNodes" => Ok(Value::Array(query(conn, "SELECT * FROM workflow_nodes ORDER BY workflow_id, position, node_id", vec![])?)),
        "allEdges" => Ok(Value::Array(query(conn, "SELECT * FROM workflow_edges ORDER BY workflow_id, position, edge_id", vec![])?)),
        "nodes" => Ok(Value::Array(query(conn, "SELECT * FROM workflow_nodes WHERE workflow_id = ? ORDER BY position, node_id", vec![text(id)])?)),
        "edges" => Ok(Value::Array(query(conn, "SELECT * FROM workflow_edges WHERE workflow_id = ? ORDER BY position, edge_id", vec![text(id)])?)),
        "nodeKinds" => Ok(Value::Array(query(conn, "SELECT node_id, kind FROM workflow_nodes WHERE workflow_id = ?", vec![text(id)])?)),
        "workflowsOfAgent" => Ok(Value::Array(query(
            conn,
            "SELECT DISTINCT workflow_id FROM workflow_nodes WHERE agent_id = ? ORDER BY workflow_id",
            vec![text(s(input, "agentId"))],
        )?)),
        "savedNodes" => {
            let ids: Vec<Sql> = input
                .get("ids")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(text)).collect())
                .unwrap_or_default();
            if ids.is_empty() {
                return Ok(json!([]));
            }
            let marks = vec!["?"; ids.len()].join(", ");
            Ok(Value::Array(query(conn, &format!("SELECT * FROM workflow_nodes WHERE node_id IN ({marks})"), ids)?))
        }
        "triggers" => Ok(Value::Array(query(
            conn,
            "SELECT t.node_id, t.kind, t.next_due_at, h.url FROM workflow_triggers AS t
             LEFT JOIN workflow_trigger_webhooks AS h ON h.workflow_id = t.workflow_id AND h.node_id = t.node_id
             WHERE t.workflow_id = ? ORDER BY t.node_id",
            vec![text(id)],
        )?)),
        "revision" => Ok(json!(revision(conn, id)?)),
        "nextTriggerDueAt" => Ok(first(query(
            conn,
            &format!("SELECT MIN(t.next_due_at) AS due FROM workflow_triggers AS t WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND {NO_OPEN_RUN}"),
            vec![],
        )?)),
        "dueTriggers" => Ok(Value::Array(query(
            conn,
            &format!(
                "SELECT t.workflow_id, t.node_id, t.schedule_json, t.timezone, t.next_due_at FROM workflow_triggers AS t
                 WHERE t.kind = 'schedule' AND t.next_due_at IS NOT NULL AND t.next_due_at <= ? AND {NO_OPEN_RUN}
                 ORDER BY t.next_due_at, t.workflow_id, t.node_id"
            ),
            vec![text(now)],
        )?)),
        "advanceTrigger" => {
            let changed = conn.execute(
                "UPDATE workflow_triggers SET next_due_at = ?, updated_at = ? WHERE workflow_id = ? AND node_id = ? AND next_due_at = ?",
                params![opt(input, "nextDueAt"), now, id, s(input, "nodeId"), s(input, "dueAt")],
            )?;
            Ok(json!(changed > 0))
        }
        "versions" => Ok(Value::Array(query(
            conn,
            "SELECT version_id, graph_revision, kind, created_at FROM workflow_versions WHERE workflow_id = ? ORDER BY created_at DESC, version_id DESC",
            vec![text(id)],
        )?)),
        "versionGraph" => Ok(first(query(
            conn,
            "SELECT graph_json FROM workflow_versions WHERE workflow_id = ? AND version_id = ?",
            vec![text(id), text(s(input, "versionId"))],
        )?)),
        "newestVersion" => Ok(first(query(
            conn,
            "SELECT graph_revision FROM workflow_versions WHERE workflow_id = ? ORDER BY created_at DESC, version_id DESC LIMIT 1",
            vec![text(id)],
        )?)),
        "lastVersionAt" => Ok(first(query(conn, "SELECT MAX(created_at) AS created_at FROM workflow_versions WHERE workflow_id = ?", vec![text(id)])?)),
        "create" => with_transaction(conn, || {
            conn.execute(
                "INSERT INTO workflows (workflow_id, title, paused, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
                params![id, s(input, "title"), flag(input, "paused"), now, now],
            )?;
            write_graph(conn, id, &input["plan"], now)?;
            Ok(Value::Null)
        }),
        "rename" => Ok(json!(conn.execute(
            "UPDATE workflows SET title = ?, updated_at = ? WHERE workflow_id = ?",
            params![s(input, "title"), now, id]
        )?)),
        "setPaused" => Ok(json!(conn.execute(
            "UPDATE workflows SET paused = ?, updated_at = ? WHERE workflow_id = ?",
            params![flag(input, "paused"), now, id]
        )?)),
        "remove" => with_transaction(conn, || {
            conn.execute(
                "INSERT OR IGNORE INTO projection_webhook_route_revocations (route_id, created_at)
                 SELECT route_id, ? FROM workflow_trigger_webhooks WHERE workflow_id = ?",
                params![now, id],
            )?;
            Ok(json!(conn.execute("DELETE FROM workflows WHERE workflow_id = ?", [id])? > 0))
        }),
        "saveGraph" => with_transaction(conn, || {
            let Some(current) = revision(conn, id)? else { return Ok(json!({ "status": "missing" })) };
            if current != int(input, "baseRevision", -1) {
                return Ok(json!({ "status": "conflict" }));
            }
            write_graph(conn, id, &input["plan"], now)?;
            let next = bump(conn, id, now)?;
            let last: Option<String> = conn
                .query_row("SELECT MAX(created_at) FROM workflow_versions WHERE workflow_id = ?", [id], |r| r.get(0))?;
            let due = match last {
                None => true,
                Some(at) => {
                    let parse = |t: &str| codebot_workflows::schedule::parse_js_date(t).ok_or_else(|| DbError::Message(format!("Invalid date {t}")));
                    parse(now)? - parse(&at)? >= int(input, "intervalMs", i64::MAX)
                }
            };
            if due {
                add_version(conn, id, s(input, "versionId"), next, "auto", s(input, "graphJson"), now, int(input, "maxVersions", 50))?;
            }
            Ok(json!({ "status": "ok", "revision": next }))
        }),
        "restore" => with_transaction(conn, || {
            let Some(current) = revision(conn, id)? else { return Ok(json!({ "status": "missing" })) };
            if current != int(input, "expectedRevision", -1) {
                return Ok(json!({ "status": "conflict" }));
            }
            add_version(conn, id, s(input, "versionId"), current, "restore", s(input, "currentGraphJson"), now, int(input, "maxVersions", 50))?;
            write_graph(conn, id, &input["plan"], now)?;
            bump(conn, id, now)?;
            Ok(json!({ "status": "ok" }))
        }),
        "addRunVersion" => with_transaction(conn, || {
            let rev = int(input, "revision", 0);
            let newest: Option<i64> = conn
                .query_row(
                    "SELECT graph_revision FROM workflow_versions WHERE workflow_id = ? ORDER BY created_at DESC, version_id DESC LIMIT 1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            if newest == Some(rev) {
                return Ok(Value::Null);
            }
            add_version(conn, id, s(input, "versionId"), rev, "run", s(input, "graphJson"), now, int(input, "maxVersions", 50))?;
            Ok(Value::Null)
        }),
        other => Err(DbError::Message(format!("Unknown method db:workflows.{other}"))),
    }
}

pub const METHODS: &[&str] = &[
    "summaries", "summary", "allNodes", "allEdges", "nodes", "edges", "nodeKinds", "workflowsOfAgent", "savedNodes", "triggers",
    "revision", "nextTriggerDueAt", "dueTriggers", "advanceTrigger", "versions", "versionGraph", "newestVersion", "lastVersionAt",
    "create", "rename", "setPaused", "remove", "saveGraph", "restore", "addRunVersion",
];
