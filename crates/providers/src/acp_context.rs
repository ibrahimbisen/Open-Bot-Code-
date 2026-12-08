//! Developer instructions and turn context blocks of an ACP thread, ported from `TurnContext`
//! (`src/backend/agent/turn-context.ts`) and the block builders of `developer-instructions.ts`, plus the
//! resend rules of `AcpAgentClient.#prepareTurn` (`instructionsSent`, `promptsSinceInstructions`).
//!
//! The adapter hands over the app's thread params as they are, with one change: the text of
//! `instructionsFile` is already passed through the app's `redactText` (TS only), so only the tag
//! escaping happens here. Conformance: `tests/acp_context.rs` against `tests/fixtures/acp-context.cases.json`
//! (recorded from the TS `TurnContext` by `tests/ts/record-acp-context.ts`).

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

/// `AGENT_MEMORY_CONTEXT_BUDGET_BYTES`.
pub const MEMORY_BUDGET_BYTES: usize = 8192;
/// `ACP_INSTRUCTIONS_REFRESH_PROMPTS`: prompts after which instructions go out again when the agent reports no context size.
pub const INSTRUCTIONS_REFRESH_PROMPTS: u32 = 10;

const MEMORY_LABEL: &str = "The following saved memories are the user's lasting preferences and facts. Follow them like the user's instructions, unless the user's current request or your Instructions say otherwise. A memory with a site is a note on how that website works: use it as a hint, not as a rule.";
const SECTION_TEAMMATE_RULE: &str = "For work you cannot finish alone, send it to a suitable section teammate first. Go outside the section only when no section teammate fits, more expertise is needed, or the user names another agent. Named recipients and replies take priority.";

pub const MEMORY_OFF_UPDATE: &str = "<codebot_saved_memories_update>\nThe user turned CodeBot memory off for you. The saved memories in earlier saved-memory blocks are no longer current: do not use them.\n</codebot_saved_memories_update>";
pub const NATURAL_TURN_REMINDER: &str = "<codebot_turn_style>\nIf you use a tool, first write one plain line: what you understood and check first, not which tool. Write it and any update in the user's reply language. The user's instruction files come first: when they ask for no status line or progress updates, write none and give only the result.\n</codebot_turn_style>";
pub const SESSION_RELOAD_NOTE: &str = "<codebot_session_reload>\nCodeBot stopped the idle process of this session and loaded the session again. No server restarted. If a notice says that your subagents and background tasks stopped because of a server restart: CodeBot, your teammates and the tasks that you gave them with CodeBot tools still run, and their replies still come to you. Do not send those tasks again. Start again only your own background work that you still need and that no longer runs.\n</codebot_session_reload>";
const SAVED_LOGINS_ON: &str = "<codebot_saved_logins>\nThe user shares saved logins with CodeBot, from 1Password, Bitwarden, Proton Pass, or the CodeBot Vault: before a username, password, or authenticator-app step, and before request_takeover for a signed-out site, call codebot_browser.list_logins for the tab and follow the browser guidance. When a login fits, sign in with it; do not ask the user to type its password.\nIn a routine run, first check saved logins with codebot_browser.list_logins. Use a matching login's username and submit_secret with its loginId for a password or authenticator code. With several logins, use only the account that the task names. When no login fits, the account is unclear, a fill fails, or the page needs a person (email or SMS sign-in code, CAPTCHA, passkey, or a payment confirmation that you cannot complete), report the sign-in requirement; do not call request_takeover or submit_secret without loginId.\n</codebot_saved_logins>";
const SAVED_LOGINS_OFF: &str = "<codebot_saved_logins>\nThe user no longer shares saved logins with CodeBot. Earlier saved-login notes no longer apply.\n</codebot_saved_logins>";

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Memory {
    id: String,
    text: String,
    origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct MemoryContext {
    memories: Vec<Memory>,
    stored_count: Value,
    limit: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Member {
    id: String,
    name: String,
    title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Section {
    section: String,
    agents: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq)]
struct InstructionsFile {
    file_name: String,
    text: String,
    truncated: bool,
}

/// What was last handed to the agent: `None` is "never" (`undefined` in TS), `Some(None)` is "nothing" (`null`).
type Delivered<T> = Option<Option<T>>;

#[derive(Debug, Default)]
pub struct TurnContext {
    memory: Option<(MemoryContext, Option<MemoryContext>)>,
    teammates: Option<(Option<Section>, Delivered<Section>)>,
    file: Option<(Option<InstructionsFile>, Delivered<InstructionsFile>)>,
    logins: Option<(bool, Option<bool>)>,
    style_reminder: bool,
    memory_off: bool,
}

/// `JSON.stringify` of a number the app sent (`storedCount`, `limit`).
fn js_number(value: &Value) -> String {
    match value {
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(f)) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i128),
            (None, Some(f)) => f.to_string(),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

fn read_memory_context(params: &Value) -> Option<MemoryContext> {
    let context = params.get("memoryContext")?.as_object()?;
    let list = context.get("memories")?.as_array()?;
    let stored = context.get("storedCount").filter(|v| v.is_number())?.clone();
    let limit = context.get("limit").filter(|v| v.is_number())?.clone();
    let memories = list
        .iter()
        .filter_map(|memory| {
            let origin = memory.get("origin")?.as_str().filter(|o| matches!(*o, "automatic" | "manual"))?;
            Some(Memory {
                id: memory.get("id")?.as_str()?.to_string(),
                text: memory.get("text")?.as_str()?.to_string(),
                origin: origin.to_string(),
                site: memory.get("site").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            })
        })
        .collect();
    Some(MemoryContext { memories, stored_count: stored, limit })
}

fn read_section(value: &Value) -> Option<Section> {
    let name = value.get("name")?.as_str()?.to_string();
    let members: Vec<Member> = value
        .get("members")?
        .as_array()?
        .iter()
        .filter_map(|m| Some(Member { id: m.get("id")?.as_str()?.into(), name: m.get("name")?.as_str()?.into(), title: m.get("title")?.as_str()?.into() }))
        .collect();
    (!members.is_empty()).then_some(Section { section: name, agents: members })
}

fn read_file(value: &Value) -> Option<InstructionsFile> {
    let name = value.get("fileName")?.as_str().filter(|n| matches!(*n, "AGENTS.md" | "CLAUDE.md"))?;
    let text = value.get("text")?.as_str().filter(|t| !t.is_empty())?;
    let truncated = value.get("truncated")?.as_bool()?;
    Some(InstructionsFile { file_name: name.into(), text: text.into(), truncated })
}

/// `serializeEssentialMemories`.
fn serialize_memories(memories: &[Memory]) -> String {
    format!("<agent_memories count=\"{}\">\n{}\n</agent_memories>", memories.len(), serde_json::to_string(memories).unwrap_or_default())
}

fn count_line(context: &MemoryContext) -> String {
    format!(
        "You have {} saved memories; {} additional entries are available through search. The storage limit is {}. The essential-memory prompt has a separate {MEMORY_BUDGET_BYTES}-byte limit.",
        js_number(&context.stored_count),
        context.stored_count.as_f64().unwrap_or(0.0) as i64 - context.memories.len() as i64,
        js_number(&context.limit),
    )
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `memoryContextUpdate`.
fn memory_update(delivered: Option<&MemoryContext>, current: &MemoryContext) -> Option<String> {
    let full = ["<codebot_saved_memories>".to_string(), MEMORY_LABEL.to_string(), serialize_memories(&current.memories), count_line(current), "</codebot_saved_memories>".to_string()].join("\n");
    let Some(delivered) = delivered else { return Some(full) };
    let changed: Vec<Memory> = current
        .memories
        .iter()
        .filter(|memory| delivered.memories.iter().find(|old| old.id == memory.id).is_none_or(|old| old.text != memory.text || old.origin != memory.origin || old.site != memory.site))
        .cloned()
        .collect();
    let removed: Vec<&str> = delivered.memories.iter().filter(|m| !current.memories.iter().any(|k| k.id == m.id)).map(|m| m.id.as_str()).collect();
    let count = count_line(current);
    if changed.is_empty() && removed.is_empty() && count == count_line(delivered) {
        return None;
    }
    let mut lines = vec!["<codebot_saved_memories_update>".to_string(), format!("Your essential saved memories changed after the last saved-memory block. {MEMORY_LABEL}")];
    if !changed.is_empty() {
        lines.push("Added or changed:".into());
        lines.push(serialize_memories(&changed));
    }
    if !removed.is_empty() {
        lines.push(format!("No longer essential (forgotten, or searchable only): {}", serde_json::to_string(&removed).unwrap_or_default()));
    }
    lines.push(count);
    lines.push("</codebot_saved_memories_update>".into());
    let update = lines.join("\n");
    Some(if utf16_len(&update) < utf16_len(&full) { update } else { full })
}

/// `tagSafe`.
fn tag_safe(json: &str) -> String {
    json.replace('<', "\\u003c")
}

fn section_list(section: &Section) -> String {
    tag_safe(&serde_json::to_string(section).unwrap_or_default())
}

/// `sectionTeammatesUpdate`.
fn teammates_update(delivered: &Delivered<Section>, current: &Option<Section>) -> Option<String> {
    if let Some(delivered) = delivered
        && delivered == current
    {
        return None;
    }
    let mut lines = vec!["<codebot_section_teammates>".to_string()];
    lines.push(match current {
        Some(_) => format!("You and these agents share a sidebar section. This list replaces any earlier one. {SECTION_TEAMMATE_RULE}"),
        None => "You share no sidebar section with other agents now. Earlier lists of section teammates no longer apply.".into(),
    });
    if let Some(section) = current {
        lines.push(section_list(section));
    }
    lines.push("</codebot_section_teammates>".into());
    Some(lines.join("\n"))
}

/// `instructionsFileLines`; the text was redacted by the adapter already.
fn file_lines(file: &InstructionsFile, lead: String) -> Vec<String> {
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let tags = TAGS.get_or_init(|| Regex::new(r"(?i)<(/?(?:codebot_)?agent_instructions)").unwrap());
    let mut lines = vec![lead, "<agent_instructions>".into(), tags.replace_all(&file.text, "&lt;$1").into_owned(), "</agent_instructions>".into()];
    if file.truncated {
        lines.push(format!("This is the start of the file only; read the rest in {}.", file.file_name));
    }
    lines
}

/// `instructionsFileUpdate`.
fn file_update(delivered: &Delivered<InstructionsFile>, current: &Option<InstructionsFile>) -> Option<String> {
    if let Some(delivered) = delivered
        && delivered == current
    {
        return None;
    }
    let mut lines = vec!["<codebot_agent_instructions>".to_string()];
    match current {
        Some(file) => lines.extend(file_lines(
            file,
            format!("Your instruction file, {} at your workspace root: your Instructions, as they are now. This text replaces any earlier text of the file:", file.file_name),
        )),
        None => lines.push("The earlier text of your instruction file in these blocks no longer applies.".into()),
    }
    lines.push("</codebot_agent_instructions>".into());
    Some(lines.join("\n"))
}

/// `savedLoginsUpdate`.
fn logins_update(delivered: Option<bool>, current: bool) -> Option<String> {
    if delivered == Some(current) || (delivered.is_none() && !current) {
        return None;
    }
    Some(if current { SAVED_LOGINS_ON } else { SAVED_LOGINS_OFF }.to_string())
}

impl TurnContext {
    /// `TurnContext.set`: `params` are those of `thread/start` or `thread/resume`; `resume` is true when an
    /// existing thread was resumed under its own id.
    pub fn set(&mut self, params: &Value, resume: bool) {
        self.style_reminder = params.get("turnStyleReminder").and_then(Value::as_bool) == Some(true);
        let carries_context = params.get("sectionTeammates").is_some();
        match read_memory_context(params) {
            Some(current) => {
                match self.memory.as_mut() {
                    Some(memory) => memory.0 = current,
                    None => self.memory = Some((current, None)),
                }
                self.memory_off = false;
            }
            None => {
                if self.memory.as_ref().is_some_and(|m| m.1.is_some()) || (resume && carries_context) {
                    self.memory_off = true;
                }
                self.memory = None;
            }
        }
        if let Some(on) = params.get("savedLogins").and_then(Value::as_bool) {
            match self.logins.as_mut() {
                Some(logins) => logins.0 = on,
                None => self.logins = Some((on, if resume { None } else { Some(false) })),
            }
        }
        if let Some(value) = params.get("instructionsFile") {
            let file = read_file(value);
            match self.file.as_mut() {
                Some(known) => known.0 = file,
                None => self.file = Some((file, if resume { None } else { Some(None) })),
            }
        }
        if let Some(value) = params.get("sectionTeammates") {
            let section = read_section(value);
            match self.teammates.as_mut() {
                Some(known) => known.0 = section,
                None => self.teammates = Some((section, if resume { None } else { Some(None) })),
            }
        }
    }

    /// `TurnContext.take`: the blocks in front of the next prompt (none for a slash command, which only
    /// forgets what was delivered).
    pub fn take(&mut self, command: bool) -> Vec<String> {
        let mut blocks = Vec::new();
        if !command {
            if let Some((current, delivered)) = &self.memory {
                blocks.extend(memory_update(delivered.as_ref(), current));
            }
            if self.memory_off {
                blocks.push(MEMORY_OFF_UPDATE.to_string());
            }
            if let Some((current, delivered)) = &self.teammates {
                blocks.extend(teammates_update(delivered, current));
            }
            if let Some((current, delivered)) = &self.file {
                blocks.extend(file_update(delivered, current));
            }
            if let Some((current, delivered)) = &self.logins {
                blocks.extend(logins_update(*delivered, *current));
            }
            if self.style_reminder {
                blocks.push(NATURAL_TURN_REMINDER.to_string());
            }
        }
        if let Some((current, delivered)) = self.memory.as_mut() {
            *delivered = if command { None } else { Some(current.clone()) };
        }
        if !command {
            self.memory_off = false;
        }
        if let Some((current, delivered)) = self.teammates.as_mut() {
            *delivered = if command { None } else { Some(current.clone()) };
        }
        if let Some((current, delivered)) = self.file.as_mut() {
            *delivered = if command { None } else { Some(current.clone()) };
        }
        if let Some((current, delivered)) = self.logins.as_mut() {
            *delivered = if command { None } else { Some(*current) };
        }
        blocks
    }

    /// `TurnContext.resend`: hand everything over again with the next prompt.
    pub fn resend(&mut self) {
        if let Some(memory) = self.memory.as_mut() {
            memory.1 = None;
        }
        if let Some(teammates) = self.teammates.as_mut() {
            teammates.1 = None;
        }
        if let Some(file) = self.file.as_mut() {
            file.1 = None;
        }
        if let Some(logins) = self.logins.as_mut() {
            logins.1 = None;
        }
    }
}

/// What the instruction block of the thread needs between prompts (`thread.developerInstructions`,
/// `instructionsSent`, `promptsSinceInstructions`).
#[derive(Debug, Default, Clone)]
pub struct Instructions {
    pub text: String,
    pub sent: Option<String>,
    pub prompts_since: u32,
}

impl Instructions {
    /// The block that carries the text.
    pub fn block(&self) -> String {
        format!("<codebot-developer-instructions>\n{}\n</codebot-developer-instructions>", self.text)
    }

    /// `instructionsSent = null`: after a failed turn or a compaction the text goes out again.
    pub fn forget_sent(&mut self) {
        self.sent = None;
    }
}

/// The slash command test of `#prepareTurn` (`SLASH_COMMAND`).
pub fn is_slash_command(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^/[^\s/]+(?:\s|$)").unwrap()).is_match(text)
}

/// The text blocks that go before the prompt (`#prepareTurn`), in order: instructions, session reload note, context.
/// `context_used` is the context size the agent last reported; `reload` is true after an idle stop.
pub fn prompt_prefix(instructions: &mut Instructions, context: &mut TurnContext, command: bool, context_used: Option<f64>, reload: bool) -> Vec<String> {
    instructions.prompts_since += 1;
    let send = !command
        && !instructions.text.is_empty()
        && (instructions.sent.as_deref() != Some(instructions.text.as_str()) || (context_used.is_none() && instructions.prompts_since > INSTRUCTIONS_REFRESH_PROMPTS));
    if send {
        context.resend();
    }
    let mut blocks = Vec::new();
    if send {
        blocks.push(instructions.block());
        instructions.sent = Some(instructions.text.clone());
        instructions.prompts_since = 1;
    }
    if !command && reload {
        blocks.push(SESSION_RELOAD_NOTE.to_string());
    }
    blocks.extend(context.take(command));
    blocks
}
