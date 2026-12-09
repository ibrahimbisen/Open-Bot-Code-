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
    "workflows:walk.loopEdges",
    "workflows:walk.runScope",
    "workflows:walk.currentAnswers",
    "workflows:walk.nextActions",
    "workflows:walk.soloInputs",
    "workflows:walk.mediaInputs",
    "workflows:walk.agentFileInputs",
    "workflows:walk.stepRecord",
    "workflows:walk.endedWithoutAnswer",
    "workflows:walk.unsupportedNode",
    "workflows:walk.text",
    "workflows:runstore.scenario",
    "workflows:engine.plan",
    "workflows:answers.call",
    "workflows:routes.scenario",
    "workflows:events.validateTrigger",
    "workflows:events.mismatch",
    "workflows:events.runInstruction",
    "workflows:events.workflowPayload",
    "workflows:events.parseFilters",
    "workflows:events.parseInput",
    "workflows:events.localTime",
    "workflows:events.scheduleOutput",
    "workflows:events.scheduleRecord",
    "workflows:github.facts",
    "workflows:github.objectKey",
    "workflows:github.filterRefuses",
    "workflows:github.triggerMatches",
    "workflows:github.payload",
    "workflows:github.withoutStale",
    "workflows:github.triggerRepositories",
    "workflows:github.deliveryStatus",
    "workflows:github.relayScenario",
    "workflows:github.publicUrl",
    "workflows:projects.scenario",
    "workflows:routine.skipMissed",
    "workflows:routine.skipMissedState",
    "workflows:routine.missedOccurrences",
    "workflows:routine.timerDelay",
    "workflows:routine.policies",
    "workflows:project.folderInside",
    "workflows:project.insideFolders",
    "workflows:project.agentWorkspace",
    "workflows:project.name",
    "workflows:project.prompt",
    "workflows:project.planCopy",
    "workflows:projectService.checkFolder",
    "workflows:projectService.planCreate",
    "workflows:projectService.planCreateAgent",
    "workflows:projectService.planUpdate",
    "workflows:projectService.planArchive",
    "workflows:projectService.planDelete",
    "workflows:projectService.planFolder",
    "workflows:projectService.planWorkspace",
    "workflows:projectService.planRemoveAgent",
    "workflows:projectService.planAddAgent",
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
        m if m.starts_with("workflows:walk.") => walk(&m["workflows:walk.".len()..], params),
        "workflows:runstore.scenario" => Ok(crate::runstore::run_scenario(params)),
        m if m.starts_with("workflows:projectService.") => project_service(&m["workflows:projectService.".len()..], params),
        "workflows:answers.call" => answers(str_of(params, "fn"), &params["args"]),
        "workflows:engine.plan" => {
            let run = params.get("run").filter(|run| run.is_object()).ok_or_else(|| WorkflowError::invalid("run must be an object."))?;
            let steps = params.get("steps").and_then(Value::as_array).ok_or_else(|| WorkflowError::invalid("steps must be a list."))?;
            let title = params.get("workflowTitle").and_then(Value::as_str).unwrap_or("");
            let timezone = params.get("timezone").and_then(Value::as_str).unwrap_or("UTC");
            let now = params.get("nowMs").and_then(Value::as_i64).ok_or_else(|| WorkflowError::invalid("nowMs must be a whole number."))?;
            Ok(crate::plan::plan(run, steps, title, timezone, now).to_value())
        }
        "workflows:routes.scenario" => Ok(crate::routes::run_scenario(params)),
        m if m.starts_with("workflows:events.") => events(&m["workflows:events.".len()..], params),
        m if m.starts_with("workflows:github.") => github(&m["workflows:github.".len()..], params),
        "workflows:projects.scenario" => Ok(crate::projects::run_scenario(params)),
        "workflows:routine.skipMissedState" => sched(crate::routines::run_scenario_state(params)),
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

/// The project service rules (`project_service.rs`) on the real disk. A refusal of the rules is a result,
/// `{"failure": {"key", "message"}}`, and not a failed request.
fn project_service(method: &str, params: &Value) -> Result<Value, WorkflowError> {
    use crate::project_service::{DiskFolders, ProjectFailure, ProjectRules};
    let text = |key: &str| params.get(key).and_then(Value::as_str);
    let rules = ProjectRules::new(
        DiskFolders::new(text("userData").unwrap_or(""), text("sharedRoot").unwrap_or(""))
            .with_roots(strings(&params["roots"])),
    );
    let object = |key: &str| -> Result<&Value, WorkflowError> {
        params.get(key).filter(|v| v.is_object()).ok_or_else(|| WorkflowError::invalid(format!("{key} must be an object.")))
    };
    let planned = |result: Result<Value, ProjectFailure>| -> Result<Value, WorkflowError> {
        Ok(result.unwrap_or_else(|failure| json!({ "failure": failure.to_value() })))
    };
    let path = || text("path").ok_or_else(|| WorkflowError::invalid("path must be a string."));
    let agent_id = || text("agentId").ok_or_else(|| WorkflowError::invalid("agentId must be a string."));
    match method {
        "checkFolder" => Ok(rules.folder_choice(path()?)),
        "planCreate" => {
            let id = text("projectId").ok_or_else(|| WorkflowError::invalid("projectId must be a string."))?;
            let now = text("nowIso").ok_or_else(|| WorkflowError::invalid("nowIso must be a string."))?;
            let count = params.get("projectCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            planned(rules.plan_create(object("input")?, text("ownerId"), id, now, count))
        }
        "planCreateAgent" => planned(rules.plan_create_agent(object("project")?, object("input")?)),
        "planUpdate" => planned(rules.plan_update(object("project")?, object("input")?)),
        "planArchive" => {
            let archive = params.get("archive").and_then(Value::as_bool).unwrap_or(true);
            let now = text("nowIso").ok_or_else(|| WorkflowError::invalid("nowIso must be a string."))?;
            Ok(rules.plan_archive(object("project")?, archive, now))
        }
        "planDelete" => Ok(rules.plan_delete(object("project")?, &strings(&params["createdAgentIds"]))),
        "planFolder" => {
            let add = params.get("add").and_then(Value::as_bool).unwrap_or(true);
            planned(rules.plan_folder(object("project")?, add, path()?))
        }
        "planWorkspace" => planned(rules.plan_workspace(object("project")?, agent_id()?, text("path"))),
        "planRemoveAgent" => {
            let created_here = params.get("createdHere").and_then(Value::as_bool).unwrap_or(false);
            planned(rules.plan_remove_agent(object("project")?, agent_id()?, created_here))
        }
        "planAddAgent" => {
            let source = params.get("source").filter(|v| v.is_object());
            planned(rules.plan_add_agent(object("project")?, source, agent_id()?))
        }
        other => Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such method: workflows:projectService.{other}"))),
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect()
}

fn step_map(v: &Value) -> std::collections::HashMap<String, crate::graph::Step> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(crate::graph::Step::from_value)
        .map(|s| (s.node_id.clone(), s))
        .collect()
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// `workflows:walk.*`: the pure graph-walk functions of `workflow-walk.ts`. Secret redaction is the identity here
/// (the app passes `redactText` in when it wires this).
fn walk(name: &str, p: &Value) -> Result<Value, WorkflowError> {
    use crate::graph::{self as g, Graph, Step};
    let redact = |s: &str| s.to_owned();
    let graph = Graph::from_value(&p["graph"]);
    Ok(match name {
        "loopEdges" => json!(g::workflow_loop_edges(&graph.nodes, &graph.edges).to_vec()),
        "runScope" => {
            let start = g::RunStart {
                trigger_node_id: p["start"]["triggerNodeId"].as_str().map(str::to_owned),
                from_node_id: p["start"]["fromNodeId"].as_str().map(str::to_owned),
            };
            let answered = strings(&p["answered"]).into_iter().collect();
            let (nodes, reused) = g::run_scope(&graph, &start, &answered);
            json!({"nodes": nodes, "reused": reused})
        }
        "currentAnswers" => {
            let answered: Vec<Step> = p["answered"].as_array().into_iter().flatten().map(Step::from_value).collect();
            let ran = p["ranWith"].clone();
            let ran_with = |s: &Step| ran.get(&s.id).filter(|g| !g.is_null()).map(Graph::from_value);
            json!(g::current_answers(&graph, &answered, &ran_with))
        }
        "nextActions" => {
            let scope = g::OSet::from_items(strings(&p["scope"]));
            let actions = g::next_actions(&graph, &scope, &step_map(&p["latest"]), &redact);
            Value::Array(actions.iter().map(g::WalkAction::to_json).collect())
        }
        "soloInputs" => json!(g::solo_inputs(&graph, str_of(p, "nodeId"), &step_map(&p["answered"]), &redact)),
        "mediaInputs" => {
            let inputs = g::media_inputs(&graph, str_of(p, "nodeId"), &step_map(&p["latest"]));
            Value::Array(inputs.iter().map(g::MediaInput::to_json).collect())
        }
        "agentFileInputs" => json!(g::agent_file_inputs(&graph, str_of(p, "nodeId"), &step_map(&p["latest"]))),
        "stepRecord" => {
            let id = str_of(p, "nodeId");
            let node = graph.nodes.iter().find(|n| n.id == id).ok_or_else(|| WorkflowError::invalid("No such node."))?;
            g::step_record(&graph, node, &step_map(&p["latest"]))
        }
        "endedWithoutAnswer" => json!(g::ended_without_answer(&graph, str_of(p, "nodeId"), &step_map(&p["latest"]), &redact)),
        "unsupportedNode" => {
            let node = graph.nodes.first().ok_or_else(|| WorkflowError::invalid("No node."))?;
            json!(g::unsupported_node(node))
        }
        "text" => walk_text(p)?,
        other => return Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such method: workflows:walk.{other}"))),
    })
}

fn answer_fields_param(v: &Value) -> Vec<crate::answers::AnswerField> {
    v.as_array().into_iter().flatten().filter_map(crate::answers::AnswerField::from_value).collect()
}

fn value_problems_param(v: &Value) -> Vec<crate::answers::ValueProblem> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|p| crate::answers::ValueProblem {
            name: str_of(p, "name").to_owned(),
            problem: match str_of(p, "problem") {
                "missing" => "missing",
                "label" => "label",
                "unknown" => "unknown",
                "json" => "json",
                _ => "type",
            },
        })
        .collect()
}

fn problems_value(problems: &[crate::answers::ValueProblem]) -> Value {
    Value::Array(problems.iter().map(crate::answers::ValueProblem::to_value).collect())
}

fn node_param(v: &Value) -> crate::graph::Node {
    let graph = crate::graph::Graph::from_value(&json!({ "nodes": [v], "edges": [] }));
    graph.nodes.into_iter().next().unwrap_or(crate::graph::Node { id: String::new(), kind: String::new(), fields: Map::new(), at: None })
}

/// `workflows:answers.call { fn, args }`: the answer, template and check functions (`answers.rs`) by their TS names.
fn answers(name: &str, a: &Value) -> Result<Value, WorkflowError> {
    use crate::answers as w;
    let graph = || crate::graph::Graph::from_value(&a["graph"]);
    let fields = || answer_fields_param(&a["fields"]);
    let read = |result: Result<String, Vec<w::ValueProblem>>| match result {
        Ok(output) => json!({ "output": output }),
        Err(problems) => json!({ "problems": problems_value(&problems) }),
    };
    Ok(match name {
        "parseSpec" => {
            let (fields, problems) = w::parse_spec(str_of(a, "text"));
            json!({
                "fields": fields.iter().map(w::AnswerField::to_value).collect::<Vec<_>>(),
                "problems": problems.iter().map(w::SpecProblem::to_value).collect::<Vec<_>>(),
            })
        }
        "fieldsOf" => json!(w::answer_fields_of(&node_param(&a["node"])).iter().map(w::AnswerField::to_value).collect::<Vec<_>>()),
        "canGive" => json!(w::can_give_answer(&node_param(&a["node"]))),
        "instruction" => json!(w::answer_instruction(&fields())),
        "check" => {
            let (answer, problems) = w::check_answer(&fields(), &a["value"], w::ExtraKeys::parse(str_of(a, "extraKeys")));
            json!({ "answer": answer.to_value(), "problems": problems_value(&problems) })
        }
        "fixText" => json!(w::fix_text(&value_problems_param(&a["problems"]))),
        "lastJsonObject" => w::last_json_object(str_of(a, "text")).unwrap_or(Value::Null),
        "templateText" => {
            let field = w::AnswerField::from_value(&a["field"]).ok_or_else(|| WorkflowError::invalid("field is not an answer field."))?;
            json!(w::template_text(&field, w::AnswerValue::from_value(&a["value"]).as_ref()))
        }
        "valueText" => json!(w::value_text(w::AnswerValue::from_value(&a["value"]).as_ref())),
        "lines" => json!(w::answer_lines(&w::Answer::from_value(&a["answer"]))),
        "templateNames" => json!(w::template_names(str_of(a, "text"))),
        "fill" => {
            let values = w::TemplateValues(
                a["values"].as_array().into_iter().flatten().map(|pair| (pair[0].as_str().unwrap_or("").to_owned(), pair[1].as_str().unwrap_or("").to_owned())).collect(),
            );
            json!(w::fill_template(str_of(a, "text"), &values))
        }
        "parseCheck" => w::parse_check(str_of(a, "text")).map_or(Value::Null, |check| w::check_to_value(&check)),
        "checkPasses" => {
            let check = w::parse_check(str_of(a, "check")).ok_or_else(|| WorkflowError::invalid("check is not valid."))?;
            json!(w::check_passes(&check, &w::Answer::from_value(&a["answer"])))
        }
        "triggerFields" => json!(w::trigger_fields(&node_param(&a["node"])).iter().map(w::AnswerField::to_value).collect::<Vec<_>>()),
        "triggerRecord" => w::trigger_record(&fields(), &a["record"]),
        "sources" => {
            let graph = graph();
            json!(w::answer_sources(&graph, str_of(a, "nodeId")).iter().map(w::AnswerSource::to_value).collect::<Vec<_>>())
        }
        "inputFields" => {
            let graph = graph();
            Value::Array(
                w::input_answer_fields(&graph, str_of(a, "nodeId"))
                    .into_iter()
                    .map(|(name, list)| json!([name, list.iter().map(w::AnswerField::to_value).collect::<Vec<_>>()]))
                    .collect(),
            )
        }
        "nodeProblems" => {
            let graph = graph();
            let node = graph.nodes.iter().find(|n| n.id == str_of(a, "nodeId")).ok_or_else(|| WorkflowError::invalid("No node."))?;
            json!(w::node_answer_problems(&graph, node)
                .iter()
                .map(|p| json!({ "problem": p.to_value(&node.id), "name": p.name(), "text": p.text() }))
                .collect::<Vec<_>>())
        }
        "nodeAnswerNames" => json!(w::node_answer_names(&node_param(&a["node"]))),
        "answerFields" => json!(w::answer_fields(a["settings"].as_object()).iter().map(w::AnswerField::to_value).collect::<Vec<_>>()),
        "stepAnswer" => w::step_answer(&graph(), str_of(a, "nodeId"), &step_map(&a["latest"])).to_value(),
        "templateValues" => {
            let values = w::template_values(&graph(), str_of(a, "nodeId"), &step_map(&a["latest"]), w::Reader::parse(str_of(a, "reader")));
            Value::Array(values.0.into_iter().map(|(name, text)| json!([name, text])).collect())
        }
        "stepAnswerGap" => {
            let graph = graph();
            let node = graph.nodes.iter().find(|n| n.id == str_of(a, "nodeId")).ok_or_else(|| WorkflowError::invalid("No node."))?;
            let ended: std::collections::HashSet<String> = strings(&a["ended"]).into_iter().collect();
            w::step_answer_gap(&graph, node, &|id| ended.contains(id)).map_or(Value::Null, |gap| json!({ "kind": gap.kind, "names": gap.names }))
        }
        "readableInputs" => json!(w::readable_answer_inputs(&graph(), str_of(a, "nodeId"), &step_map(&a["latest"]), &strings(&a["inputs"]))),
        "modelAsk" => json!(w::model_answer_ask(&fields())),
        "agentAsk" => json!(w::agent_answer_ask(&fields())),
        "toolFixAsk" => json!(w::tool_answer_fix_ask(&fields(), &value_problems_param(&a["problems"]))),
        "fixAsk" => json!(w::answer_fix_ask(&fields(), &value_problems_param(&a["problems"]))),
        "readAnswer" => read(w::read_answer(&fields(), str_of(a, "text"))),
        "readGivenAnswer" => read(w::read_given_answer(&fields(), &a["value"])),
        "runInputProblems" => problems_value(&w::run_input_problems(&node_param(&a["node"]), str_of(a, "input"))),
        "withRunAnswerSpec" => {
            let node = node_param(&a["node"]);
            let run_node = a.get("runNode").filter(|v| v.is_object()).map(node_param);
            let next = w::with_run_answer_spec(&node, run_node.as_ref());
            json!({ "id": next.id, "kind": next.kind, "fields": next.fields })
        }
        "problemNames" => json!(w::answer_problem_names(&value_problems_param(&a["problems"]))),
        "webhookEvent" => match w::webhook_answer_event(&node_param(&a["node"]), &a["event"]) {
            Ok(event) => json!({ "event": event }),
            Err(problems) => json!({ "problems": problems_value(&problems) }),
        },
        "jsonSchema" => w::answer_json_schema(&fields()),
        "githubOutputInput" => json!(crate::plan::github_output_input(&strings(&a["inputs"]), a["message"].as_str().map(str::to_owned))),
        other => return Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such answer function: {other}"))),
    })
}

fn walk_text(p: &Value) -> Result<Value, WorkflowError> {
    use crate::graph as g;
    let a = &p["args"];
    let fields = a.get("fields").and_then(Value::as_object).cloned().unwrap_or_default();
    Ok(match str_of(p, "fn") {
        "inputText" => json!(g::input_text(&strings(&a["inputs"]))),
        "agentStepText" => json!(g::agent_step_text(str_of(a, "title"), str_of(a, "task"), str_of(a, "input"))),
        "agentHandoffText" => json!(g::agent_handoff_text(str_of(a, "text"), a["files"].as_u64().unwrap_or(0) as usize)),
        "modelStepPrompt" => json!(g::model_step_prompt(str_of(a, "system"), str_of(a, "prompt"), str_of(a, "input"))),
        "conditionPrompt" => json!(g::condition_prompt(str_of(a, "rule"), str_of(a, "input"))),
        "conditionAnswer" => json!(g::condition_answer(str_of(a, "text"))),
        "mediaStepPrompt" => {
            let specs = g::MediaSpecs {
                aspect: str_of(&a["specs"], "aspect").to_owned(),
                duration: a["specs"]["duration"].as_f64().unwrap_or(0.0),
                resolution: a["specs"]["resolution"].as_str().map(str::to_owned),
                transparent: a["specs"]["transparent"].as_bool().unwrap_or(false),
            };
            json!(g::media_step_prompt(&fields, str_of(a, "kind"), str_of(a, "input"), &specs, str_of(a, "provider")))
        }
        "mediaImages" => {
            let inputs: Vec<g::MediaInput> = a["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| g::MediaInput { from: str_of(i, "from").to_owned(), attachment_id: str_of(i, "attachmentId").to_owned(), file: i["file"].as_bool().unwrap_or(false) })
                .collect();
            let images = g::media_images(&fields, str_of(a, "kind"), &inputs);
            Value::Array(images.into_iter().map(|(role, id)| json!({"role": role, "attachmentId": id})).collect())
        }
        "mediaInputText" => {
            let images: Vec<(String, String)> = a["images"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| (str_of(i, "role").to_owned(), str_of(i, "path").to_owned()))
                .collect();
            json!(g::media_input_text(str_of(a, "provider"), str_of(a, "kind"), &images, a["voice"].as_str()))
        }
        "mediaVoice" => json!(g::media_voice(&fields, str_of(a, "kind"), a["voices"].as_bool().unwrap_or(false))),
        "mediaAccount" => json!(g::media_account(&fields)),
        other => return Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such text function: {other}"))),
    })
}

fn ev<T>(r: Result<T, String>) -> Result<Value, WorkflowError>
where
    Value: From<T>,
{
    r.map(Value::from).map_err(WorkflowError::failed)
}

/// `workflows:events.*`: webhook trigger rules, event input parsers and workflow trigger texts.
fn events(name: &str, p: &Value) -> Result<Value, WorkflowError> {
    use crate::events as e;
    Ok(match name {
        "validateTrigger" => ev(e::validate_webhook_trigger(p["eventType"].as_str(), p["filterCount"].as_u64().unwrap_or(0) as usize).map(|()| Value::Null))?,
        "mismatch" => {
            let filters: Vec<(String, Value)> = p["filters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| (str_of(f, "pointer").to_owned(), f["value"].clone()))
                .collect();
            json!(e::webhook_mismatch(p["eventType"].as_str(), &filters, str_of(p, "type"), &p["data"]))
        }
        "runInstruction" => json!(e::webhook_run_instruction(str_of(p, "instruction"), str_of(p, "envelopeJson"))),
        "workflowPayload" => json!(e::workflow_webhook_payload(str_of(p, "envelopeJson"))),
        "parseFilters" => ev(e::parse_event_filters(&p["value"]).map(Value::Array))?,
        "parseInput" => {
            let v = &p["value"];
            match str_of(p, "parser") {
                "listRoutines" => ev(e::parse_list_event_routines(v))?,
                "routineRef" => ev(e::parse_event_routine_ref(v))?,
                "setSecret" => ev(e::parse_set_webhook_secret(v))?,
                "save" => ev(e::parse_save_event_routine(v))?,
                "activity" => ev(e::parse_list_event_activity(v))?,
                "runs" => ev(e::parse_list_event_routine_runs(v))?,
                other => return Err(WorkflowError::invalid(format!("No such parser: {other}"))),
            }
        }
        "localTime" => json!(e::routine_local_time(str_of(p, "scheduledFor"), p["timeZone"].as_str())),
        "scheduleOutput" => json!(e::workflow_schedule_output(str_of(p, "runAt"), str_of(p, "timeZone"))),
        "scheduleRecord" => e::workflow_schedule_record(str_of(p, "output")),
        other => return Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such method: workflows:events.{other}"))),
    })
}

#[derive(Clone, Default)]
struct SharedIngress(std::rc::Rc<std::cell::RefCell<Vec<String>>>);
impl crate::github::Ingress for SharedIngress {
    fn acquire_github(&mut self) {
        self.0.borrow_mut().push("acquireGitHub".into());
    }
    fn acquire_webhooks(&mut self) {
        self.0.borrow_mut().push("acquireWebhooks".into());
    }
    fn reconnect(&mut self) {
        self.0.borrow_mut().push("reconnect".into());
    }
    fn release(&mut self, which: &str) {
        self.0.borrow_mut().push(format!("release:{which}"));
    }
}

fn facts_of(p: &Value) -> Option<crate::github::Facts> {
    crate::github::event_facts(str_of(p, "name"), &p["body"], p["bot"].as_str())
}

/// `workflows:github.*`: trigger matching and the relay logic (mock GitHub only).
fn github(name: &str, p: &Value) -> Result<Value, WorkflowError> {
    use crate::github as g;
    Ok(match name {
        "facts" => facts_of(p).map_or(Value::Null, |f| f.to_value()),
        "objectKey" => json!(g::object_key(&p["change"])),
        "filterRefuses" => match facts_of(p) {
            Some(f) => json!(g::filter_refuses(p["fields"].as_object().unwrap_or(&Map::new()), &f)),
            None => return Err(WorkflowError::invalid("No facts.")),
        },
        "triggerMatches" => match facts_of(p) {
            Some(f) => json!(g::trigger_matches(&p["node"], &f)),
            None => return Err(WorkflowError::invalid("No facts.")),
        },
        "payload" => match facts_of(p) {
            Some(f) => json!(g::workflow_payload(str_of(p, "nodeId"), str_of(p, "deliveryId"), str_of(p, "event"), &f, str_of(p, "receivedAt"))),
            None => return Err(WorkflowError::invalid("No facts.")),
        },
        "withoutStale" => g::without_stale_repositories(&p["graph"]),
        "triggerRepositories" => json!(g::trigger_repositories(&p["node"])),
        "deliveryStatus" => {
            let bytes = body(str_of(p, "bodyBase64"))?;
            let saved = p["saved"].as_bool().unwrap_or(false);
            json!(g::delivery_status(&bytes, |_| saved))
        }
        "publicUrl" => match g::public_webhook_url(str_of(p, "signalUrl"), "/v1/webhooks", str_of(p, "routeId")) {
            Some(url) => json!(url),
            None => return Err(WorkflowError::failed("Invalid URL")),
        },
        "relayScenario" => relay_scenario(p),
        other => return Err(WorkflowError::new(METHOD_NOT_FOUND, format!("No such method: workflows:github.{other}"))),
    })
}

fn relay_scenario(p: &Value) -> Value {
    use crate::github as g;
    let log = SharedIngress::default();
    let mut gh = g::GitHubRelay::new(log.clone());
    let mut wh = g::WebhookRelay::new(log.clone());
    let mut results = Vec::new();
    for op in p["ops"].as_array().into_iter().flatten() {
        let before = log.0.borrow().len();
        let mut result = Value::Null;
        match str_of(op, "op") {
            "gh.setRepositories" => gh.set_repositories(&strings(&op["names"])),
            "gh.stop" => gh.stop(),
            "gh.routed" => result = gh.routed(str_of(op, "name")).cloned().unwrap_or(Value::Null),
            "gh.issueRoute" => {
                let issued = &op["issued"];
                let account = match issued.get("error").and_then(Value::as_str) {
                    Some(e) => Err(e),
                    None => Ok(issued),
                };
                result = match gh.issue_route(op["token"].as_str(), account) {
                    Ok((ticket, repositories)) => json!({"ticket": ticket, "repositories": repositories}),
                    Err(e) => json!({"error": e}),
                };
            }
            "wh.setEnabled" => wh.set_enabled(op["enabled"].as_bool().unwrap_or(false)),
            "wh.setAccountActive" => wh.set_account_active(op["active"].as_bool().unwrap_or(false)),
            "wh.refresh" => wh.refresh(),
            "wh.stop" => wh.stop(),
            _ => {}
        }
        let calls: Vec<String> = log.0.borrow()[before..].to_vec();
        results.push(json!({"result": result, "calls": calls}));
    }
    Value::Array(results)
}
