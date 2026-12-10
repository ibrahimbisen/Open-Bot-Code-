//! The stored mailbox state (`StoredState` of `mailbox-store.ts`): its records stay JSON objects in the key order that
//! TypeScript gives them (`preserve_order`), so the stored rows (`message_json`, `delivery_json`), the results that
//! spread a record (`#publicDelivery`) and the start check (`JSON.stringify(state) !== JSON.stringify(stored)`, which
//! decides the `mailbox.normalized` write) are the same as in TypeScript.
//!
//! Also here: the readers of a stored state (`readStoredMailboxState`, `toCurrentMailboxState`, `normalizeStoredState`,
//! `isStoredState`), the record validators, and the small record readers that the store uses.
use crate::error::AgentError;
use crate::texts::text;
use serde_json::{Map, Value, json};

pub type Obj = Map<String, Value>;

// ---------- record readers ----------

/// `record[key]` when it is a string.
pub fn str_of<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

/// `record[key]` as a string, or "" (a required string field of a validated record).
pub fn s<'a>(record: &'a Value, key: &str) -> &'a str {
    str_of(record, key).unwrap_or("")
}

/// JavaScript truthiness of `record[key]`.
pub fn truthy(record: &Value, key: &str) -> bool {
    js_truthy(record.get(key))
}

pub fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

/// `record[key]` when it is a non-empty string (a truthy string field).
pub fn truthy_str<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    str_of(record, key).filter(|text| !text.is_empty())
}

/// `record[key] !== undefined`.
pub fn has(record: &Value, key: &str) -> bool {
    record.get(key).is_some()
}

pub fn obj_mut(record: &mut Value) -> &mut Obj {
    if !record.is_object() {
        *record = Value::Object(Obj::new());
    }
    record.as_object_mut().expect("object")
}

/// `record[key] = value` (a new key goes last, an old key keeps its place).
pub fn set(record: &mut Value, key: &str, value: Value) {
    obj_mut(record).insert(key.to_string(), value);
}

/// `delete record[key]` (the other keys keep their order).
pub fn delete(record: &mut Value, key: &str) {
    obj_mut(record).shift_remove(key);
}

/// `Object.assign(record, patch)`.
pub fn assign(record: &mut Value, patch: &Obj) {
    let target = obj_mut(record);
    for (key, value) in patch {
        target.insert(key.clone(), value.clone());
    }
}

/// The strings of `record[key]` (an array of strings), or empty.
pub fn strings_of(record: &Value, key: &str) -> Vec<String> {
    record
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

// messages

pub fn sender_kind(message: &Value) -> &str {
    message.get("sender").map_or("", |sender| s(sender, "kind"))
}

/// The agent id of an agent sender.
pub fn sender_agent(message: &Value) -> Option<&str> {
    let sender = message.get("sender")?;
    (s(sender, "kind") == "agent").then(|| s(sender, "agentId"))
}

/// `message.replyToMessageId` (null: None).
pub fn reply_to(message: &Value) -> Option<&str> {
    str_of(message, "replyToMessageId")
}

/// `message.expectsReply === false`.
pub fn no_reply(message: &Value) -> bool {
    message.get("expectsReply") == Some(&Value::Bool(false))
}

/// `isAnswer(message)`: an agent message that replies and expects no reply.
pub fn is_answer(message: &Value) -> bool {
    sender_kind(message) == "agent" && message.get("replyToMessageId").is_some_and(|v| !v.is_null()) && no_reply(message)
}

/// `heldTaskId(message)`: `message.taskId ?? message.senderTaskId`.
pub fn held_task_id(message: &Value) -> Option<&str> {
    match message.get("taskId") {
        Some(Value::Null) | None => str_of(message, "senderTaskId"),
        Some(value) => value.as_str(),
    }
}

/// `isChatMessageFromPerson(message)`.
pub fn is_chat_message_from_person(message: &Value) -> bool {
    sender_kind(message) == "user"
        && message.get("welcome") != Some(&Value::Bool(true))
        && !has(message, "channelId")
        && !has(message, "messaging")
        && !has(message, "messagingReturn")
}

/// `messageFiles(message)`: the attachments and the voice recording.
pub fn message_files(message: &Value) -> Vec<&Value> {
    let mut files: Vec<&Value> = message.get("attachments").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    if let Some(voice) = message.get("voiceRecording").filter(|v| js_truthy(Some(v))) {
        files.push(voice);
    }
    files
}

pub fn attachments_of(message: &Value) -> &[Value] {
    message.get("attachments").and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

// deliveries

pub fn status(delivery: &Value) -> &str {
    s(delivery, "status")
}

/// `delivery.turnId` (null: None).
pub fn turn_id(delivery: &Value) -> Option<&str> {
    str_of(delivery, "turnId")
}

pub fn queue_order(delivery: &Value) -> f64 {
    delivery.get("queueOrder").and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// `isActiveDelivery(delivery)`.
pub fn is_active(delivery: &Value) -> bool {
    matches!(status(delivery), "queued" | "starting" | "running")
}

/// `waitsForPlanContinuation(delivery)`.
pub fn waits_for_plan(delivery: &Value) -> bool {
    status(delivery) == "queued"
        && delivery.get("planContinuation").and_then(|plan| plan.get("queued")) == Some(&Value::Bool(true))
}

/// `delivery.resumeAfterUsageLimit?.previousTurnIds ?? []`.
pub fn previous_turn_ids(delivery: &Value) -> Vec<String> {
    delivery.get("resumeAfterUsageLimit").map(|resume| strings_of(resume, "previousTurnIds")).unwrap_or_default()
}

/// `delivery.planContinuation?.turnIds ?? []`.
pub fn plan_turn_ids(delivery: &Value) -> Vec<String> {
    delivery.get("planContinuation").map(|plan| strings_of(plan, "turnIds")).unwrap_or_default()
}

/// `compareQueueOrder(left, right)`.
pub fn compare_queue_order(left: &Value, right: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let difference = queue_order(left) - queue_order(right);
    if difference != 0.0 && !difference.is_nan() {
        return if difference < 0.0 { Ordering::Less } else { Ordering::Greater };
    }
    locale_compare(s(left, "createdAt"), s(right, "createdAt")).then_with(|| locale_compare(s(left, "id"), s(right, "id")))
}

/// `String.prototype.localeCompare` (the ICU root collation of V8).
pub fn locale_compare(left: &str, right: &str) -> std::cmp::Ordering {
    crate::mailbox::collate::locale_compare(left, right)
}

// reactions

/// `reactionActorsEqual(left, right)`.
pub fn actors_equal(left: &Value, right: &Value) -> bool {
    let kind = s(left, "kind");
    kind == s(right, "kind") && (kind == "user" || (s(right, "kind") == "agent" && s(left, "agentId") == s(right, "agentId")))
}

/// `mailboxReactionRowKey(agentId, messageId, actor)`: `JSON.stringify([agentId, messageId, kind, agentId or ""])`.
pub fn reaction_row_key(agent_id: &str, message_id: &str, actor: &Value) -> String {
    let kind = s(actor, "kind");
    let actor_agent = if kind == "agent" { s(actor, "agentId") } else { "" };
    serde_json::to_string(&[agent_id, message_id, kind, actor_agent]).unwrap_or_default()
}

// ---------- JSON text in JavaScript's key order ----------

/// True for a key that JavaScript orders first (an array index: a canonical decimal below 2^32 - 1).
fn is_array_index(key: &str) -> bool {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) || (key.len() > 1 && key.starts_with('0')) {
        return false;
    }
    key.parse::<u64>().is_ok_and(|n| n < 4_294_967_295)
}

/// The keys of an object in JavaScript's order (`Object.keys`): array indexes ascending, then the others in insertion
/// order.
pub fn js_keys(object: &Obj) -> Vec<&String> {
    let mut indexes: Vec<&String> = object.keys().filter(|key| is_array_index(key)).collect();
    indexes.sort_by_key(|key| key.parse::<u64>().unwrap_or(0));
    indexes.extend(object.keys().filter(|key| !is_array_index(key)));
    indexes
}

/// A value whose objects have JavaScript's key order (what `JSON.parse` of its text gives).
pub fn js_ordered(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut out = Obj::new();
            for key in js_keys(object) {
                out.insert(key.clone(), js_ordered(&object[key.as_str()]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(js_ordered).collect()),
        other => other.clone(),
    }
}

/// `JSON.stringify(value)` of a value that JavaScript holds.
pub fn js_json_text(value: &Value) -> String {
    js_ordered(value).to_string()
}

// ---------- the state ----------

/// `StoredState` (version 3).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredState {
    pub messages: Vec<Value>,
    pub deliveries: Vec<Value>,
    pub drafts: Vec<Value>,
    pub generated_attachments: Vec<Value>,
    pub paused_agent_ids: Vec<String>,
    /// Idempotency key -> message id (strings), in insertion order; [`js_keys`] gives JavaScript's order.
    pub idempotency: Obj,
    pub reactions: Vec<Value>,
}

impl StoredState {
    /// The state as JSON (`this.#state`), moved out of `self`; [`StoredState::restore`] moves it back.
    pub fn take_value(&mut self) -> Value {
        let mut object = Obj::new();
        object.insert("version".into(), json!(3));
        object.insert("messages".into(), Value::Array(std::mem::take(&mut self.messages)));
        object.insert("deliveries".into(), Value::Array(std::mem::take(&mut self.deliveries)));
        object.insert("drafts".into(), Value::Array(std::mem::take(&mut self.drafts)));
        object.insert("generatedAttachments".into(), Value::Array(std::mem::take(&mut self.generated_attachments)));
        object.insert(
            "pausedAgentIds".into(),
            Value::Array(std::mem::take(&mut self.paused_agent_ids).into_iter().map(Value::String).collect()),
        );
        object.insert("idempotency".into(), Value::Object(std::mem::take(&mut self.idempotency)));
        object.insert("reactions".into(), Value::Array(std::mem::take(&mut self.reactions)));
        Value::Object(object)
    }

    /// Moves a value of [`StoredState::take_value`] back.
    pub fn restore(&mut self, value: Value) {
        let Value::Object(mut object) = value else { return };
        let mut list = |key: &str| match object.remove(key) {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        };
        self.messages = list("messages");
        self.deliveries = list("deliveries");
        self.drafts = list("drafts");
        self.generated_attachments = list("generatedAttachments");
        self.paused_agent_ids = list("pausedAgentIds").into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        self.reactions = list("reactions");
        self.idempotency = match object.remove("idempotency") {
            Some(Value::Object(entries)) => entries,
            _ => Obj::new(),
        };
    }

    /// A copy as JSON (`structuredClone(this.#state)` for a comparison).
    pub fn to_value(&self) -> Value {
        let mut copy = self.clone();
        copy.take_value()
    }

    /// The idempotency entries in JavaScript's order (`Object.entries(this.#state.idempotency)`).
    pub fn idempotency_entries(&self) -> Vec<(&str, &str)> {
        js_keys(&self.idempotency)
            .into_iter()
            .map(|key| (key.as_str(), self.idempotency.get(key.as_str()).and_then(Value::as_str).unwrap_or("")))
            .collect()
    }

    pub fn idempotency_get(&self, key: &str) -> Option<&str> {
        self.idempotency.get(key).and_then(Value::as_str)
    }
}

// ---------- validators ----------

fn record(value: &Value) -> Option<&Obj> {
    value.as_object()
}

fn is_str(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_string)
}

fn opt_str(value: Option<&Value>) -> bool {
    value.is_none() || is_str(value)
}

fn str_list(value: Option<&Value>) -> bool {
    value.and_then(Value::as_array).is_some_and(|items| items.iter().all(Value::is_string))
}

fn is_version(value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64).is_some_and(|v| v == 1.0 || v == 2.0 || v == 3.0)
}

/// `isStoredAttachment`.
pub fn is_stored_attachment(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_str(map.get("id"))
        && is_str(map.get("name"))
        && map.get("size").is_some_and(Value::is_number)
        && matches!(map.get("kind").and_then(Value::as_str), Some("image" | "file"))
        && is_str(map.get("mimeType"))
        && matches!(map.get("previewKind").and_then(Value::as_str), Some("image" | "pdf" | "text" | "none"))
        && opt_str(map.get("previewUrl"))
        && is_str(map.get("path"))
        && is_str(map.get("sha256"))
        && opt_str(map.get("deletedAt"))
}

/// `isStoredGeneratedAttachment`.
pub fn is_stored_generated_attachment(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_stored_attachment(value)
        && opt_str(map.get("ownerAgentId"))
        && (map.get("ownerThreadId").is_none_or(|v| v.is_null() || v.is_string()))
}

/// `isStoredDraft`.
pub fn is_stored_draft(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_str(map.get("createdAt"))
        && opt_str(map.get("ownerEditId"))
        && map.get("preserveOnRestart").is_none_or(Value::is_boolean)
        && is_stored_attachment(value)
}

/// `isMessagingOrigin`.
pub fn is_messaging_origin(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_str(map.get("linkId"))
        && is_str(map.get("authorId"))
        && is_str(map.get("authorName"))
        && is_str(map.get("platformMessageId"))
        && map.get("replyTo").is_none_or(|reply| {
            record(reply).is_some_and(|reply| {
                is_str(reply.get("authorName")) && is_str(reply.get("text")) && is_str(reply.get("sentAt"))
            })
        })
}

/// `isConversationMessageSender`: `{ id: identifier, name: at most 120 units }`.
pub fn is_conversation_message_sender(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    let id_ok = map.get("id").and_then(Value::as_str).is_some_and(|id| {
        let length = id.encode_utf16().count();
        length > 0 && length <= 128
    });
    id_ok && map.get("name").and_then(Value::as_str).is_some_and(|name| name.encode_utf16().count() <= 120)
}

/// `isStoredMessage`.
pub fn is_stored_message(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    let sender_ok = map.get("sender").and_then(Value::as_object).is_some_and(|sender| match sender.get("kind").and_then(Value::as_str) {
        Some("user") => true,
        Some("agent") => is_str(sender.get("agentId")),
        Some("routine") => {
            is_str(sender.get("routineId"))
                && is_str(sender.get("runId"))
                && is_str(sender.get("routineName"))
                && is_str(sender.get("scheduledFor"))
        }
        _ => false,
    });
    opt_str(map.get("channelId"))
        && map.get("messaging").is_none_or(is_messaging_origin)
        && map.get("messagingReturn").is_none_or(is_messaging_origin)
        && opt_str(map.get("taskId"))
        && opt_str(map.get("senderTaskId"))
        && (map.get("heldRequestIds").is_none() || str_list(map.get("heldRequestIds")))
        && is_str(map.get("id"))
        && sender_ok
        && map.get("senderMember").is_none_or(is_conversation_message_sender)
        && (map.get("requesterIds").is_none() || str_list(map.get("requesterIds")))
        && is_str(map.get("text"))
        && map.get("attachments").and_then(Value::as_array).is_some_and(|items| items.iter().all(is_stored_attachment))
        && map.get("voiceRecording").is_none_or(is_stored_attachment)
        && map.get("replyToMessageId").is_some_and(|v| v.is_string() || v.is_null())
        && map.get("expectsReply").is_none_or(|v| *v == Value::Bool(false))
        && map.get("welcome").is_none_or(|v| *v == Value::Bool(true))
        && map.get("agentSetup").is_none_or(|v| *v == Value::Bool(true))
        && is_str(map.get("createdAt"))
}

fn is_finished_edit_outcomes(value: &Value) -> bool {
    record(value).is_some_and(|map| {
        map.values().all(|item| {
            record(item).is_some_and(|item| {
                matches!(item.get("action").and_then(Value::as_str), Some("save" | "cancel")) && opt_str(item.get("saveHash"))
            })
        })
    })
}

/// `Number.isFinite(Date.parse(text))` for the ISO texts that the store writes.
fn parses_as_date(text: &str) -> bool {
    codebot_runtime::turn_lifecycle::util::date_parse(text).is_some()
}

/// `isStoredDelivery`.
pub fn is_stored_delivery(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_str(map.get("id"))
        && is_str(map.get("messageId"))
        && is_str(map.get("recipientAgentId"))
        && opt_str(map.get("editId"))
        && map.get("finishedEditOutcomes").is_none_or(is_finished_edit_outcomes)
        && map.get("queueOrder").is_none_or(|v| v.as_f64().is_some_and(f64::is_finite))
        && matches!(
            map.get("status").and_then(Value::as_str),
            Some("queued" | "starting" | "running" | "completed" | "failed" | "interrupted" | "cancelled")
        )
        && map.get("turnId").is_some_and(|v| v.is_string() || v.is_null())
        && map.get("error").is_some_and(|v| v.is_string() || v.is_null())
        && is_str(map.get("createdAt"))
        && map.get("steeredAt").is_none_or(|v| v.as_str().is_some_and(parses_as_date))
        && map
            .get("steerFallback")
            .is_none_or(|v| matches!(v.as_str(), Some("provider-unsupported" | "steer-failed")))
        && map.get("resumeAfterUsageLimit").is_none_or(|resume| {
            record(resume).is_some_and(|resume| {
                is_str(resume.get("turnId")) && is_str(resume.get("workSteps")) && str_list(resume.get("previousTurnIds"))
            })
        })
        && map.get("planContinuation").is_none_or(|plan| {
            record(plan).is_some_and(|plan| {
                str_list(plan.get("turnIds")) && plan.get("queued").is_none_or(|v| *v == Value::Bool(true))
            })
        })
}

fn is_reaction_actor(value: &Value) -> bool {
    record(value).is_some_and(|actor| match actor.get("kind").and_then(Value::as_str) {
        Some("user") => true,
        Some("agent") => actor.get("agentId").and_then(Value::as_str).is_some_and(|id| !id.is_empty()),
        _ => false,
    })
}

/// `isStoredReaction`.
pub fn is_stored_reaction(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    is_str(map.get("agentId"))
        && is_str(map.get("messageId"))
        && codebot_db::validators::is_message_reaction(map.get("emoji"))
        && map.get("actor").is_none_or(is_reaction_actor)
        && is_str(map.get("updatedAt"))
}

/// `isStoredState` (the legacy `mailbox.json`).
pub fn is_stored_state(value: &Value) -> bool {
    let Some(map) = record(value) else { return false };
    let all = |key: &str, check: fn(&Value) -> bool| map.get(key).and_then(Value::as_array).is_some_and(|items| items.iter().all(check));
    is_version(map.get("version"))
        && all("messages", is_stored_message)
        && all("deliveries", is_stored_delivery)
        && all("drafts", is_stored_draft)
        && (map.get("generatedAttachments").is_none() || all("generatedAttachments", is_stored_generated_attachment))
        && str_list(map.get("pausedAgentIds"))
        && map.get("idempotency").and_then(Value::as_object).is_some_and(|entries| entries.values().all(Value::is_string))
        && all("reactions", is_stored_reaction)
}

// ---------- the current shape of an older state ----------

/// `withCurrentAgentKeys(value, renames)`: an old key becomes the new one in its place, unless the new one is there.
fn with_current_agent_keys(value: &Obj, renames: &[(&str, &str)]) -> Obj {
    let mut out = Obj::new();
    for key in js_keys(value) {
        let entry = &value[key.as_str()];
        match renames.iter().find(|(old, _)| old == key) {
            None => {
                out.insert(key.clone(), entry.clone());
            }
            Some((_, current)) => {
                if !value.contains_key(*current) {
                    out.insert((*current).to_string(), entry.clone());
                }
            }
        }
    }
    out
}

fn to_current_actor(value: Option<&Value>) -> Value {
    let Some(map) = value.and_then(Value::as_object) else { return Value::Null };
    let mut actor = with_current_agent_keys(map, &[("botId", "agentId")]);
    if actor.get("kind").and_then(Value::as_str) == Some("bot") {
        actor.insert("kind".into(), json!("agent"));
    }
    Value::Object(actor)
}

/// `routineNameInLimit(name)`: at most 80 UTF-16 units, without a cut surrogate pair.
pub fn routine_name_in_limit(name: &str) -> String {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.len() <= 80 {
        return name.to_string();
    }
    let mut cut = &units[..80];
    if let Some(last) = cut.last()
        && (0xd800..=0xdbff).contains(last)
    {
        cut = &cut[..79];
    }
    String::from_utf16_lossy(cut)
}

fn with_routine_name_in_limit(mut sender: Value) -> Value {
    if s(&sender, "kind") == "routine"
        && let Some(name) = str_of(&sender, "routineName").map(routine_name_in_limit)
    {
        set(&mut sender, "routineName", json!(name));
    }
    sender
}

/// `storedSender(sender)`.
pub fn stored_sender(sender: &Value) -> Value {
    if s(sender, "kind") == "routine" {
        let mut copy = sender.clone();
        let name = routine_name_in_limit(s(sender, "routineName"));
        set(&mut copy, "routineName", json!(name));
        copy
    } else {
        sender.clone()
    }
}

fn to_current_message(value: &Value) -> Value {
    let Some(map) = value.as_object() else { return Value::Null };
    let mut message = Obj::new();
    for key in js_keys(map) {
        if key != "senderMember" {
            message.insert(key.clone(), map[key.as_str()].clone());
        }
    }
    message.insert("sender".into(), with_routine_name_in_limit(to_current_actor(map.get("sender"))));
    if let Some(member) = map.get("senderMember").filter(|member| is_conversation_message_sender(member)) {
        message.insert("senderMember".into(), member.clone());
    }
    if message.get("replyToMessageId") == Some(&json!("")) {
        message.insert("replyToMessageId".into(), Value::Null);
    }
    Value::Object(message)
}

fn to_current_reaction(value: &Value) -> Value {
    let Some(map) = value.as_object() else { return Value::Null };
    let mut reaction = with_current_agent_keys(map, &[("botId", "agentId")]);
    if reaction.contains_key("actor") {
        let actor = to_current_actor(reaction.get("actor"));
        reaction.insert("actor".into(), actor);
    }
    Value::Object(reaction)
}

fn renamed(value: &Value, renames: &[(&str, &str)]) -> Value {
    value.as_object().map_or(Value::Null, |map| Value::Object(with_current_agent_keys(map, renames)))
}

/// `toCurrentMailboxState(value)`.
pub fn to_current_mailbox_state(value: &Value) -> Option<Obj> {
    let map = value.as_object()?;
    let mut state = with_current_agent_keys(map, &[("pausedBotIds", "pausedAgentIds")]);
    let mut map_list = |key: &str, convert: &dyn Fn(&Value) -> Value| {
        if let Some(Value::Array(items)) = state.get(key) {
            let converted: Vec<Value> = items.iter().map(convert).collect();
            state.insert(key.to_string(), Value::Array(converted));
        }
    };
    map_list("messages", &to_current_message);
    map_list("deliveries", &|v| renamed(v, &[("recipientBotId", "recipientAgentId")]));
    map_list("generatedAttachments", &|v| renamed(v, &[("ownerBotId", "ownerAgentId")]));
    map_list("reactions", &to_current_reaction);
    Some(state)
}

/// A stored row that this version cannot read (`SkippedMailboxRow`).
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedRow {
    pub kind: &'static str,
    pub id: Option<String>,
}

fn stored_row_id(row: &Value) -> Option<String> {
    let map = row.as_object()?;
    map.get("id").and_then(Value::as_str).or_else(|| map.get("messageId").and_then(Value::as_str)).map(str::to_string)
}

fn corrupt() -> AgentError {
    AgentError::new(text("error.backend.mailboxStateCorrupt"))
}

/// `readStoredMailboxState(stored)`: the readable rows, and the rows left out.
pub fn read_stored_mailbox_state(stored: &Value) -> Result<(StoredState, Vec<SkippedRow>), AgentError> {
    let value = to_current_mailbox_state(stored).unwrap_or_default();
    let list = |key: &str| value.get(key).and_then(Value::as_array);
    let generated_ok = value.get("generatedAttachments").is_none_or(Value::is_array);
    let (Some(messages), Some(deliveries), Some(drafts), Some(paused), Some(idempotency), Some(reactions)) = (
        list("messages"),
        list("deliveries"),
        list("drafts"),
        list("pausedAgentIds"),
        value.get("idempotency").and_then(Value::as_object),
        list("reactions"),
    ) else {
        return Err(corrupt());
    };
    if !is_version(value.get("version")) || !generated_ok {
        return Err(corrupt());
    }
    let mut skipped: Vec<SkippedRow> = Vec::new();
    fn keep(
        skipped: &mut Vec<SkippedRow>,
        kind: &'static str,
        rows: &[Value],
        readable: &dyn Fn(&Value) -> bool,
    ) -> Vec<Value> {
        rows.iter()
            .filter(|row| {
                if readable(row) {
                    return true;
                }
                skipped.push(SkippedRow { kind, id: stored_row_id(row) });
                false
            })
            .cloned()
            .collect()
    };
    let kept_messages = keep(&mut skipped, "message", messages, &is_stored_message);
    let skipped_messages: std::collections::HashSet<String> = skipped.iter().filter_map(|row| row.id.clone()).collect();
    let kept_deliveries = keep(&mut skipped, "delivery", deliveries, &|row| {
        is_stored_delivery(row) && !skipped_messages.contains(s(row, "messageId"))
    });
    let kept_drafts = keep(&mut skipped, "draft", drafts, &is_stored_draft);
    let generated: &[Value] = value.get("generatedAttachments").and_then(Value::as_array).map_or(&[], Vec::as_slice);
    let kept_generated = keep(&mut skipped, "generated-attachment", generated, &is_stored_generated_attachment);
    let kept_paused: Vec<String> =
        keep(&mut skipped, "paused-agent", paused, &Value::is_string).into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let mut kept_idempotency = Obj::new();
    for key in js_keys(idempotency) {
        let entry = &idempotency[key.as_str()];
        if entry.as_str().is_some_and(|id| !skipped_messages.contains(id)) {
            kept_idempotency.insert(key.clone(), entry.clone());
        } else {
            skipped.push(SkippedRow { kind: "idempotency", id: None });
        }
    }
    let kept_reactions = keep(&mut skipped, "reaction", reactions, &is_stored_reaction);
    Ok((
        StoredState {
            messages: kept_messages,
            deliveries: kept_deliveries,
            drafts: kept_drafts,
            generated_attachments: kept_generated,
            paused_agent_ids: kept_paused,
            idempotency: kept_idempotency,
            reactions: kept_reactions,
        },
        skipped,
    ))
}

/// `normalizeStoredState(state)`: each delivery gets a finite `queueOrder`, each reaction an actor.
pub fn normalize_stored_state(mut state: StoredState) -> StoredState {
    let mut next_order: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for delivery in &mut state.deliveries {
        let recipient = s(delivery, "recipientAgentId").to_string();
        let fallback = next_order.get(&recipient).copied().unwrap_or(0.0);
        let stored = delivery.get("queueOrder").and_then(Value::as_f64).filter(|n| n.is_finite());
        let order = stored.unwrap_or(fallback);
        next_order.insert(recipient, fallback.max(order + 1.0));
        if stored.is_none() {
            set(delivery, "queueOrder", crate::files::json_number(order));
        }
    }
    for reaction in &mut state.reactions {
        if reaction.get("actor").is_none_or(Value::is_null) {
            set(reaction, "actor", json!({ "kind": "user" }));
        }
    }
    state
}

/// `toCurrentMailboxState` + `isStoredState` of the legacy file (`#readStateEffect`): the whole state or the error.
pub fn read_legacy_state(value: &Value) -> Result<StoredState, AgentError> {
    let Some(current) = to_current_mailbox_state(value) else { return Err(corrupt()) };
    let current = Value::Object(current);
    if !is_stored_state(&current) {
        return Err(corrupt());
    }
    let (state, _) = read_stored_mailbox_state(&current)?;
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_keys_become_current_ones_in_place() {
        let stored = json!({
            "version": 2,
            "messages": [{ "id": "m", "senderMember": { "id": "u", "name": "U" }, "sender": { "kind": "bot", "botId": "a" }, "text": "", "attachments": [], "replyToMessageId": "", "createdAt": "t" }],
            "deliveries": [{ "recipientBotId": "a", "id": "d" }],
            "drafts": [],
            "pausedBotIds": ["x"],
            "idempotency": { "k": "m", "2": "m" },
            "reactions": [{ "botId": "a", "messageId": "m" }]
        });
        let current = Value::Object(to_current_mailbox_state(&stored).unwrap());
        assert_eq!(
            js_json_text(&current),
            r#"{"version":2,"messages":[{"id":"m","sender":{"kind":"agent","agentId":"a"},"text":"","attachments":[],"replyToMessageId":null,"createdAt":"t","senderMember":{"id":"u","name":"U"}}],"deliveries":[{"recipientAgentId":"a","id":"d"}],"drafts":[],"pausedAgentIds":["x"],"idempotency":{"2":"m","k":"m"},"reactions":[{"agentId":"a","messageId":"m"}]}"#
        );
    }

    #[test]
    fn normalize_gives_orders_and_actors() {
        let state = StoredState {
            deliveries: vec![
                json!({ "id": "1", "recipientAgentId": "a", "queueOrder": 4 }),
                json!({ "id": "2", "recipientAgentId": "a" }),
                json!({ "id": "3", "recipientAgentId": "b" }),
            ],
            reactions: vec![json!({ "agentId": "a" })],
            ..StoredState::default()
        };
        let normalized = normalize_stored_state(state);
        assert_eq!(normalized.deliveries[1]["queueOrder"], json!(5));
        assert_eq!(normalized.deliveries[2]["queueOrder"], json!(0));
        assert_eq!(normalized.reactions[0]["actor"], json!({ "kind": "user" }));
        assert_eq!(routine_name_in_limit(&"x".repeat(85)).len(), 80);
    }
}
