//! The `workflows:*` request methods. JSON params in, JSON result or a `WorkflowError` out. `workflows-probe` serves
//! them over stdin/stdout, and the fixtures in `tests/fixtures` replay them. Instants are epoch milliseconds.
//! A schedule or webhook failure is code `FAILED` with the TS message (webhooks: the TS error code).
use crate::{WorkflowError, METHOD_NOT_FOUND, nodes, project, schedule, webhook};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const METHODS: &[&str] = &[
    "workflows:schedule.validate",
    "workflows:schedule.next",
    "workflows:schedule.collapse",
    "workflows:schedule.once",
    "workflows:schedule.normalize",
    "workflows:nodes.info",
    "workflows:nodes.unknownFields",
    "workflows:nodes.hasUnknownValue",
    "workflows:nodes.needsAdmin",
    "workflows:nodes.withoutIds",
    "workflows:webhook.sign",
    "workflows:webhook.verify",
    "workflows:webhook.receiptCutoff",
    "workflows:routine.skipMissed",
    "workflows:routine.missedOccurrences",
    "workflows:routine.timerDelay",
    "workflows:routine.policies",
    "workflows:project.folderInside",
    "workflows:project.insideFolders",
    "workflows:project.agentWorkspace",
    "workflows:project.name",
    "workflows:project.prompt",
    "workflows:project.planCopy",
];

fn decode<T: for<'de> Deserialize<'de>>(params: &Value) -> Result<T, WorkflowError> {
    serde_json::from_value(params.clone()).map_err(|e| WorkflowError::invalid(format!("Invalid parameters: {e}")))
}

fn sched<T>(result: Result<T, schedule::ScheduleError>) -> Result<T, WorkflowError> {
    result.map_err(|e| WorkflowError::failed(e.message()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleParams {
    schedule: Value,
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    stored: bool,
    #[serde(default)]
    after_ms: i64,
    #[serde(default)]
    from_ms: i64,
    #[serde(default)]
    now_ms: i64,
}
#[derive(Deserialize)]
struct OnceParams {
    date: String,
    time: String,
    timezone: String,
}
#[derive(Deserialize)]
struct KindParams {
    kind: String,
    #[serde(default)]
    fields: Map<String, Value>,
}
#[derive(Deserialize)]
struct NodeParams {
    node: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignParams {
    secret: String,
    timestamp: String,
    delivery_id: String,
    body_base64: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyParams {
    format: String,
    secret: String,
    timestamp: String,
    delivery_id: String,
    body_base64: String,
    now_ms: i64,
    signature: String,
}
#[derive(Deserialize)]
struct RootPath {
    root: String,
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FoldersParams {
    main_folder: String,
    #[serde(default)]
    additional_folders: Vec<String>,
    #[serde(default)]
    path: Option<String>,
}
#[derive(Deserialize)]
struct NameParams {
    value: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptParams {
    project_name: String,
    main_folder: String,
    workspace: String,
    folders: Vec<String>,
    #[serde(default)]
    reply_rule: Option<String>,
    instructions: String,
    own_folder: String,
}
#[derive(Deserialize)]
struct CopyParams {
    template: Vec<String>,
    #[serde(default)]
    existing: BTreeSet<String>,
}

fn body(b64: &str) -> Result<Vec<u8>, WorkflowError> {
    base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| WorkflowError::invalid("Invalid base64."))
}

fn pairs(list: Vec<(&'static str, Vec<&'static str>)>) -> Value {
    Value::Array(list.into_iter().map(|(name, values)| json!({"name": name, "values": values})).collect())
}

/// Runs one `workflows:*` method.
pub fn call(method: &str, params: &Value) -> Result<Value, WorkflowError> {
    match method {
        "workflows:schedule.validate" => {
            let p: ScheduleParams = decode(params)?;
            sched(if p.stored {
                schedule::validate_stored_schedule(&p.schedule, &p.timezone)
            } else {
                schedule::validate_schedule(&p.schedule, &p.timezone)
            })?;
            Ok(Value::Null)
        }
        "workflows:schedule.next" => {
            let p: ScheduleParams = decode(params)?;
            let ms = sched(schedule::next_occurrence(&p.schedule, &p.timezone, p.after_ms))?;
            Ok(json!({"ms": ms, "iso": schedule::to_iso(ms)}))
        }
        "workflows:schedule.collapse" => {
            let p: ScheduleParams = decode(params)?;
            let (scheduled_for, next) = sched(schedule::collapse_missed(&p.schedule, &p.timezone, p.from_ms, p.now_ms))?;
            Ok(json!({"scheduledForMs": scheduled_for, "nextRunAtMs": next}))
        }
        "workflows:schedule.once" => {
            let p: OnceParams = decode(params)?;
            let ms = sched(schedule::once_instant(&p.date, &p.time, &p.timezone))?;
            Ok(json!({"ms": ms, "iso": schedule::to_iso(ms)}))
        }
        "workflows:schedule.normalize" => {
            let p: ScheduleParams = decode(params)?;
            Ok(schedule::normalize_schedule(&p.schedule, p.now_ms))
        }
        "workflows:nodes.info" => {
            let p: KindParams = decode(params)?;
            let ids: Vec<Value> =
                nodes::id_fields(&p.kind).into_iter().map(|(name, id)| json!({"name": name, "id": id.name()})).collect();
            Ok(json!({
                "runtime": nodes::runtime_fields(&p.kind),
                "template": nodes::template_fields(&p.kind),
                "step": nodes::step_fields(&p.kind),
                "ids": ids,
            }))
        }
        "workflows:nodes.unknownFields" => {
            let p: KindParams = decode(params)?;
            Ok(pairs(nodes::unknown_fields(&p.kind, &p.fields)))
        }
        "workflows:nodes.hasUnknownValue" => {
            let p: NodeParams = decode(params)?;
            Ok(json!(nodes::node_has_unknown_value(&p.node)))
        }
        "workflows:nodes.needsAdmin" => {
            let p: KindParams = decode(params)?;
            Ok(json!(nodes::needs_admin(&p.kind, &p.fields)))
        }
        "workflows:nodes.withoutIds" => {
            let p: KindParams = decode(params)?;
            Ok(Value::Object(nodes::fields_without_ids(&p.kind, &p.fields)))
        }
        "workflows:webhook.sign" => {
            let p: SignParams = decode(params)?;
            Ok(json!(webhook::sign(&p.secret, &p.timestamp, &p.delivery_id, &body(&p.body_base64)?)))
        }
        "workflows:webhook.verify" => {
            let p: VerifyParams = decode(params)?;
            let bytes = body(&p.body_base64)?;
            let delivery =
                webhook::Delivery { timestamp: &p.timestamp, delivery_id: &p.delivery_id, body: &bytes, now_ms: p.now_ms };
            let result = match p.format.as_str() {
                "native" => webhook::verify_native(&p.secret, &delivery, &p.signature),
                "standard" => webhook::verify_standard(&p.secret, &delivery, &p.signature),
                _ => return Err(WorkflowError::invalid("format must be native or standard.")),
            };
            result.map_err(|e| WorkflowError::failed(e.code()))?;
            Ok(json!(true))
        }
        "workflows:webhook.receiptCutoff" => {
            let at = params.get("receivedAt").and_then(Value::as_str).ok_or_else(|| WorkflowError::invalid("receivedAt must be a string."))?;
            crate::receipts::receipt_cutoff(at).map(Value::from).map_err(WorkflowError::failed)
        }
        "workflows:routine.skipMissed" => sched(crate::routines::run_scenario(params)),
        "workflows:routine.missedOccurrences" => {
            let p: ScheduleParams = decode(params)?;
            let first = params.get("firstMs").and_then(Value::as_i64).unwrap_or(0);
            let m = sched(crate::routines::missed_occurrences(&p.schedule, &p.timezone, first, p.now_ms))?;
            Ok(json!({"count": m.count, "truncated": m.truncated, "last": m.last, "previous": m.previous, "next": m.next}))
        }
        "workflows:routine.timerDelay" => {
            let n = |k: &str| params.get(k).and_then(Value::as_i64).unwrap_or(0);
            Ok(json!(crate::routines::timer_delay_ms(n("dueAtMs"), n("nowMs"), n("refireGapMs"))))
        }
        "workflows:routine.policies" => {
            let kind = params.get("kind").and_then(Value::as_str).unwrap_or("");
            let requested = params.get("requested").and_then(Value::as_str);
            Ok(json!({"limit": crate::routines::limit_policy_for(kind, requested), "missed": crate::routines::default_missed_policy(kind)}))
        }
        "workflows:project.folderInside" => {
            let p: RootPath = decode(params)?;
            Ok(json!(project::folder_inside(&p.root, &p.path)))
        }
        "workflows:project.insideFolders" => {
            let p: FoldersParams = decode(params)?;
            let path = p.path.unwrap_or_default();
            Ok(json!(project::inside_project_folders(&p.main_folder, &p.additional_folders, &path)))
        }
        "workflows:project.agentWorkspace" => {
            let p: FoldersParams = decode(params)?;
            Ok(json!(project::agent_workspace(&p.main_folder, &p.additional_folders, p.path.as_deref())))
        }
        "workflows:project.name" => {
            let p: NameParams = decode(params)?;
            project::validate_name(&p.value).map(Value::String).map_err(WorkflowError::failed)
        }
        "workflows:project.prompt" => {
            let p: PromptParams = decode(params)?;
            let context = project::AgentProjectContext {
                project_name: &p.project_name,
                main_folder: &p.main_folder,
                workspace: &p.workspace,
                folders: &p.folders,
                reply_rule: p.reply_rule.as_deref(),
                instructions: &p.instructions,
            };
            Ok(json!({
                "workingDirectory": project::working_directory_text(&context, &p.own_folder),
                "lines": project::instruction_lines(&context),
            }))
        }
        "workflows:project.planCopy" => {
            let p: CopyParams = decode(params)?;
            let plan = project::plan_copy(&p.template, &p.existing);
            Ok(json!({"copy": plan.copy, "skipExisting": plan.skip_existing, "rejected": plan.rejected}))
        }
        other => Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such method: {other}"))),
    }
}
