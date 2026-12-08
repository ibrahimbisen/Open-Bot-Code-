//! Webhook route store from `webhook-route-store.ts`, in memory: routes of routine and workflow webhooks, URL and
//! secret changes, route-id replacement, revocations, delivery receipts. `MemoryRoutes` is the fake for the SQL store;
//! it is replayed against operation sequences recorded from the real TS store on a real SQLite database
//! (`tests/ts/record-routes.ts`, ids made deterministic: `00000000-0000-4000-8000-<counter>`).
use crate::receipts::receipt_cutoff;
use serde_json::{Value, json};

const ROUTINE_GONE: &str = "This routine no longer exists.";
const UNIQUE_RECEIPT: &str = "UNIQUE constraint failed: projection_webhook_receipts.owner_kind, projection_webhook_receipts.routine_id, projection_webhook_receipts.delivery_id";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Table {
    Agent,
    Channel,
    Workflow,
}

#[derive(Debug, Clone)]
struct Hook {
    table: Table,
    /// Agent or channel id, or the workflow id.
    owner_id: String,
    /// Routine id, or the node id of a workflow trigger.
    routine_id: String,
    route_id: String,
    url: Option<String>,
    secret: String,
}

#[derive(Debug, Clone)]
struct Receipt {
    id: String,
    owner_kind: String,
    routine_id: String,
    delivery_id: String,
    event_type: String,
    status: String,
    reason: Option<String>,
    run_id: Option<String>,
    received_at: String,
}

#[derive(Default)]
pub struct MemoryRoutes {
    hooks: Vec<Hook>,
    /// `(workflow, node, kind)`.
    triggers: Vec<(String, String, String)>,
    revocations: Vec<(String, String)>,
    receipts: Vec<Receipt>,
    counter: u64,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}
fn os(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}
fn table_of(kind: &str) -> Table {
    if kind == "channel" { Table::Channel } else { Table::Agent }
}

impl MemoryRoutes {
    /// The world the recorder seeds: agent routines r1..r3 (r1 and r3 with URLs), channel routines r4, r5 (r5 without
    /// a webhook) and workflow w1 with triggers n1 (webhook, route), n2 (webhook), n3 (schedule).
    pub fn seeded() -> Self {
        let hook = |table, owner: &str, routine: &str, route: &str, url: Option<&str>, secret: &str| Hook {
            table,
            owner_id: owner.into(),
            routine_id: routine.into(),
            route_id: route.into(),
            url: url.map(str::to_owned),
            secret: secret.into(),
        };
        let mut me = Self::default();
        me.hooks.push(hook(Table::Agent, "a1", "r1", "route-1", Some("https://x/1"), "sec-1"));
        me.hooks.push(hook(Table::Agent, "a1", "r2", "route-2", None, "sec-2"));
        me.hooks.push(hook(Table::Agent, "a2", "r3", "route-3", Some("https://x/3"), "sec-3"));
        me.hooks.push(hook(Table::Channel, "c1", "r4", "route-4", None, "sec-4"));
        me.hooks.push(hook(Table::Workflow, "w1", "n1", "route-wf1", None, "sec-wf1"));
        for (node, kind) in [("n1", "webhook"), ("n2", "webhook"), ("n3", "schedule")] {
            me.triggers.push(("w1".into(), node.into(), kind.into()));
        }
        me
    }

    fn uuid(&mut self) -> String {
        self.counter += 1;
        format!("00000000-0000-4000-8000-{:012}", self.counter)
    }

    fn route_json(h: &Hook) -> Value {
        let kind = match h.table {
            Table::Agent => "agent",
            Table::Channel => "channel",
            Table::Workflow => "workflow",
        };
        json!({"routeId": h.route_id, "owner": {"kind": kind, "id": h.owner_id}, "routineId": h.routine_id,
               "url": h.url, "secretCiphertext": h.secret})
    }

    fn ordered(&self) -> Vec<&Hook> {
        let mut all = Vec::new();
        for t in [Table::Agent, Table::Channel, Table::Workflow] {
            all.extend(self.hooks.iter().filter(|h| h.table == t));
        }
        all
    }

    pub fn find(&self, route_id: &str) -> Value {
        self.ordered().into_iter().find(|h| h.route_id == route_id).map_or(Value::Null, Self::route_json)
    }
    pub fn list(&self) -> Vec<Value> {
        let mut all = self.ordered();
        all.sort_by(|a, b| a.route_id.cmp(&b.route_id));
        all.into_iter().map(Self::route_json).collect()
    }
    pub fn set_url(&mut self, route_id: &str, url: Option<&str>) {
        for h in self.hooks.iter_mut().filter(|h| h.route_id == route_id) {
            h.url = url.map(str::to_owned);
        }
    }
    pub fn replace_route_id(&mut self, route_id: &str) -> Option<String> {
        let replacement = self.uuid();
        for t in [Table::Agent, Table::Channel, Table::Workflow] {
            let mut changed = false;
            for h in self.hooks.iter_mut().filter(|h| h.table == t && h.route_id == route_id) {
                h.route_id.clone_from(&replacement);
                h.url = None;
                changed = true;
            }
            if changed {
                return Some(replacement);
            }
        }
        None
    }
    pub fn rotate_secret(&mut self, kind: &str, owner_id: &str, routine_id: &str, secret: &str) -> Result<(), String> {
        let table = table_of(kind);
        let mut changed = false;
        for h in self.hooks.iter_mut().filter(|h| h.table == table && h.routine_id == routine_id && h.owner_id == owner_id) {
            h.secret = secret.to_owned();
            changed = true;
        }
        if changed { Ok(()) } else { Err(ROUTINE_GONE.into()) }
    }
    pub fn has_workflow_route(&self, workflow_id: &str, node_id: &str) -> bool {
        self.hooks.iter().any(|h| h.table == Table::Workflow && h.owner_id == workflow_id && h.routine_id == node_id)
    }
    pub fn rotate_workflow_secret(&mut self, workflow_id: &str, node_id: &str, secret: &str) -> bool {
        let id = self.uuid();
        let trigger = self.triggers.iter().any(|(w, n, k)| w == workflow_id && n == node_id && k == "webhook");
        if !trigger {
            return false;
        }
        if let Some(h) =
            self.hooks.iter_mut().find(|h| h.table == Table::Workflow && h.owner_id == workflow_id && h.routine_id == node_id)
        {
            h.secret = secret.to_owned();
        } else {
            self.hooks.push(Hook {
                table: Table::Workflow,
                owner_id: workflow_id.into(),
                routine_id: node_id.into(),
                route_id: id,
                url: None,
                secret: secret.into(),
            });
        }
        true
    }
    pub fn pending_revocations(&self) -> Vec<String> {
        let mut list: Vec<&(String, String)> = self.revocations.iter().collect();
        list.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        list.into_iter().map(|r| r.0.clone()).collect()
    }
    pub fn clear_revocation(&mut self, route_id: &str) {
        self.revocations.retain(|r| r.0 != route_id);
    }
    pub fn list_receipts(&self, kind: &str, routine_id: &str, limit: usize) -> Vec<Value> {
        let mut list: Vec<&Receipt> = self.receipts.iter().filter(|r| r.owner_kind == kind && r.routine_id == routine_id).collect();
        list.sort_by(|a, b| b.received_at.cmp(&a.received_at).then_with(|| a.id.cmp(&b.id)));
        list.into_iter()
            .take(limit)
            .map(|r| {
                json!({"kind": "received", "id": r.id, "deliveryId": r.delivery_id, "eventType": r.event_type,
                       "status": r.status, "reason": r.reason, "runId": r.run_id, "occurredAt": r.received_at})
            })
            .collect()
    }
    pub fn revoke(&mut self, kind: &str, ids: &[String], forget: bool, now_iso: &str) {
        let table = table_of(kind);
        for id in ids {
            let routes: Vec<String> =
                self.hooks.iter().filter(|h| h.table == table && h.routine_id == *id).map(|h| h.route_id.clone()).collect();
            for route in routes {
                if !self.revocations.iter().any(|r| r.0 == route) {
                    self.revocations.push((route, now_iso.to_owned()));
                }
            }
            self.hooks.retain(|h| !(h.table == table && h.routine_id == *id));
        }
        if forget {
            for id in ids {
                self.receipts.retain(|r| !(r.owner_kind == kind && r.routine_id == *id));
            }
        }
    }
    pub fn has_receipt(&self, r: &Value) -> Result<bool, String> {
        let cutoff = receipt_cutoff(&s(r, "receivedAt"))?;
        let (k, rid, d) = (s(r, "ownerKind"), s(r, "routineId"), s(r, "deliveryId"));
        Ok(self
            .receipts
            .iter()
            .any(|x| x.owner_kind == k && x.routine_id == rid && x.delivery_id == d && x.received_at.as_str() >= cutoff.as_str()))
    }
    pub fn insert_receipt(&mut self, r: &Value) -> Result<(), String> {
        let cutoff = receipt_cutoff(&s(r, "receivedAt"))?;
        self.receipts.retain(|x| x.received_at.as_str() >= cutoff.as_str());
        let id = self.uuid();
        let row = Receipt {
            id,
            owner_kind: s(r, "ownerKind"),
            routine_id: s(r, "routineId"),
            delivery_id: s(r, "deliveryId"),
            event_type: s(r, "eventType"),
            status: s(r, "status"),
            reason: os(r, "reason"),
            run_id: os(r, "runId"),
            received_at: s(r, "receivedAt"),
        };
        if self.receipts.iter().any(|x| x.owner_kind == row.owner_kind && x.routine_id == row.routine_id && x.delivery_id == row.delivery_id) {
            return Err(UNIQUE_RECEIPT.into());
        }
        self.receipts.push(row);
        Ok(())
    }
}

fn wrap<T: Into<Value>>(r: Result<T, String>) -> Value {
    match r {
        Ok(v) => v.into(),
        Err(message) => json!({"error": message}),
    }
}

/// Replays a recorded operation list (`workflows:routes.scenario`).
pub fn run_scenario(params: &Value) -> Value {
    let mut store = MemoryRoutes::seeded();
    let mut results = Vec::new();
    for op in params["ops"].as_array().into_iter().flatten() {
        let now_iso = crate::schedule::to_iso(op.get("nowMs").and_then(Value::as_i64).unwrap_or(0));
        let route = s(op, "routeId");
        let result = match s(op, "op").as_str() {
            "find" => store.find(&route),
            "list" => json!(store.list()),
            "setUrl" => {
                store.set_url(&route, op["url"].as_str());
                Value::Null
            }
            "replaceRouteId" => json!(store.replace_route_id(&route)),
            "rotateSecret" => wrap(
                store
                    .rotate_secret(&s(&op["owner"], "kind"), &s(&op["owner"], "id"), &s(op, "routineId"), &s(op, "secret"))
                    .map(|()| Value::Null),
            ),
            "hasWorkflowRoute" => json!(store.has_workflow_route(&s(op, "workflowId"), &s(op, "nodeId"))),
            "rotateWorkflowSecret" => json!(store.rotate_workflow_secret(&s(op, "workflowId"), &s(op, "nodeId"), &s(op, "secret"))),
            "pendingRevocations" => json!(store.pending_revocations()),
            "clearRevocation" => {
                store.clear_revocation(&route);
                Value::Null
            }
            "listReceipts" => json!(store.list_receipts(&s(op, "ownerKind"), &s(op, "routineId"), op["limit"].as_u64().unwrap_or(0) as usize)),
            "revoke" => {
                let ids: Vec<String> = op["routineIds"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                store.revoke(&s(op, "ownerKind"), &ids, op["forget"].as_bool().unwrap_or(false), &now_iso);
                Value::Null
            }
            "hasReceipt" => wrap(store.has_receipt(&op["receipt"])),
            "insertReceipt" => wrap(store.insert_receipt(&op["receipt"]).map(|()| Value::Null)),
            other => json!({"error": format!("unknown op {other}")}),
        };
        results.push(result);
    }
    Value::Array(results)
}
