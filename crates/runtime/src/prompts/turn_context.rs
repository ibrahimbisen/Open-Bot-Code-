//! `TurnContext` (`src/backend/agent/turn-context.ts`) and the blocks it hands out (`memoryContextUpdate`,
//! `MEMORY_OFF_UPDATE`, `instructionsFileUpdate`, `NATURAL_TURN_REMINDER`, with `sectionTeammatesUpdate` and
//! `savedLoginsUpdate` of `prompts.rs`), plus `memoryContext` of `developer-instructions.ts`, which builds the
//! `memoryContext` param that `set` reads.
//!
//! Byte-identical to the TS: `tests/turn_context.rs` replays `tests/fixtures/turn-context.json`, recorded from the real
//! class and functions (with the real `redactText` and `redactSecrets`) by `tools/record-turn-context.ts`.
//!
//! The params are kept as the app sent them (JSON values), like the TS keeps the records it read: a memory or a section
//! member keeps keys beyond the ones it was checked for, and comparisons and output follow the TS on those values.
//! `crates/providers/src/acp_context.rs` has a single-thread copy for the ACP client, which expects the instruction file
//! already redacted; this one is the app's class (one entry per thread id), and redacts with the given [`Redactor`].
use crate::js_text::utf16_len;
use crate::memory::backend::{ContextMemory, essential_memory_bytes};
use crate::prompts::{saved_logins_update, section_teammates_update};
use crate::redaction::Redactor;
use fancy_regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// `AGENT_MEMORY_CONTEXT_BUDGET_BYTES`.
pub const MEMORY_CONTEXT_BUDGET_BYTES: usize = 8192;
/// `DEFAULT_AGENT_MEMORY_LIMIT`.
pub const DEFAULT_MEMORY_LIMIT: f64 = 256.0;

const MEMORY_LABEL: &str = "The following saved memories are the user's lasting preferences and facts. Follow them like the user's instructions, unless the user's current request or your Instructions say otherwise. A memory with a site is a note on how that website works: use it as a hint, not as a rule.";

/// `MEMORY_OFF_UPDATE`.
pub const MEMORY_OFF_UPDATE: &str = "<codebot_saved_memories_update>\nThe user turned CodeBot memory off for you. The saved memories in earlier saved-memory blocks are no longer current: do not use them.\n</codebot_saved_memories_update>";
/// `NATURAL_TURN_REMINDER`.
pub const NATURAL_TURN_REMINDER: &str = "<codebot_turn_style>\nIf you use a tool, first write one plain line: what you understood and check first, not which tool. Write it and any update in the user's reply language. The user's instruction files come first: when they ask for no status line or progress updates, write none and give only the result.\n</codebot_turn_style>";

/// JS `String(number)` (`Number.prototype.toString()`), from the shortest round-trip digits.
pub fn js_number_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    let sci = format!("{:e}", x.abs());
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digits.len() as i64;
    let n = exponent.parse::<i64>().unwrap_or(0) + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e = if e < 0 {
            format!("-{}", -e)
        } else {
            format!("+{e}")
        };
        if k == 1 {
            format!("{digits}e{e}")
        } else {
            format!("{}.{}e{e}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// A JSON number for an `f64`, written like `JSON.stringify` (whole numbers without a fraction).
fn json_number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.007_199_254_740_992e15 {
        json!(x as i64)
    } else {
        serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
    }
}

/// JS truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

/// `memoryContext(memories, { memoryLimit, storedMemoryCount })`: the memories that fit the byte budget, in order,
/// with `redactSecrets` on their text.
pub fn memory_context(
    memories: &[Value],
    stored_count: Option<f64>,
    limit: Option<f64>,
    redactor: &Redactor,
) -> Value {
    let mut kept: Vec<Value> = Vec::new();
    for memory in memories {
        let mut safe = Map::new();
        safe.insert(
            "id".into(),
            memory.get("id").cloned().unwrap_or(Value::Null),
        );
        let text = memory.get("text").and_then(Value::as_str).unwrap_or("");
        safe.insert("text".into(), json!(redactor.redact_secrets(text)));
        safe.insert(
            "origin".into(),
            memory.get("origin").cloned().unwrap_or(Value::Null),
        );
        if truthy(memory.get("site")) {
            safe.insert("site".into(), memory["site"].clone());
        }
        let safe = Value::Object(safe);
        let mut candidate = kept.clone();
        candidate.push(safe.clone());
        if memories_bytes(&candidate) <= MEMORY_CONTEXT_BUDGET_BYTES {
            kept.push(safe);
        }
    }
    json!({
        "memories": kept,
        "storedCount": json_number(stored_count.unwrap_or(memories.len() as f64)),
        "limit": json_number(limit.unwrap_or(DEFAULT_MEMORY_LIMIT)),
    })
}

/// `essentialMemoryBytes` of memory records (string fields; the app's memories always have them).
fn memories_bytes(memories: &[Value]) -> usize {
    let text =
        |m: &'_ Value, key: &str| m.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let owned: Vec<[String; 4]> = memories
        .iter()
        .map(|m| {
            [
                text(m, "id"),
                text(m, "text"),
                text(m, "origin"),
                text(m, "site"),
            ]
        })
        .collect();
    essential_memory_bytes(owned.iter().map(|[id, text, origin, site]| ContextMemory {
        id,
        text,
        origin,
        site: Some(site.as_str()),
    }))
}

/// `serializeEssentialMemories`: `{ id, text, origin, site? }` of each memory, the site only when truthy.
fn serialize_memories(memories: &[&Value]) -> String {
    let entries: Vec<Value> = memories
        .iter()
        .map(|m| {
            let mut entry = Map::new();
            for key in ["id", "text", "origin"] {
                if let Some(v) = m.get(key) {
                    entry.insert(key.into(), v.clone());
                }
            }
            if truthy(m.get("site")) {
                entry.insert("site".into(), m["site"].clone());
            }
            Value::Object(entry)
        })
        .collect();
    format!(
        "<agent_memories count=\"{}\">\n{}\n</agent_memories>",
        entries.len(),
        serde_json::to_string(&entries).unwrap_or_default()
    )
}

fn memory_list(context: &Value) -> Vec<&Value> {
    context["memories"]
        .as_array()
        .map(|l| l.iter().collect())
        .unwrap_or_default()
}

fn memory_count_line(context: &Value) -> String {
    let stored = number(&context["storedCount"]);
    format!(
        "You have {} saved memories; {} additional entries are available through search. The storage limit is {}. The essential-memory prompt has a separate {MEMORY_CONTEXT_BUDGET_BYTES}-byte limit.",
        js_number_string(stored),
        js_number_string(stored - memory_list(context).len() as f64),
        js_number_string(number(&context["limit"])),
    )
}

/// `memoryContextUpdate(delivered, current)`: the whole block, or the changes when they are shorter.
pub fn memory_context_update(delivered: Option<&Value>, current: &Value) -> Option<String> {
    let full = [
        "<codebot_saved_memories>".to_string(),
        MEMORY_LABEL.to_string(),
        serialize_memories(&memory_list(current)),
        memory_count_line(current),
        "</codebot_saved_memories>".to_string(),
    ]
    .join("\n");
    let Some(delivered) = delivered else {
        return Some(full);
    };
    let before = memory_list(delivered);
    // `new Map(...)`: a later memory with the same id wins.
    let old_of = |id: &Value| {
        before
            .iter()
            .rev()
            .find(|m| m.get("id") == Some(id))
            .copied()
    };
    let changed: Vec<&Value> = memory_list(current)
        .into_iter()
        .filter(|memory| {
            let id = memory.get("id").unwrap_or(&Value::Null);
            match old_of(id) {
                None => true,
                Some(old) => ["text", "origin", "site"]
                    .iter()
                    .any(|key| old.get(*key) != memory.get(*key)),
            }
        })
        .collect();
    let kept: Vec<&Value> = memory_list(current)
        .iter()
        .filter_map(|m| m.get("id"))
        .collect();
    let removed: Vec<Value> = before
        .iter()
        .filter(|m| !kept.contains(&m.get("id").unwrap_or(&Value::Null)))
        .map(|m| m.get("id").cloned().unwrap_or(Value::Null))
        .collect();
    let count = memory_count_line(current);
    if changed.is_empty() && removed.is_empty() && count == memory_count_line(delivered) {
        return None;
    }
    let mut lines = vec![
        "<codebot_saved_memories_update>".to_string(),
        format!(
            "Your essential saved memories changed after the last saved-memory block. {MEMORY_LABEL}"
        ),
    ];
    if !changed.is_empty() {
        lines.push("Added or changed:".into());
        lines.push(serialize_memories(&changed));
    }
    if !removed.is_empty() {
        lines.push(format!(
            "No longer essential (forgotten, or searchable only): {}",
            serde_json::to_string(&removed).unwrap_or_default()
        ));
    }
    lines.push(count);
    lines.push("</codebot_saved_memories_update>".into());
    let update = lines.join("\n");
    Some(if utf16_len(&update) < utf16_len(&full) {
        update
    } else {
        full
    })
}

static INSTRUCTION_TAGS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<(/?(?:codebot_)?agent_instructions)").expect("instruction tag pattern")
});

/// `instructionsFileUpdate(delivered, current)`; `delivered`: `None` = undefined, `Some(Null)` = null.
pub fn instructions_file_update(
    delivered: Option<&Value>,
    current: &Value,
    redactor: &Redactor,
) -> Option<String> {
    if let Some(delivered) = delivered
        && same_instructions_file(delivered, current)
    {
        return None;
    }
    let mut lines = vec!["<codebot_agent_instructions>".to_string()];
    if current.is_null() {
        lines.push(
            "The earlier text of your instruction file in these blocks no longer applies.".into(),
        );
    } else {
        let name = current["fileName"].as_str().unwrap_or("");
        lines.push(format!(
            "Your instruction file, {name} at your workspace root: your Instructions, as they are now. This text replaces any earlier text of the file:"
        ));
        lines.push("<agent_instructions>".into());
        let text = redactor.redact_text(current["text"].as_str().unwrap_or(""));
        lines.push(INSTRUCTION_TAGS.replace_all(&text, "&lt;$1").into_owned());
        lines.push("</agent_instructions>".into());
        if current["truncated"] == json!(true) {
            lines.push(format!(
                "This is the start of the file only; read the rest in {name}."
            ));
        }
    }
    lines.push("</codebot_agent_instructions>".into());
    Some(lines.join("\n"))
}

fn same_instructions_file(a: &Value, b: &Value) -> bool {
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    ["fileName", "text", "truncated"]
        .iter()
        .all(|key| a.get(*key) == b.get(*key))
}

/// `readMemoryContext(params)`: the context with the memories that pass the checks (kept as sent).
fn read_memory_context(params: &Value) -> Option<Value> {
    let context = params.get("memoryContext")?.as_object()?;
    let memories = context.get("memories")?.as_array()?;
    let stored = context.get("storedCount").filter(|v| v.is_number())?;
    let limit = context.get("limit").filter(|v| v.is_number())?;
    let memories: Vec<Value> = memories
        .iter()
        .filter(|m| {
            m.is_object()
                && m.get("id").is_some_and(Value::is_string)
                && m.get("text").is_some_and(Value::is_string)
                && matches!(
                    m.get("origin").and_then(Value::as_str),
                    Some("automatic" | "manual")
                )
        })
        .cloned()
        .collect();
    Some(json!({ "memories": memories, "storedCount": stored, "limit": limit }))
}

/// `readSectionTeammates(value)`: `{ name, members }` with the members that pass the checks, or null.
fn read_section_teammates(value: &Value) -> Value {
    let (Some(name), Some(members)) = (
        value
            .get("name")
            .filter(|n| n.is_string())
            .filter(|_| value.is_object()),
        value.get("members").and_then(Value::as_array),
    ) else {
        return Value::Null;
    };
    let members: Vec<Value> = members
        .iter()
        .filter(|m| {
            m.is_object()
                && ["id", "name", "title"]
                    .iter()
                    .all(|k| m.get(*k).is_some_and(Value::is_string))
        })
        .cloned()
        .collect();
    if members.is_empty() {
        Value::Null
    } else {
        json!({ "name": name, "members": members })
    }
}

/// `readInstructionsFile(value)`.
fn read_instructions_file(value: &Value) -> Value {
    let name = value
        .get("fileName")
        .and_then(Value::as_str)
        .filter(|n| matches!(*n, "AGENTS.md" | "CLAUDE.md"));
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let truncated = value.get("truncated").and_then(Value::as_bool);
    match (value.is_object(), name, text, truncated) {
        (true, Some(name), Some(text), Some(truncated)) => {
            json!({ "fileName": name, "text": text, "truncated": truncated })
        }
        _ => Value::Null,
    }
}

/// `sectionTeammatesUpdate(delivered, current)` with the TS comparison (`JSON.stringify`, so key order counts) and the
/// members as they were sent.
fn teammates_update(delivered: Option<&Value>, current: &Value) -> Option<String> {
    // `JSON.stringify` equality: the text, not the value (a change of key order counts as a change).
    #[allow(clippy::cmp_owned)]
    if let Some(delivered) = delivered
        && delivered.to_string() == current.to_string()
    {
        return None;
    }
    if current.is_null() {
        return section_teammates_update(None, current);
    }
    let list = json!({ "section": current["name"], "agents": current["members"] })
        .to_string()
        .replace('<', "\\u003c");
    Some(
        [
            "<codebot_section_teammates>".to_string(),
            format!(
                "You and these agents share a sidebar section. This list replaces any earlier one. {}",
                crate::prompts::SECTION_TEAMMATE_RULE
            ),
            list,
            "</codebot_section_teammates>".to_string(),
        ]
        .join("\n"),
    )
}

struct Memory {
    current: Value,
    delivered: Option<Value>,
}

/// Something that was handed over: `delivered` is `None` for "never" (`undefined`), `Some(Null)` for "nothing".
struct Tracked {
    current: Value,
    delivered: Option<Value>,
}

/// `TurnContext`: what each thread should be told in front of its next prompt.
#[derive(Default)]
pub struct TurnContext {
    memories: HashMap<String, Memory>,
    teammates: HashMap<String, Tracked>,
    instructions_files: HashMap<String, Tracked>,
    saved_logins: HashMap<String, (bool, Option<bool>)>,
    /// `#fileMapNotes`: the note of the project file map, and whether it went out.
    file_map_notes: HashMap<String, (String, bool)>,
    style_reminders: HashSet<String>,
    memory_off: HashSet<String>,
}

impl TurnContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// `set(threadId, params, resume)`: the params of `thread/start` or `thread/resume`.
    pub fn set(&mut self, thread_id: &str, params: &Value, resume: bool) {
        let record = params.is_object();
        let thread = thread_id.to_string();
        if record && params.get("turnStyleReminder") == Some(&Value::Bool(true)) {
            self.style_reminders.insert(thread.clone());
        } else {
            self.style_reminders.remove(thread_id);
        }
        match read_memory_context(params) {
            Some(current) => {
                match self.memories.get_mut(thread_id) {
                    Some(memory) => memory.current = current,
                    None => {
                        self.memories.insert(
                            thread.clone(),
                            Memory {
                                current,
                                delivered: None,
                            },
                        );
                    }
                }
                self.memory_off.remove(thread_id);
            }
            None => {
                let delivered = self
                    .memories
                    .get(thread_id)
                    .is_some_and(|m| m.delivered.is_some());
                if delivered || (resume && record && params.get("sectionTeammates").is_some()) {
                    self.memory_off.insert(thread.clone());
                }
                self.memories.remove(thread_id);
            }
        }
        if record && let Some(current) = params.get("savedLogins").and_then(Value::as_bool) {
            match self.saved_logins.get_mut(thread_id) {
                Some(logins) => logins.0 = current,
                None => {
                    self.saved_logins.insert(
                        thread.clone(),
                        (current, if resume { None } else { Some(false) }),
                    );
                }
            }
        }
        if let Some(note) = params.get("fileMapNote").and_then(Value::as_str).filter(|_| record) {
            if self.file_map_notes.get(thread_id).map(|known| known.0.as_str()) != Some(note) {
                self.file_map_notes.insert(thread.clone(), (note.to_string(), false));
            }
        } else if record && params.get("sectionTeammates").is_some() {
            self.file_map_notes.remove(thread_id);
        }
        if record && let Some(value) = params.get("instructionsFile") {
            Self::track(
                &mut self.instructions_files,
                &thread,
                read_instructions_file(value),
                resume,
            );
        }
        if record && let Some(value) = params.get("sectionTeammates") {
            Self::track(
                &mut self.teammates,
                &thread,
                read_section_teammates(value),
                resume,
            );
        }
    }

    fn track(map: &mut HashMap<String, Tracked>, thread: &str, current: Value, resume: bool) {
        match map.get_mut(thread) {
            Some(known) => known.current = current,
            None => {
                map.insert(
                    thread.to_string(),
                    Tracked {
                        current,
                        delivered: if resume { None } else { Some(Value::Null) },
                    },
                );
            }
        }
    }

    /// `take(threadId, command)`: the blocks for the next prompt (none for a slash command), marked as delivered.
    pub fn take(&mut self, thread_id: &str, command: bool, redactor: &Redactor) -> Vec<String> {
        let mut blocks = Vec::new();
        if !command {
            if let Some(memory) = self.memories.get(thread_id) {
                blocks.extend(memory_context_update(
                    memory.delivered.as_ref(),
                    &memory.current,
                ));
            }
            if self.memory_off.contains(thread_id) {
                blocks.push(MEMORY_OFF_UPDATE.to_string());
            }
            if let Some(teammates) = self.teammates.get(thread_id) {
                blocks.extend(teammates_update(
                    teammates.delivered.as_ref(),
                    &teammates.current,
                ));
            }
            if let Some(file) = self.instructions_files.get(thread_id) {
                blocks.extend(instructions_file_update(
                    file.delivered.as_ref(),
                    &file.current,
                    redactor,
                ));
            }
            if let Some((current, delivered)) = self.saved_logins.get(thread_id) {
                blocks.extend(saved_logins_update(*delivered, *current));
            }
            if let Some((note, delivered)) = self.file_map_notes.get(thread_id)
                && !delivered
            {
                blocks.push(note.clone());
            }
            if self.style_reminders.contains(thread_id) {
                blocks.push(NATURAL_TURN_REMINDER.to_string());
            }
        }
        if let Some(memory) = self.memories.get_mut(thread_id) {
            memory.delivered = if command {
                None
            } else {
                Some(memory.current.clone())
            };
        }
        if !command {
            self.memory_off.remove(thread_id);
        }
        for map in [&mut self.teammates, &mut self.instructions_files] {
            if let Some(known) = map.get_mut(thread_id) {
                known.delivered = if command {
                    None
                } else {
                    Some(known.current.clone())
                };
            }
        }
        if let Some(logins) = self.saved_logins.get_mut(thread_id) {
            logins.1 = if command { None } else { Some(logins.0) };
        }
        if !command && let Some(note) = self.file_map_notes.get_mut(thread_id) {
            note.1 = true;
        }
        blocks
    }

    /// `resend(threadId)`: everything goes out again with the next prompt.
    pub fn resend(&mut self, thread_id: &str) {
        if let Some(memory) = self.memories.get_mut(thread_id) {
            memory.delivered = None;
        }
        for map in [&mut self.teammates, &mut self.instructions_files] {
            if let Some(known) = map.get_mut(thread_id) {
                known.delivered = None;
            }
        }
        if let Some(logins) = self.saved_logins.get_mut(thread_id) {
            logins.1 = None;
        }
        if let Some(note) = self.file_map_notes.get_mut(thread_id) {
            note.1 = false;
        }
    }

    /// `forget(threadId)`.
    pub fn forget(&mut self, thread_id: &str) {
        self.memories.remove(thread_id);
        self.teammates.remove(thread_id);
        self.instructions_files.remove(thread_id);
        self.saved_logins.remove(thread_id);
        self.file_map_notes.remove(thread_id);
        self.style_reminders.remove(thread_id);
        self.memory_off.remove(thread_id);
    }
}
