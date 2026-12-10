//! The `remote` branches of `agentRoutines` and `channelRoutines` (`routine-handlers.ts`,
//! `channel-routine-handlers.ts`): a call for another server goes to its team API through `services.servers()`, with
//! the routes, capability checks (routines that run once, run places, pause reasons, the run command), answer checks
//! and texts of the TypeScript handlers, of `@codebot/team-client` (`routines-once.ts`, `withRoutineRunPlaces`,
//! `withRoutinePauseReasons`) and of `@codebot/contracts` (`isRoutine`, `isChannelRoutine`, the run checks). The
//! remote routine calendar is `buildRoutineCalendar` over `remoteCalendarSource`.
//!
//! The answer checks of the `routines-once-v1`, run place and pause reason routes are SRV2's ports
//! (`codebot_host::events::remote`); the agent summaries check is CATALOG-B's (`decodeAgentSummaries`).
use super::routine_inputs::{self as parse, Owner};
use super::texts::source_text;
use super::{Failure, inputs};
use codebot_app_services::servers::{Decoder, RemoteRequestInit, TEXT_UNSAFE_DATA};
use codebot_app_services::{AppServices, ServiceError};
use codebot_host::events::remote as host;
use codebot_runtime::js_text::utf16_len;
use codebot_servers::urls::encode_uri_component;
use codebot_workflow_app::routine_feed::calendar::{CalendarSource, Owner as CalendarOwner, build_routine_calendar};
use codebot_workflows::schedule::Schedule;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

const ROUTINES_ONCE_CAPABILITY: &str = "routines-once-v1";
const ROUTINE_RUN_PLACE_CAPABILITY: &str = "routine-run-place-v1";
const ROUTINE_PAUSE_REASONS_CAPABILITY: &str = "routine-pause-reasons-v1";
const ROUTINE_RUN_COMMAND_CAPABILITY: &str = "routine-run-command-v1";
/// `CHANNEL_CHATS_CAPABILITY`.
const CHANNEL_CHATS_CAPABILITY: &str = "channel-chats-v1";
const ONCE_LIST: &str = "/v1/routines-once/list";
const ONCE_CREATE: &str = "/v1/routines-once/create";
const ONCE_UPDATE: &str = "/v1/routines-once/update";
const RUN_PLACES_LIST: &str = "/v1/routine-run-places";
const RUN_PLACES_SET: &str = "/v1/routine-run-places/set";
const PAUSE_REASONS_LIST: &str = "/v1/routine-pause-reasons";
const RUN_COMMAND: &str = "/v1/admin/routines/run-command";
/// `TEAM_API_ROUTES.agents.all`.
const AGENTS: &str = "/v1/agents";
/// `CHANNEL_ROUTES`.
const CHANNELS: &str = "/v1/channels";
const CHANNEL_ROUTINES: &str = "/v1/channels/routines";
const CHANNEL_ROUTINE_CREATE: &str = "/v1/channels/routines/create";
const CHANNEL_ROUTINE_UPDATE: &str = "/v1/channels/routines/update";
const CHANNEL_ROUTINE_DELETE: &str = "/v1/channels/routines/delete";
const CHANNEL_ROUTINE_TEST: &str = "/v1/channels/routines/test";
const CHANNEL_ROUTINE_RUNS: &str = "/v1/channels/routines/runs";
/// `INPUT_LIMITS`.
const IDENTIFIER: usize = inputs::IDENTIFIER;
const AGENTS_LIMIT: usize = 100;
const AGENT_NAME: usize = 80;
const AGENT_TITLE: usize = 120;
const ACCOUNT_NAME: usize = 120;
const STORED_CHANNEL_INSTRUCTIONS: usize = 32_000;
const PATH: usize = 4_096;
/// `CHANNEL_FOLDER_LIMIT`, `CHANNEL_PREVIEW_LIMIT`.
const CHANNEL_FOLDERS: usize = 8;
const CHANNEL_PREVIEW: usize = 160;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The channels of this module.
pub const METHODS: &[&str] = &[
    "agent:list-routines",
    "agent:create-routine",
    "agent:update-routine",
    "agent:delete-routine",
    "agent:test-routine",
    "agent:list-routine-runs",
    "agent:automation-run-command",
    "agent:routine-calendar",
    "agent:channel-routines:list",
    "agent:channel-routines:create",
    "agent:channel-routines:update",
    "agent:channel-routines:delete",
    "agent:channel-routines:test",
    "agent:channel-routines:runs",
];

// The checks of `@codebot/contracts` (`ipc-routines.ts`, `ipc-channel-routines.ts`).

fn is_string(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_string)
}

fn is_nullable_string(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null | Value::String(_)))
}

fn is_one_of(value: Option<&Value>, choices: &[&str]) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| choices.contains(&text))
}

fn optional(value: Option<&Value>, check: impl Fn(Option<&Value>) -> bool) -> bool {
    value.is_none() || check(value)
}

/// `isIdentifier` / `isOwnerId`: 1 to 128 UTF-16 units.
fn is_identifier(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| !text.is_empty() && utf16_len(text) <= IDENTIFIER)
}

fn is_bounded(value: Option<&Value>, maximum: usize) -> bool {
    value.and_then(Value::as_str).is_some_and(|text| utf16_len(text) <= maximum)
}

/// `isRoutinePausedByRun`.
fn is_paused_by_run(value: Option<&Value>) -> bool {
    value.is_some_and(|paused| {
        paused.is_object()
            && paused
                .get("scheduledFor")
                .and_then(Value::as_str)
                .and_then(codebot_workflows::jsdate::parse)
                .is_some_and(|ms| !ms.is_nan())
    })
}

/// `isRoutineTrigger`.
fn is_routine_trigger(value: Option<&Value>) -> bool {
    value.is_some_and(|trigger| {
        trigger.is_object()
            && is_string(trigger.get("id"))
            && is_string(trigger.get("routineId"))
            && trigger.get("schedule").is_some_and(|schedule| Schedule::from_value(schedule).is_some())
            && is_string(trigger.get("nextRunAt"))
            && is_string(trigger.get("createdAt"))
            && is_string(trigger.get("updatedAt"))
    })
}

/// `isRoutineFields`.
fn is_routine_fields(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_string(value.get("name"))
        && is_string(value.get("instruction"))
        && value.get("active").is_some_and(Value::is_boolean)
        && is_string(value.get("timezone"))
        && is_routine_trigger(value.get("trigger"))
        && optional(value.get("limitPolicy"), |v| is_one_of(v, &["wait", "skip"]))
        && optional(value.get("missedPolicy"), |v| is_one_of(v, &["skip", "run-once"]))
        && optional(value.get("runIn"), |v| is_one_of(v, &["chat", "thread"]))
        && optional(value.get("pausedByRun"), is_paused_by_run)
        && is_string(value.get("createdAt"))
        && is_string(value.get("updatedAt"))
}

/// `isRoutineMissedRuns`.
fn is_missed_runs(value: Option<&Value>) -> bool {
    value.is_some_and(|missed| {
        missed.is_object()
            && missed
                .get("count")
                .and_then(Value::as_f64)
                .is_some_and(|count| count.fract() == 0.0 && count.abs() <= MAX_SAFE_INTEGER && count >= 1.0)
            && is_nullable_string(missed.get("until"))
    })
}

const RUN_STATUSES: &[&str] = &["queued", "running", "needs-attention", "succeeded", "failed", "interrupted", "cancelled"];
/// `CHANNEL_ROUTINE_RUN_STATUSES`.
const CHANNEL_RUN_STATUSES: &[&str] = &["queued", "running", "needs-attention", "succeeded", "failed", "cancelled"];

/// `isRoutineRunFields`.
fn is_routine_run_fields(value: &Value) -> bool {
    value.is_object()
        && is_string(value.get("id"))
        && is_string(value.get("routineId"))
        && is_nullable_string(value.get("triggerId"))
        && is_one_of(value.get("kind"), &["scheduled", "manual"])
        && optional(value.get("source"), |v| is_one_of(v, &["test", "script", "webhook"]))
        && is_string(value.get("scheduledFor"))
        && is_string(value.get("routineName"))
        && is_string(value.get("instruction"))
        && is_one_of(value.get("status"), RUN_STATUSES)
        && is_nullable_string(value.get("error"))
        && optional(value.get("missed"), is_missed_runs)
        && is_string(value.get("createdAt"))
        && is_string(value.get("updatedAt"))
}

/// `isRoutine`.
fn is_routine(value: &Value) -> bool {
    is_routine_fields(value) && is_string(value.get("agentId"))
}

/// `isRoutineRun`.
fn is_routine_run(value: &Value) -> bool {
    is_routine_run_fields(value) && is_string(value.get("agentId")) && is_nullable_string(value.get("deliveryId"))
}

/// `isChannelRoutine`.
fn is_channel_routine(value: &Value) -> bool {
    is_routine_fields(value) && is_identifier(value.get("channelId"))
}

/// `isChannelRoutineRun`.
fn is_channel_routine_run(value: &Value) -> bool {
    is_routine_run_fields(value)
        && is_identifier(value.get("channelId"))
        && value.get("requestMessageId").is_some_and(|id| id.is_null() || is_identifier(Some(id)))
        && is_one_of(value.get("status"), CHANNEL_RUN_STATUSES)
}

fn one(value: &Value, check: fn(&Value) -> bool) -> Result<Value, String> {
    if check(value) { Ok(value.clone()) } else { Err("Invalid answer.".to_owned()) }
}

fn every(value: &Value, check: fn(&Value) -> bool) -> Result<Value, String> {
    match value.as_array() {
        Some(items) if items.iter().all(check) => Ok(value.clone()),
        _ => Err("Invalid answer.".to_owned()),
    }
}

fn decode_routine(value: &Value) -> Result<Value, String> {
    one(value, is_routine)
}
fn decode_routines(value: &Value) -> Result<Value, String> {
    every(value, is_routine)
}
fn decode_routine_run(value: &Value) -> Result<Value, String> {
    one(value, is_routine_run)
}
fn decode_routine_runs(value: &Value) -> Result<Value, String> {
    every(value, is_routine_run)
}
fn decode_channel_routine(value: &Value) -> Result<Value, String> {
    one(value, is_channel_routine)
}
fn decode_channel_routines(value: &Value) -> Result<Value, String> {
    every(value, is_channel_routine)
}
fn decode_channel_routine_run(value: &Value) -> Result<Value, String> {
    one(value, is_channel_routine_run)
}
fn decode_channel_routine_runs(value: &Value) -> Result<Value, String> {
    every(value, is_channel_routine_run)
}

/// `decodeVoid`.
fn decode_void(value: &Value) -> Result<Value, String> {
    if value.is_null() { Ok(Value::Null) } else { Err("The remote server returned data.".to_owned()) }
}

/// `decodeRoutineRunCommandResponse`.
fn decode_run_command(value: &Value) -> Result<Value, String> {
    match value.get("command") {
        Some(Value::String(command)) if value.is_object() => Ok(Value::String(command.clone())),
        _ => Err("Invalid run command.".to_owned()),
    }
}

// The checks of `decodeChannelSummaries` (`ipc-chat-channels.ts`): the saved channel read as `normalizeSavedChannel`
// reads it, then `isChannelSummary`.

/// `isChannelMember`.
fn is_channel_member(value: &Value) -> bool {
    value.is_object() && is_identifier(value.get("agentId"))
}

/// `isChannelBrowser`.
fn is_channel_browser(value: &Value) -> bool {
    let Some(record) = value.as_object() else { return false };
    match record.get("kind").and_then(Value::as_str) {
        Some("members" | "none") => record.len() == 1,
        Some("member") => is_identifier(record.get("agentId")) && record.len() == 2,
        _ => false,
    }
}

/// `browserIsMember`.
fn browser_is_member(browser: Option<&Value>, members: &[Value]) -> bool {
    let Some(browser) = browser.filter(|browser| is_channel_browser(browser)) else { return true };
    browser["kind"] != "member" || members.iter().any(|member| member.get("agentId") == browser.get("agentId"))
}

/// `isChannelIcon`.
fn is_channel_icon(value: &Value) -> bool {
    let name_ok = value.get("name").and_then(Value::as_str).is_some_and(|name| {
        let mut chars = name.chars();
        name.len() <= 40
            && chars.next().is_some_and(|first| first.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    });
    let hue_ok = value.get("hue").and_then(Value::as_f64).is_some_and(|hue| hue.fract() == 0.0 && (0.0..360.0).contains(&hue));
    value.is_object() && name_ok && hue_ok
}

/// `normalizeChannelDraft`: an old channel's `purpose` becomes its instructions.
fn normalize_draft(value: &Value) -> Option<Map<String, Value>> {
    let record = value.as_object()?;
    if !record.contains_key("purpose") {
        return Some(record.clone());
    }
    let mut normalized = Map::new();
    normalized.insert("title".to_owned(), json!(""));
    let purpose = record.get("purpose").and_then(Value::as_str).unwrap_or_default();
    normalized.insert("instructions".to_owned(), json!(purpose));
    for (key, item) in record {
        if key != "purpose" {
            normalized.insert(key.clone(), item.clone());
        }
    }
    Some(normalized)
}

/// `normalizeSavedChannel`: `readableBrowser`, `readableLead`, then an unreadable icon is dropped.
fn normalize_saved_channel(value: &Value) -> Option<Map<String, Value>> {
    let mut channel = normalize_draft(value)?;
    let members: Vec<Value> = match channel.get("members").and_then(Value::as_array) {
        Some(members) => members.iter().filter(|member| is_channel_member(member)).cloned().collect(),
        None => Vec::new(),
    };
    if let Some(browser) = channel.get("browser")
        && !(is_channel_browser(browser) && browser_is_member(Some(browser), &members))
    {
        channel.insert("browser".to_owned(), json!({ "kind": "none" }));
    }
    if is_identifier(channel.get("leadAgentId")) && channel.get("members").is_some_and(Value::is_array) {
        let lead = channel.get("leadAgentId").cloned();
        if !members.iter().any(|member| member.get("agentId") == lead.as_ref()) {
            let first = members.first().and_then(|member| member.get("agentId").cloned()).unwrap_or(Value::Null);
            channel.insert("leadAgentId".to_owned(), first);
        }
    }
    if channel.get("icon").is_some_and(|icon| !icon.is_null() && !is_channel_icon(icon)) {
        channel.shift_remove("icon");
    }
    Some(channel)
}

fn sequence(value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64).is_some_and(|number| number.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&number))
}

/// `isChannelDraft(value, INPUT_LIMITS.storedChannelInstructions)`.
fn is_channel_draft(value: &Map<String, Value>) -> bool {
    let Some(members) = value.get("members").and_then(Value::as_array) else { return false };
    let mut agents = std::collections::HashSet::new();
    value.get("name").and_then(Value::as_str).is_some_and(|name| utf16_len(name) <= AGENT_NAME && !name.trim().is_empty())
        && is_bounded(value.get("title"), AGENT_TITLE)
        && is_bounded(value.get("instructions"), STORED_CHANNEL_INSTRUCTIONS)
        && optional(value.get("isolated"), |v| v.is_some_and(Value::is_boolean))
        && optional(value.get("browser"), |v| v.is_some_and(is_channel_browser))
        && members.len() <= AGENTS_LIMIT
        && members.iter().all(is_channel_member)
        && members.iter().all(|member| agents.insert(member["agentId"].as_str().unwrap_or_default().to_owned()))
        && value.get("leadAgentId").is_some_and(|lead| {
            lead.is_null() || (is_identifier(Some(lead)) && members.iter().any(|member| member.get("agentId") == Some(lead)))
        })
        && value.get("icon").is_none_or(|icon| icon.is_null() || is_channel_icon(icon))
        && browser_is_member(value.get("browser"), members)
}

/// `isChannelFolderPaths`.
fn is_folder_paths(value: &Value) -> bool {
    value.as_array().is_some_and(|paths| {
        paths.len() <= CHANNEL_FOLDERS
            && paths.iter().all(|path| path.as_str().is_some_and(|path| !path.is_empty() && utf16_len(path) <= PATH))
    })
}

/// `isChannel`.
fn is_channel(value: &Map<String, Value>) -> bool {
    is_channel_draft(value)
        && is_identifier(value.get("id"))
        && value.get("archived").is_some_and(Value::is_boolean)
        && sequence(value.get("revision"))
        && is_bounded(value.get("createdAt"), 80)
        && value.get("imageUrl").is_none_or(|url| url.is_null() || is_bounded(Some(url), 2048))
        && value.get("folders").is_none_or(is_folder_paths)
}

/// `isChannelPreview`.
fn is_channel_preview(value: &Value) -> bool {
    value.is_object()
        && is_bounded(value.get("authorName"), ACCOUNT_NAME)
        && value.get("author").is_none_or(|author| {
            author.is_object()
                && is_one_of(author.get("kind"), &["member", "agent", "coordinator"])
                && is_identifier(author.get("id"))
        })
        && optional(value.get("status"), |v| is_one_of(v, &["streaming", "completed", "failed", "interrupted"]))
        && is_bounded(value.get("text"), CHANNEL_PREVIEW)
        && is_bounded(value.get("at"), 80)
}

/// `isChannelSummary`.
fn is_channel_summary(value: &Map<String, Value>) -> bool {
    is_channel(value)
        && sequence(value.get("unreadCount"))
        && sequence(value.get("activeTasks"))
        && value.get("openTasks").is_none_or(|open| sequence(Some(open)))
        && value.get("lastMessage").is_some_and(|last| last.is_null() || is_channel_preview(last))
        && value.get("threads").is_none_or(|threads| {
            threads.as_array().is_some_and(|threads| {
                threads.len() <= AGENTS_LIMIT
                    && threads.iter().all(|thread| {
                        thread.is_object() && is_identifier(thread.get("agentId")) && is_identifier(thread.get("threadId"))
                    })
            })
        })
}

/// `decodeChannelSummaries`.
fn decode_channel_summaries(value: &Value) -> Result<Value, String> {
    let invalid = || "Invalid channel list response.".to_owned();
    let items = value.as_array().ok_or_else(invalid)?;
    let mut summaries = Vec::with_capacity(items.len());
    for item in items {
        let summary = normalize_saved_channel(item).filter(is_channel_summary).ok_or_else(invalid)?;
        summaries.push(Value::Object(summary));
    }
    Ok(Value::Array(summaries))
}

// `@codebot/team-client`.

/// `withRoutineRunPlaces(routines, places)`.
fn with_run_places(routines: Vec<Value>, places: &[Value]) -> Vec<Value> {
    let place_of: HashMap<&str, &Value> =
        places.iter().filter_map(|place| Some((place.get("routineId")?.as_str()?, place.get("runIn")?))).collect();
    routines
        .into_iter()
        .map(|mut routine| {
            let id = routine["id"].as_str().unwrap_or_default().to_owned();
            if let (Some(run_in), Some(fields)) = (place_of.get(id.as_str()), routine.as_object_mut()) {
                fields.insert("runIn".to_owned(), (*run_in).clone());
            }
            routine
        })
        .collect()
}

/// `withRoutinePauseReasons(routines, reasons)`.
fn with_pause_reasons(routines: Vec<Value>, reasons: &[Value]) -> Vec<Value> {
    if reasons.is_empty() {
        return routines;
    }
    let reason_of: HashMap<&str, &Value> =
        reasons.iter().filter_map(|reason| Some((reason.get("routineId")?.as_str()?, reason.get("scheduledFor")?))).collect();
    routines
        .into_iter()
        .map(|mut routine| {
            if routine["active"] == true {
                return routine;
            }
            let id = routine["id"].as_str().unwrap_or_default().to_owned();
            let Some(scheduled_for) = reason_of.get(id.as_str()) else { return routine };
            let paused = json!({ "scheduledFor": scheduled_for });
            if is_paused_by_run(Some(&paused))
                && let Some(fields) = routine.as_object_mut()
            {
                fields.insert("pausedByRun".to_owned(), paused);
            }
            routine
        })
        .collect()
}

/// `{ ...routine, <field>: owner }` for each once routine, then `isRoutine` / `isChannelRoutine` (`asAgentRoutine`,
/// `asChannelRoutine`).
fn owned(routines: Vec<Value>, owner: Owner, id: &str) -> Result<Vec<Value>, Failure> {
    routines
        .into_iter()
        .map(|mut routine| {
            if let Some(fields) = routine.as_object_mut() {
                fields.insert(owner.field().to_owned(), json!(id));
            }
            let fits = match owner {
                Owner::Agent => is_routine(&routine),
                Owner::Channel => is_channel_routine(&routine),
            };
            if fits { Ok(routine) } else { Err(unsafe_data()) }
        })
        .collect()
}

/// `isOnceSchedule(schedule)`.
fn is_once_schedule(schedule: Option<&Value>) -> bool {
    schedule.is_some_and(|schedule| schedule["kind"] == "once")
}

/// `routinesOnceUnsupported()`.
fn once_unsupported() -> Failure {
    Failure::plain(source_text("error.team.routinesOnceUnsupported", &[]))
}

/// `requireReleasedScheduleOn(schedule, once)`.
fn require_released_schedule(schedule: Option<&Value>, once: bool) -> Result<(), Failure> {
    if !once && is_once_schedule(schedule) { Err(once_unsupported()) } else { Ok(()) }
}

fn unsafe_data() -> Failure {
    ServiceError::with_reference(TEXT_UNSAFE_DATA, "code/protocol_error").into()
}

/// `TEAM_API_ROUTES.agent.routines(agentId)` and the others.
fn routines_route(agent: &str) -> String {
    format!("/v1/agents/{}/routines", encode_uri_component(agent))
}

fn routine_route(agent: &str, routine: &str) -> String {
    format!("{}/{}", routines_route(agent), encode_uri_component(routine))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// The once owner of an input (`{ kind, id }`) and the input's other fields (without the owner and `skip`).
fn once_body(input: &Value, owner: Owner, routine: Option<&str>) -> Value {
    let id = text(input, owner.field());
    let kind = match owner {
        Owner::Agent => "agent",
        Owner::Channel => "channel",
    };
    let mut body = Map::new();
    body.insert("owner".to_owned(), json!({ "kind": kind, "id": id }));
    if let Some(routine) = routine {
        body.insert("id".to_owned(), json!(routine));
    }
    for (key, value) in input.as_object().into_iter().flatten() {
        if key != owner.field() && key != "routineId" {
            body.insert(key.clone(), value.clone());
        }
    }
    Value::Object(body)
}

fn without(input: &Value, field: &str) -> Value {
    let mut copy = input.clone();
    if let Some(fields) = copy.as_object_mut() {
        fields.shift_remove(field);
    }
    copy
}

/// The routine calls of other servers for one app.
pub struct RemoteRoutines {
    services: AppServices,
}

impl RemoteRoutines {
    pub fn new(services: AppServices) -> Self {
        Self { services }
    }

    /// Answers a call for another server; `None` for a call of this computer or a name that is not one of [`METHODS`].
    pub async fn call(&self, method: &str, params: &Value) -> Option<Result<Value, Failure>> {
        if !METHODS.contains(&method) {
            return None;
        }
        let (server, input) = match Self::routed(method, params) {
            Ok(Some(routed)) => routed,
            Ok(None) => return None,
            Err(failure) => return Some(Err(failure)),
        };
        Some(self.answer(method, &server, input).await)
    }

    fn routed(method: &str, params: &Value) -> Result<Option<(String, Value)>, Failure> {
        let check = |parse: &dyn Fn(&Value) -> inputs::Checked<Value>| -> Result<Option<(String, Value)>, Failure> {
            let (server, payload) = inputs::agent_request(params, parse).map_err(Failure::plain)?;
            Ok((server != inputs::LOCAL_SERVER_ID).then_some((server, payload)))
        };
        match method {
            "agent:list-routines" => check(&|value| inputs::agent_id(value).map(Value::String)),
            "agent:channel-routines:list" => check(&|value| inputs::channel_id(value).map(Value::String)),
            "agent:create-routine" => check(&|value| parse::create(value, Owner::Agent)),
            "agent:update-routine" => check(&|value| parse::update(value, Owner::Agent)),
            "agent:delete-routine" | "agent:test-routine" | "agent:automation-run-command" => {
                check(&|value| parse::reference(value, Owner::Agent))
            }
            "agent:list-routine-runs" => check(&|value| parse::list_runs(value, Owner::Agent)),
            "agent:routine-calendar" => check(&|value| parse::calendar(value).map(|(from, to)| json!([from, to]))),
            "agent:channel-routines:create" => check(&|value| parse::create(value, Owner::Channel)),
            "agent:channel-routines:update" => check(&|value| parse::update(value, Owner::Channel)),
            "agent:channel-routines:delete" | "agent:channel-routines:test" => {
                check(&|value| parse::reference(value, Owner::Channel))
            }
            "agent:channel-routines:runs" => check(&|value| parse::list_runs(value, Owner::Channel)),
            _ => Ok(None),
        }
    }

    async fn supports(&self, server: &str, capability: &str) -> bool {
        self.services.servers().supports_capability(server, capability).await
    }

    async fn request(&self, server: &str, path: &str, init: RemoteRequestInit, decode: Decoder) -> Result<Value, Failure> {
        Ok(self.services.servers().request_decoded(server, path, init, decode).await?)
    }

    async fn get(&self, server: &str, path: &str, decode: Decoder) -> Result<Value, Failure> {
        self.request(server, path, RemoteRequestInit::default(), decode).await
    }

    async fn post(&self, server: &str, path: &str, body: Value, decode: Decoder) -> Result<Value, Failure> {
        self.request(server, path, RemoteRequestInit::post(body), decode).await
    }

    fn method(method: &str, body: Option<Value>) -> RemoteRequestInit {
        RemoteRequestInit { method: Some(method.to_owned()), body, timeout_ms: None }
    }

    async fn answer(&self, method: &str, server: &str, input: Value) -> Result<Value, Failure> {
        match method {
            "agent:list-routines" => self.list_agent_routines(server, input.as_str().unwrap_or_default()).await,
            "agent:create-routine" => self.create_agent_routine(server, input).await,
            "agent:update-routine" => self.update_agent_routine(server, input).await,
            "agent:delete-routine" => {
                let route = routine_route(text(&input, "agentId"), text(&input, "routineId"));
                self.request(server, &route, Self::method("DELETE", None), decode_void).await
            }
            "agent:test-routine" => {
                let route = format!("{}/test", routine_route(text(&input, "agentId"), text(&input, "routineId")));
                self.request(server, &route, Self::method("POST", None), decode_routine_run).await
            }
            "agent:list-routine-runs" => {
                let route = format!("{}/runs", routine_route(text(&input, "agentId"), text(&input, "routineId")));
                self.get(server, &format!("{route}?limit={}", input["limit"]), decode_routine_runs).await
            }
            "agent:automation-run-command" => {
                if !self.supports(server, ROUTINE_RUN_COMMAND_CAPABILITY).await {
                    return Err(Failure::plain(source_text("error.team.routineRunCommandUnsupported", &[])));
                }
                let body = json!({ "agentId": input["agentId"], "routineId": input["routineId"] });
                self.post(server, RUN_COMMAND, body, decode_run_command).await
            }
            "agent:routine-calendar" => self.calendar(server, &input).await,
            "agent:channel-routines:list" => {
                let channel = input.as_str().unwrap_or_default();
                let released = self.post(server, CHANNEL_ROUTINES, json!({ "channelId": channel }), decode_channel_routines);
                self.with_once(server, released, Owner::Channel, channel).await
            }
            "agent:channel-routines:create" => {
                if is_once_schedule(input.get("schedule")) {
                    let once = self.supports(server, ROUTINES_ONCE_CAPABILITY).await;
                    require_released_schedule(input.get("schedule"), once)?;
                    return self.save_once(server, ONCE_CREATE, &input, Owner::Channel, None).await;
                }
                self.post(server, CHANNEL_ROUTINE_CREATE, input, decode_channel_routine).await
            }
            "agent:channel-routines:update" => {
                if self.supports(server, ROUTINES_ONCE_CAPABILITY).await {
                    let routine = text(&input, "routineId").to_owned();
                    return self.save_once(server, ONCE_UPDATE, &input, Owner::Channel, Some(&routine)).await;
                }
                require_released_schedule(input.get("schedule"), false)?;
                self.post(server, CHANNEL_ROUTINE_UPDATE, input, decode_channel_routine).await
            }
            "agent:channel-routines:delete" => self.post(server, CHANNEL_ROUTINE_DELETE, input, decode_void).await,
            "agent:channel-routines:test" => self.post(server, CHANNEL_ROUTINE_TEST, input, decode_channel_routine_run).await,
            "agent:channel-routines:runs" => self.post(server, CHANNEL_ROUTINE_RUNS, input, decode_channel_routine_runs).await,
            _ => Err(Failure::plain(format!("Unknown routine channel: {method}"))),
        }
    }

    /// `listOnceAgentRoutines` / `listOnceChannelRoutines`.
    async fn list_once(&self, server: &str, owner: Owner, id: &str) -> Result<Vec<Value>, Failure> {
        let body = once_body(&json!({ owner.field(): id }), owner, None);
        let routines = self.post(server, ONCE_LIST, body, host::decode_once_routines).await?;
        owned(routines.as_array().cloned().unwrap_or_default(), owner, id)
    }

    /// `withOnceRoutines(remoteServers, serverId, released, listOnce)`: with the once capability, both lists (at the
    /// same time), the once routines last.
    async fn with_once(
        &self,
        server: &str,
        released: impl std::future::Future<Output = Result<Value, Failure>>,
        owner: Owner,
        id: &str,
    ) -> Result<Value, Failure> {
        if !self.supports(server, ROUTINES_ONCE_CAPABILITY).await {
            return released.await;
        }
        let (list, once) = tokio::join!(released, self.list_once(server, owner, id));
        let mut routines = list?.as_array().cloned().unwrap_or_default();
        routines.extend(once?);
        Ok(Value::Array(routines))
    }

    /// `createOnce*` / `update*Once`: the saved routine with its owner.
    async fn save_once(&self, server: &str, path: &str, input: &Value, owner: Owner, routine: Option<&str>) -> Result<Value, Failure> {
        let saved = self.post(server, path, once_body(input, owner, routine), host::decode_once_saved).await?;
        let mut routines = owned(vec![saved], owner, text(input, owner.field()))?;
        Ok(routines.remove(0))
    }

    /// The remote `listRoutines`: the routines with their run places and pause reasons (when the server has them),
    /// then the once routines.
    async fn list_agent_routines(&self, server: &str, agent: &str) -> Result<Value, Failure> {
        let released = async {
            let route = routines_route(agent);
            let routines = self.get(server, &route, decode_routines);
            let run_places = self.supports(server, ROUTINE_RUN_PLACE_CAPABILITY).await;
            let pause_reasons = self.supports(server, ROUTINE_PAUSE_REASONS_CAPABILITY).await;
            if !run_places && !pause_reasons {
                return routines.await;
            }
            let body = json!({ "agentId": agent });
            let places = async {
                if run_places { self.post(server, RUN_PLACES_LIST, body.clone(), host::decode_routine_run_places).await } else { Ok(json!([])) }
            };
            let reasons = async {
                if pause_reasons {
                    self.post(server, PAUSE_REASONS_LIST, body.clone(), host::decode_routine_pause_reasons).await
                } else {
                    Ok(json!([]))
                }
            };
            let (list, places, reasons) = tokio::join!(routines, places, reasons);
            let (list, places, reasons) = (list?, places?, reasons?);
            let list = list.as_array().cloned().unwrap_or_default();
            let placed = with_run_places(list, places.as_array().map(Vec::as_slice).unwrap_or_default());
            Ok(Value::Array(with_pause_reasons(placed, reasons.as_array().map(Vec::as_slice).unwrap_or_default())))
        };
        self.with_once(server, released, Owner::Agent, agent).await
    }

    /// The remote `createRoutine`.
    async fn create_agent_routine(&self, server: &str, input: Value) -> Result<Value, Failure> {
        if is_once_schedule(input.get("schedule")) {
            let once = self.supports(server, ROUTINES_ONCE_CAPABILITY).await;
            require_released_schedule(input.get("schedule"), once)?;
            return self.save_once(server, ONCE_CREATE, &input, Owner::Agent, None).await;
        }
        let route = routines_route(text(&input, "agentId"));
        let routine = self.post(server, &route, without(&input, "runIn"), decode_routine).await?;
        self.with_run_place(server, routine, input.get("runIn"), true).await
    }

    /// The remote `updateRoutine`.
    async fn update_agent_routine(&self, server: &str, input: Value) -> Result<Value, Failure> {
        if self.supports(server, ROUTINES_ONCE_CAPABILITY).await {
            let routine = text(&input, "routineId").to_owned();
            return self.save_once(server, ONCE_UPDATE, &input, Owner::Agent, Some(&routine)).await;
        }
        require_released_schedule(input.get("schedule"), false)?;
        let route = routine_route(text(&input, "agentId"), text(&input, "routineId"));
        let routine = self.request(server, &route, Self::method("PATCH", Some(without(&input, "runIn"))), decode_routine).await?;
        self.with_run_place(server, routine, input.get("runIn"), false).await
    }

    /// `withRemoteRunPlace(remoteServers, serverId, routine, runIn, created)`.
    async fn with_run_place(&self, server: &str, routine: Value, run_in: Option<&Value>, created: bool) -> Result<Value, Failure> {
        let Some(run_in) = run_in.filter(|run_in| run_in.as_str().is_some_and(|text| !text.is_empty())) else {
            return Ok(routine);
        };
        if !self.supports(server, ROUTINE_RUN_PLACE_CAPABILITY).await {
            return Ok(routine);
        }
        let body = json!({ "agentId": routine["agentId"], "routineId": routine["id"], "runIn": run_in });
        let placed = self.post(server, RUN_PLACES_SET, body, host::decode_routine_run_place).await;
        let place = match placed {
            Ok(place) => place["runIn"].clone(),
            Err(failure) if !created => return Err(failure),
            Err(_) => {
                tracing::warn!("The run place of a new remote routine was not set. The routine runs in the chat.");
                json!("chat")
            }
        };
        let mut routine = routine;
        if let Some(fields) = routine.as_object_mut() {
            fields.insert("runIn".to_owned(), place);
        }
        Ok(routine)
    }

    /// `calendar(input, remoteCalendarSource(remoteServers, serverId))`: the source reads the server synchronously
    /// (the calendar builder is synchronous), so the build runs on a blocking thread.
    async fn calendar(&self, server: &str, range: &Value) -> Result<Value, Failure> {
        let (from, to) = (range[0].as_i64().unwrap_or_default(), range[1].as_i64().unwrap_or_default());
        let once = self.supports(server, ROUTINES_ONCE_CAPABILITY).await;
        let channels = self.supports(server, CHANNEL_CHATS_CAPABILITY).await;
        let source = RemoteCalendar {
            routines: RemoteRoutines::new(self.services.clone()),
            server: server.to_owned(),
            once,
            channels,
            runtime: tokio::runtime::Handle::current(),
        };
        let now = codebot_workflow_app::js::now_ms();
        tokio::task::spawn_blocking(move || build_routine_calendar(from, to, now, &source))
            .await
            .map_err(|error| Failure::plain(format!("The routine calendar task failed: {error}")))?
            .map_err(|failure| Failure { message: failure.message, reference: failure.reference })
    }
}

/// `remoteCalendarSource(remoteServers, serverId)`.
struct RemoteCalendar {
    routines: RemoteRoutines,
    server: String,
    once: bool,
    channels: bool,
    runtime: tokio::runtime::Handle,
}

type CalendarOutcome<T> = codebot_workflow_app::fail::Outcome<T>;

fn calendar_failure(failure: Failure) -> codebot_workflow_app::fail::Failure {
    codebot_workflow_app::fail::Failure { message: failure.message, reference: failure.reference }
}

impl RemoteCalendar {
    fn block<T>(&self, work: impl std::future::Future<Output = Result<T, Failure>>) -> CalendarOutcome<T> {
        self.runtime.block_on(work).map_err(calendar_failure)
    }

    /// `withOnce(released, ROUTINES_ONCE_ROUTES.list, decode, owner)`.
    async fn with_once(&self, released: Result<Value, Failure>, owner: Owner, id: &str) -> Result<Vec<Value>, Failure> {
        let mut routines = released?.as_array().cloned().unwrap_or_default();
        if self.once {
            routines.extend(self.routines.list_once(&self.server, owner, id).await?);
        }
        Ok(routines)
    }
}

impl CalendarSource for RemoteCalendar {
    fn owners(&self) -> CalendarOutcome<Vec<CalendarOwner>> {
        let remote = &self.routines;
        self.block(async {
            let agents = remote.get(&self.server, AGENTS, codebot_app_catalog::import::contract::decode_agent_summaries);
            let channels = async {
                if self.channels { remote.get(&self.server, CHANNELS, decode_channel_summaries).await } else { Ok(json!([])) }
            };
            let (agents, channels) = tokio::join!(agents, channels);
            let (agents, channels) = (agents?, channels?);
            let mut owners: Vec<CalendarOwner> = agents
                .as_array()
                .into_iter()
                .flatten()
                .map(|agent| CalendarOwner::Agent(agent["id"].as_str().unwrap_or_default().to_owned()))
                .collect();
            owners.extend(
                channels
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|channel| channel["archived"] != true)
                    .map(|channel| CalendarOwner::Channel(channel["id"].as_str().unwrap_or_default().to_owned())),
            );
            Ok(owners)
        })
    }

    fn routines(&self, owner: &CalendarOwner) -> CalendarOutcome<Vec<Value>> {
        let remote = &self.routines;
        self.block(async {
            match owner {
                CalendarOwner::Agent(agent) => {
                    let released = remote.get(&self.server, &routines_route(agent), decode_routines).await;
                    self.with_once(released, Owner::Agent, agent).await
                }
                CalendarOwner::Channel(channel) => {
                    let body = json!({ "channelId": channel });
                    let released = remote.post(&self.server, CHANNEL_ROUTINES, body, decode_channel_routines).await;
                    self.with_once(released, Owner::Channel, channel).await
                }
            }
        })
    }

    fn runs(&self, owner: &CalendarOwner, routine_id: &str, limit: usize) -> CalendarOutcome<Vec<Value>> {
        let remote = &self.routines;
        self.block(async {
            let runs = match owner {
                CalendarOwner::Agent(agent) => {
                    let route = format!("{}/runs?limit={limit}", routine_route(agent, routine_id));
                    remote.get(&self.server, &route, decode_routine_runs).await?
                }
                CalendarOwner::Channel(channel) => {
                    let body = json!({ "channelId": channel, "routineId": routine_id, "limit": limit });
                    remote.post(&self.server, CHANNEL_ROUTINE_RUNS, body, decode_channel_routine_runs).await?
                }
            };
            Ok(runs.as_array().cloned().unwrap_or_default())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use codebot_app_services::RemoteServers;
    use std::sync::{Arc, Mutex};

    type Recorded = (String, Option<String>, Option<Value>);

    #[derive(Default)]
    struct Remote {
        capabilities: Mutex<Vec<&'static str>>,
        answers: Mutex<HashMap<String, Vec<Value>>>,
        calls: Mutex<Vec<Recorded>>,
    }

    impl Remote {
        fn answer(&self, path: &str, value: Value) {
            self.answers.lock().unwrap().entry(path.to_owned()).or_default().push(value);
        }
        fn can(&self, capability: &'static str) {
            self.capabilities.lock().unwrap().push(capability);
        }
        fn calls(&self) -> Vec<Recorded> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl RemoteServers for Remote {
        async fn supports_capability(&self, server_id: &str, capability: &str) -> bool {
            server_id == "s1" && self.capabilities.lock().unwrap().contains(&capability)
        }
        async fn request(&self, _server: &str, path: &str, init: RemoteRequestInit) -> Result<Value, ServiceError> {
            self.calls.lock().unwrap().push((path.to_owned(), init.method, init.body));
            let mut answers = self.answers.lock().unwrap();
            match answers.get_mut(path) {
                Some(list) if !list.is_empty() => Ok(list.remove(0)),
                _ => Ok(Value::Null),
            }
        }
    }

    fn setup() -> (Arc<RemoteRoutines>, Arc<Remote>) {
        let services = AppServices::default();
        let remote = Arc::new(Remote::default());
        services.install_servers(remote.clone());
        (Arc::new(RemoteRoutines::new(services)), remote)
    }

    async fn call(routines: &RemoteRoutines, method: &str, payload: Value) -> Result<Value, Failure> {
        routines.call(method, &json!({ "serverId": "s1", "payload": payload })).await.expect("a remote call")
    }

    fn schedule() -> Value {
        json!({ "kind": "daily", "time": "09:00" })
    }

    fn fields(id: &str, active: bool) -> Value {
        json!({
            "id": id, "name": "n", "instruction": "i", "active": active, "timezone": "UTC",
            "trigger": { "id": "t", "routineId": id, "schedule": schedule(), "nextRunAt": "x", "createdAt": "c", "updatedAt": "u" },
            "createdAt": "c", "updatedAt": "u",
        })
    }

    fn routine(id: &str, active: bool) -> Value {
        let mut routine = fields(id, active);
        routine["agentId"] = json!("a1");
        routine
    }

    fn run(id: &str) -> Value {
        json!({
            "id": id, "routineId": "r1", "triggerId": null, "kind": "manual", "scheduledFor": "s", "routineName": "n",
            "instruction": "i", "status": "queued", "error": null, "createdAt": "c", "updatedAt": "u",
        })
    }

    #[tokio::test]
    async fn this_computer_and_other_channels_stay_local() {
        let (routines, remote) = setup();
        assert!(routines.call("agent:list-routines", &json!({ "serverId": "local", "payload": "a1" })).await.is_none());
        assert!(routines.call("agent:list-memories", &json!({ "serverId": "s1", "payload": "a1" })).await.is_none());
        let bad = routines.call("agent:list-routines", &json!("a1")).await.unwrap().unwrap_err();
        assert_eq!(bad.message, "Invalid agent request.");
        let bad = call(&routines, "agent:delete-routine", json!({ "agentId": "a1" })).await.unwrap_err();
        assert_eq!(bad.message, "routineId is required.");
        assert!(remote.calls().is_empty());
    }

    #[tokio::test]
    async fn an_old_host_lists_routines_and_runs_on_the_agent_routes() {
        let (routines, remote) = setup();
        remote.answer("/v1/agents/a%2F1/routines", json!([routine("r1", true)]));
        assert_eq!(call(&routines, "agent:list-routines", json!("a/1")).await.unwrap(), json!([routine("r1", true)]));
        remote.answer("/v1/agents/a1/routines/r1/runs?limit=50", json!([{ "agentId": "a1", "deliveryId": null }]));
        let refused = call(&routines, "agent:list-routine-runs", json!({ "agentId": "a1", "routineId": "r1" })).await.unwrap_err();
        assert_eq!((refused.message.as_str(), refused.reference.as_deref()), (TEXT_UNSAFE_DATA, Some("code/protocol_error")));
        call(&routines, "agent:delete-routine", json!({ "agentId": "a1", "routineId": "r1" })).await.unwrap();
        let calls = remote.calls();
        assert_eq!(calls[0], ("/v1/agents/a%2F1/routines".to_owned(), None, None));
        assert_eq!(calls[2], ("/v1/agents/a1/routines/r1".to_owned(), Some("DELETE".to_owned()), None));
    }

    #[tokio::test]
    async fn run_places_pause_reasons_and_once_routines_join_the_list() {
        let (routines, remote) = setup();
        for capability in [ROUTINE_RUN_PLACE_CAPABILITY, ROUTINE_PAUSE_REASONS_CAPABILITY, ROUTINES_ONCE_CAPABILITY] {
            remote.can(capability);
        }
        remote.answer("/v1/agents/a1/routines", json!([routine("r1", true), routine("r2", false)]));
        remote.answer(RUN_PLACES_LIST, json!({ "routines": [{ "routineId": "r1", "runIn": "thread" }] }));
        remote.answer(PAUSE_REASONS_LIST, json!({ "routines": [{ "routineId": "r2", "scheduledFor": "2026-01-01T00:00:00.000Z" }] }));
        let mut once = fields("o1", true);
        once["trigger"]["schedule"] = json!({ "kind": "once", "date": "2026-01-01", "time": "10:00" });
        remote.answer(ONCE_LIST, json!({ "routines": [once.clone()] }));
        let listed = call(&routines, "agent:list-routines", json!("a1")).await.unwrap();
        let mut first = routine("r1", true);
        first["runIn"] = json!("thread");
        let mut second = routine("r2", false);
        second["pausedByRun"] = json!({ "scheduledFor": "2026-01-01T00:00:00.000Z" });
        once["agentId"] = json!("a1");
        assert_eq!(listed, json!([first, second, once]));
        let once = remote.calls().into_iter().find(|call| call.0 == ONCE_LIST).unwrap();
        assert_eq!(once.2, Some(json!({ "owner": { "kind": "agent", "id": "a1" } })));
    }

    #[tokio::test]
    async fn a_once_routine_needs_the_capability() {
        let (routines, remote) = setup();
        let once = json!({ "kind": "once", "date": "2026-01-01", "time": "10:00" });
        let input = json!({ "agentId": "a1", "name": "n", "instruction": "i", "active": true, "timezone": "UTC", "schedule": once });
        let refused = call(&routines, "agent:create-routine", input.clone()).await.unwrap_err();
        assert_eq!(refused.message, "This connection cannot save routines that run once.");
        let update = json!({ "agentId": "a1", "routineId": "r1", "schedule": once });
        let refused = call(&routines, "agent:update-routine", update.clone()).await.unwrap_err();
        assert_eq!(refused.message, "This connection cannot save routines that run once.");
        assert!(remote.calls().is_empty());
        remote.can(ROUTINES_ONCE_CAPABILITY);
        remote.answer(ONCE_CREATE, json!({ "routine": fields("o1", true) }));
        assert_eq!(call(&routines, "agent:create-routine", input).await.unwrap(), routine("o1", true));
        remote.answer(ONCE_UPDATE, json!({ "routine": fields("o1", true) }));
        assert_eq!(call(&routines, "agent:update-routine", update).await.unwrap(), routine("o1", true));
        let calls = remote.calls();
        assert_eq!(
            calls[0].2,
            Some(json!({ "owner": { "kind": "agent", "id": "a1" }, "name": "n", "instruction": "i", "active": true, "timezone": "UTC", "schedule": once }))
        );
        assert_eq!(calls[1].2, Some(json!({ "owner": { "kind": "agent", "id": "a1" }, "id": "r1", "schedule": once })));
    }

    #[tokio::test]
    async fn a_new_routine_gets_its_run_place_or_runs_in_the_chat() {
        let (routines, remote) = setup();
        remote.can(ROUTINE_RUN_PLACE_CAPABILITY);
        remote.answer("/v1/agents/a1/routines", routine("r1", true));
        let input = json!({ "agentId": "a1", "name": "n", "instruction": "i", "active": true, "timezone": "UTC", "schedule": schedule(), "runIn": "thread" });
        let created = call(&routines, "agent:create-routine", input).await.unwrap();
        assert_eq!(created["runIn"], "chat");
        let calls = remote.calls();
        assert_eq!(calls[0].1.as_deref(), Some("POST"));
        assert!(calls[0].2.as_ref().unwrap().get("runIn").is_none());
        assert_eq!(calls[1].0, RUN_PLACES_SET);
        assert_eq!(calls[1].2, Some(json!({ "agentId": "a1", "routineId": "r1", "runIn": "thread" })));
        remote.answer("/v1/agents/a1/routines/r1", routine("r1", true));
        let update = json!({ "agentId": "a1", "routineId": "r1", "runIn": "thread" });
        assert!(call(&routines, "agent:update-routine", update).await.is_err());
    }

    #[tokio::test]
    async fn the_run_command_needs_its_capability() {
        let (routines, remote) = setup();
        let reference = json!({ "agentId": "a1", "routineId": "r1" });
        let refused = call(&routines, "agent:automation-run-command", reference.clone()).await.unwrap_err();
        assert_eq!(refused.message, "This connection cannot give the run command of a routine.");
        remote.can(ROUTINE_RUN_COMMAND_CAPABILITY);
        remote.answer(RUN_COMMAND, json!({ "command": "codebot run r1" }));
        assert_eq!(call(&routines, "agent:automation-run-command", reference.clone()).await.unwrap(), json!("codebot run r1"));
        assert_eq!(remote.calls()[0], (RUN_COMMAND.to_owned(), Some("POST".to_owned()), Some(reference)));
    }

    #[tokio::test]
    async fn channel_routines_post_to_the_channel_routes() {
        let (routines, remote) = setup();
        let mut channel_routine = fields("r1", true);
        channel_routine["channelId"] = json!("c1");
        remote.answer(CHANNEL_ROUTINES, json!([channel_routine]));
        assert_eq!(call(&routines, "agent:channel-routines:list", json!("c1")).await.unwrap(), json!([channel_routine]));
        let mut channel_run = run("u1");
        channel_run["channelId"] = json!("c1");
        channel_run["requestMessageId"] = json!(null);
        remote.answer(CHANNEL_ROUTINE_TEST, channel_run.clone());
        let reference = json!({ "channelId": "c1", "routineId": "r1" });
        assert_eq!(call(&routines, "agent:channel-routines:test", reference.clone()).await.unwrap(), channel_run);
        channel_run["status"] = json!("interrupted");
        remote.answer(CHANNEL_ROUTINE_RUNS, json!([channel_run]));
        assert!(call(&routines, "agent:channel-routines:runs", reference.clone()).await.is_err());
        call(&routines, "agent:channel-routines:delete", reference.clone()).await.unwrap();
        let calls = remote.calls();
        assert_eq!(calls[0], (CHANNEL_ROUTINES.to_owned(), Some("POST".to_owned()), Some(json!({ "channelId": "c1" }))));
        assert_eq!(calls[2].2, Some(json!({ "channelId": "c1", "routineId": "r1", "limit": 50 })));
        assert_eq!(calls[3], (CHANNEL_ROUTINE_DELETE.to_owned(), Some("POST".to_owned()), Some(reference)));
    }

    #[test]
    fn saved_channels_are_read_as_the_renderer_reads_them() {
        let channel = json!({
            "id": "c1", "name": "Team", "purpose": "old", "members": [{ "agentId": "a1" }], "leadAgentId": "gone",
            "browser": { "kind": "member", "agentId": "a9" }, "icon": { "name": "Bad!", "hue": 1 },
            "archived": false, "revision": 1, "createdAt": "c", "unreadCount": 0, "activeTasks": 0, "lastMessage": null,
        });
        let decoded = decode_channel_summaries(&json!([channel])).unwrap();
        assert_eq!(decoded[0]["title"], "");
        assert_eq!(decoded[0]["instructions"], "old");
        assert_eq!(decoded[0]["leadAgentId"], "a1");
        assert_eq!(decoded[0]["browser"], json!({ "kind": "none" }));
        assert!(decoded[0].get("icon").is_none());
        assert!(decode_channel_summaries(&json!([{ "id": "c1" }])).is_err());
    }
}
