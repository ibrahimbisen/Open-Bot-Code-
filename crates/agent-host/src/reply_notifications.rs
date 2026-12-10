//! The desktop notification of an agent's reply (`notifyAgentEvent` / `showAgentNotification` of
//! `src/main/renderer-forwarders.ts`, `desktopAgentEventLevel` of `src/main/desktop-notifications.ts`, and
//! `notificationForAgentEvent` / `plainPreview` of `packages/team-client/src/agent-notifications.ts`), for the events
//! of the local server's agents.
//!
//! When it fires (every condition of the TypeScript, in its order):
//! - the event is a `turn-completed` whose status is `completed` or `failed` (`agentEventCanNotify`), or the
//!   `thread-turn-completed` of a routine (a plain one is ignored) whose `turn` is such an event;
//! - not a teammate's turn that completed (`origin: "agent"`), not `quiet`, not `continues` (a turn that goes on);
//! - desktop notifications are on, the local server is not muted and its level is not `nothing`;
//! - the app is not focused (`appFocused`: the main window or a chat window), checked when the event comes and again
//!   after the lookups, because the answer is read in between;
//! - the agent's own level (else the server's; a hidden agent counts `needs-me` under a server level `all`) is `all`
//!   (a reply never "needs the user");
//! - the agent exists and has notifications on (`agent.notifications`).
//!
//! Payload: title = the agent's name; body = the plain preview of the redacted reply (140-character summary, at most
//! 200 characters) when message previews are on, else `notification.finished` (completed) or `notification.failed`
//! (failed); the click opens `{ serverId: "local", agentId, threadId }` (`notifications:opened-event`).
//!
//! Not here (other producers of the same pipeline): the notifications for prompts, approvals, browser steps, sub-agent
//! failures, usage limits and leftover reminders; channel replies (`notifyChannelReplies`); the retained set and the
//! closing of a chat's notifications when the app comes forward; remote servers; the request-key bookkeeping. The
//! texts are the English catalog (the shell's workflow notices do the same). The routine's answer is read from the
//! agent's conversation, not from the task snapshot (`routineTurnAnswer`).
use crate::host::AgentHost;
use codebot_app_services::AppServices;
use codebot_runtime::js_text::{is_js_space, js_trim, js_trim_end};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// `LOCAL_SERVER_ID`.
pub const LOCAL_SERVER_ID: &str = "local";
/// `ANSWER_LOOKUP_LIMIT`.
const ANSWER_LOOKUP_LIMIT: u32 = 20;
/// `PREVIEW_LIMIT`, `SUMMARY_LIMIT`, `REPLY_READ_LIMIT` of `agent-notifications.ts`.
const PREVIEW_LIMIT: usize = 200;
const SUMMARY_LIMIT: usize = 140;
const REPLY_READ_LIMIT: usize = 2_000;

/// `notification.finished`, `notification.failed` (`packages/i18n/src/messages/en/notification.ts`).
pub mod text {
    pub const FINISHED: &str = "Finished working.";
    pub const FAILED: &str = "Stopped with an error.";
}

/// `notificationPreference.get()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preference {
    pub desktop_notifications: bool,
    pub message_preview: bool,
}

/// One notification to show: its click sends `opened_payload()` to the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub title: String,
    pub body: String,
    pub agent_id: String,
    pub thread_id: Option<String>,
}

impl Reply {
    /// The `NotificationOpenedEvent` of the click.
    pub fn opened_payload(&self) -> Value {
        json!({ "serverId": LOCAL_SERVER_ID, "agentId": self.agent_id, "threadId": self.thread_id })
    }
}

type Future_<T> = Pin<Box<dyn Future<Output = T>>>;

/// What the app gives the pipeline: its preference, its focus, and the way to show a notification.
#[derive(Clone)]
pub struct Ports {
    pub preference: Arc<dyn Fn() -> Future_<Preference> + Send + Sync>,
    /// `appFocused(window)`: a main or chat window has the focus.
    pub app_focused: Arc<dyn Fn() -> bool + Send + Sync>,
    pub show: Arc<dyn Fn(Reply) + Send + Sync>,
}

/// Watches the host's events (after the listeners, as `forwardAgentEvent`'s `notifyAgentEvent`).
pub fn install(host: &Arc<AgentHost>, ports: Ports) {
    host.observe_events_after(move |host, event| {
        if consider(event).is_none() {
            return;
        }
        let (services, event, ports) = (host.services().clone(), event.clone(), ports.clone());
        host.spawn(move |_| async move {
            if let Some(reply) = notify(&services, &event, &ports).await {
                (ports.show)(reply);
            }
        });
    });
}

/// The `turn-completed` event to notify for, and whether it came from a routine (`thread-turn-completed`): the checks
/// of `notifyAgentEvent` before any lookup.
fn consider(received: &Value) -> Option<(&Value, bool)> {
    let kind = received.get("type").and_then(Value::as_str)?;
    let (event, routine) = match kind {
        "thread-turn-completed" => {
            if received.get("routine").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            (received.get("turn")?, true)
        }
        "turn-completed" => (received, false),
        _ => return None,
    };
    if event.get("type").and_then(Value::as_str) != Some("turn-completed") {
        return None;
    }
    let status = event.get("status").and_then(Value::as_str)?;
    // `teammateTurnCompleted(received)`: only a bare event can be one.
    if !routine && status == "completed" && event.get("origin").and_then(Value::as_str) == Some("agent") {
        return None;
    }
    // `agentEventCanNotify`, then `subject`: `quiet` and `continues` give no notification.
    if status != "completed" && status != "failed" {
        return None;
    }
    if event.get("quiet").is_some() || event.get("continues").is_some() {
        return None;
    }
    Some((event, routine))
}

/// `ServerNotificationLevel`.
type Levels = HashMap<String, String>;

/// `desktopAgentEventLevel` for a reply: the level of the agent's notification, `Some("all")` or nothing.
fn reply_level(
    server: &Value,
    enabled: bool,
    agent_id: &str,
    agent_levels: &Levels,
    hidden: &HashSet<String>,
) -> Option<&'static str> {
    let level = server.get("notificationLevel").and_then(Value::as_str).unwrap_or("nothing");
    if !enabled || server.get("notificationsMuted").and_then(Value::as_bool) == Some(true) || level == "nothing" {
        return None;
    }
    // `agentNotificationLevel(serverLevel, agentLevels, agentId, hidden)`.
    let own = agent_levels.get(agent_id).map(String::as_str);
    let agent = match own {
        Some(own) => own,
        None if hidden.contains(agent_id) && level == "all" => "needs-me",
        None => level,
    };
    (agent == "all").then_some("all")
}

/// `notifyAgentEvent` for the local server: the notification of the event, or none.
pub async fn notify(services: &AppServices, received: &Value, ports: &Ports) -> Option<Reply> {
    let (event, routine) = consider(received)?;
    let agent_id = event.get("agentId").and_then(Value::as_str)?;
    let preference = (ports.preference)().await;
    let servers = services.servers().list().await;
    let server = servers.iter().find(|server| server.get("id").and_then(Value::as_str) == Some(LOCAL_SERVER_ID))?;
    let focused = || (ports.app_focused)();
    // `notifyLevel(mostOpen)`: the agent counts as `all`, no hidden agents yet.
    let open = HashMap::from([(agent_id.to_owned(), "all".to_owned())]);
    if focused() || reply_level(server, preference.desktop_notifications, agent_id, &open, &HashSet::new()).is_none() {
        return None;
    }
    let status = event.get("status").and_then(Value::as_str)?;
    let turn_id = event.get("turnId").and_then(Value::as_str).unwrap_or_default();
    let preview = preference.message_preview;
    let answer = if preview && status == "completed" { turn_answer(services, agent_id, turn_id).await } else { None };
    let agents = services.agents().list_agents().await.unwrap_or_default();
    let levels = agent_levels(services).await;
    let hidden = hidden_agents(services).await;
    // The second `notifyLevel(levels, hidden)`: the window may have come forward while the answer was read.
    let preference = (ports.preference)().await;
    let servers = services.servers().list().await;
    let server = servers.iter().find(|server| server.get("id").and_then(Value::as_str) == Some(LOCAL_SERVER_ID))?;
    if focused() {
        return None;
    }
    reply_level(server, preference.desktop_notifications, agent_id, &levels, &hidden)?;
    let agent = agents.iter().find(|agent| agent.get("id").and_then(Value::as_str) == Some(agent_id))?;
    if !agent.get("notifications").is_some_and(|on| on.as_bool().unwrap_or(false)) {
        return None;
    }
    let preview = preview && preference.message_preview;
    let body = match status {
        "completed" => preview
            .then(|| answer.and_then(|answer| plain_preview(&redact_slice(&answer))))
            .flatten()
            .unwrap_or_else(|| text::FINISHED.to_owned()),
        _ => text::FAILED.to_owned(),
    };
    let thread_id = event.get("threadId").and_then(Value::as_str).map(str::to_owned);
    let _ = routine;
    Some(Reply {
        title: agent.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
        body,
        agent_id: agent_id.to_owned(),
        thread_id,
    })
}

/// `redact(reply).slice(0, REPLY_READ_LIMIT)`.
fn redact_slice(reply: &str) -> String {
    slice_units(&codebot_runtime::redaction::redact_text(reply), REPLY_READ_LIMIT)
}

/// `turnAnswer` / `routineTurnAnswer`: the newest answer of the turn, unless it is the "no update" marker.
async fn turn_answer(services: &AppServices, agent_id: &str, turn_id: &str) -> Option<String> {
    let page = services
        .servers()
        .read_agent_conversation_page(agent_id, json!({ "type": "latest" }), ANSWER_LOOKUP_LIMIT, LOCAL_SERVER_ID)
        .await
        .ok()?;
    let messages = page.get("messages")?.as_array()?;
    let answer = latest_turn_answer(messages, turn_id)?;
    (!codebot_runtime::quiet_runs::is_no_update_answer(&answer)).then_some(answer)
}

/// `latestTurnAnswer(messages, turnId)?.text`.
fn latest_turn_answer(messages: &[Value], turn_id: &str) -> Option<String> {
    messages.iter().rev().find_map(|message| {
        let field = |name: &str| message.get(name).and_then(Value::as_str);
        let text = field("text").unwrap_or_default();
        let answer = field("turnId") == Some(turn_id)
            && field("author") == Some("assistant")
            && !matches!(field("itemType"), Some("commentary" | "question_prompt" | "plan" | "subagents" | "routine_quiet_answer"))
            && !js_trim(text).is_empty();
        answer.then(|| text.to_owned())
    })
}

/// `ownAgentNotificationLevels()`: the agents' own levels of the local server.
async fn agent_levels(services: &AppServices) -> Levels {
    let snapshot = services.servers().notification_levels(LOCAL_SERVER_ID).await.unwrap_or(Value::Null);
    snapshot
        .get("agents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row.get("agentId")?.as_str()?.to_owned(), row.get("level")?.as_str()?.to_owned())))
        .collect()
}

/// `userHiddenAgentIds(LOCAL_SERVER_ID)`.
async fn hidden_agents(services: &AppServices) -> HashSet<String> {
    let snapshot = services.agents().list_hidden_agents().await.unwrap_or(Value::Null);
    snapshot
        .get("agents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("agentId")?.as_str().map(str::to_owned))
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// `plainPreview(text)`: `previewText(markdownPreviewText(messageSummary(text, 140)))`.
// ---------------------------------------------------------------------------------------------------------------

/// `plainPreview`.
pub fn plain_preview(text: &str) -> Option<String> {
    preview_text(&crate::channels::markdown::preview_text_safe(&message_summary(text, SUMMARY_LIMIT)))
}

/// `previewText(text)`: whitespace runs become one space, at most 200 characters.
fn preview_text(text: &str) -> Option<String> {
    let mut collapsed = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_js_space(c) {
            if !in_space {
                collapsed.push(' ');
            }
            in_space = true;
        } else {
            collapsed.push(c);
            in_space = false;
        }
    }
    let trimmed = js_trim(&collapsed);
    let characters: Vec<char> = trimmed.chars().collect();
    if characters.is_empty() {
        return None;
    }
    if characters.len() <= PREVIEW_LIMIT {
        return Some(characters.into_iter().collect());
    }
    let cut: String = characters[..PREVIEW_LIMIT - 1].iter().collect();
    Some(format!("{}…", js_trim_end(&cut)))
}

/// `text.slice(0, units)` in UTF-16 units (a split surrogate pair is dropped).
fn slice_units(text: &str, units: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        used += c.len_utf16();
        if used > units {
            break;
        }
        out.push(c);
    }
    out
}

mod summary {
    //! `messageSummary(text, limit)` of `packages/team-client/src/message-summary.ts` (and `hideRedactionMarks`).
    use fancy_regex::Regex;
    use std::sync::LazyLock;

    fn re(source: &str) -> Regex {
        Regex::new(source).unwrap_or_else(|error| panic!("the regex {source:?}: {error}"))
    }

    pub const HIDDEN: &str = "•••";
    // JS `\w` with the `u` flag is ASCII only.
    const NOT_TOOL_BEFORE: &str = r"(?<![A-Za-z0-9_./:@-])";
    const NOT_TOOL_AFTER: &str = r"(?![A-Za-z0-9_/@-])";
    pub static REDACTION_MARK: LazyLock<Regex> = LazyLock::new(|| re(r"\[redacted(?:-[a-z]+)?\]"));
    pub static HEADER_LINE: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^\s*(?:(?:[A-Z][A-Za-z0-9]*-)+[A-Z][A-Za-z0-9]*:(?:\s|$)|[A-Z][A-Za-z]*:\s*(?:<[^<>\s]*(?:@|•••)[^<>\s]*>[\s,]*)+$)")
    });
    pub static INLINE_HEADER: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?<![A-Za-z0-9_])(?:[A-Z][A-Za-z0-9]*-)+[A-Z][A-Za-z0-9]*:\s*<[^<>\n]*>"));
    pub static DOTTED_TOOL: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"{NOT_TOOL_BEFORE}(?:[a-z][a-z0-9]*\.)+([a-z0-9]+(?:_[a-z0-9]+)+){NOT_TOOL_AFTER}")));
    pub static MCP_TOOL: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(r"{NOT_TOOL_BEFORE}mcp__[a-z0-9_-]*__([a-z0-9-]+(?:_[a-z0-9-]+)*){NOT_TOOL_AFTER}"))
    });
    pub static TOOL_ONLY: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"^(?:(?:[a-z][a-z0-9]*\.)+([a-z0-9]+(?:_[a-z0-9]+)+)|mcp__[a-z0-9_-]*__([a-z0-9-]+(?:_[a-z0-9-]+)*))$"
        ))
    });
    pub static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"^\s{0,3}(`{3,}(?!.*`)|~{3,})"));
    pub static HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"^\s{0,3}#{1,6}(?:\s+(.*?))?(?:\s+#+)?\s*$"));
    pub static RULE: LazyLock<Regex> = LazyLock::new(|| re(r"^\s{0,3}(?:[-*_]\s*){3,}$"));
    pub static SETEXT_UNDERLINE: LazyLock<Regex> = LazyLock::new(|| re(r"^\s{0,3}(?:=+|-+)\s*$"));
    pub static LIST_ITEM: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*(?:[-*+]|\d{1,9}[.)])\s+"));
    pub static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| re(r"`([^`\n]+)`"));
    pub static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| re(r#"[.!?…]+["'”’)\]]*(?=\s)|[。！？]+"#));
    pub static ABBREVIATION: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)(?:^|[\s(])(?:e\.g|i\.e|vs|cf|approx|Mr|Mrs|Ms|Dr|St|No)\.$"));
    pub static CJK_STOP: LazyLock<Regex> = LazyLock::new(|| re(r"[。！？]$"));
    // `cleanAgentMessageText`: the internal citation marks of the Codex provider.
    pub static COMPLETE_CITATION: LazyLock<Regex> =
        LazyLock::new(|| re("\u{e200}cite(?:\u{e202}[^\u{e201}]*)?\u{e201}"));
    pub static STREAMING_CITATION: LazyLock<Regex> =
        LazyLock::new(|| re("\u{e200}(?:c(?:i(?:t(?:e(?:\u{e202}[^\u{e201}]*)?)?)?)?)?$"));

    struct Part {
        text: String,
        item: bool,
        block_start: bool,
    }

    fn matches(regex: &Regex, text: &str) -> bool {
        regex.is_match(text).unwrap_or(false)
    }

    /// `cleanAgentMessageText`: the Codex file citations (`:codex-file-citation{...}`) are not rewritten into links
    /// here; a message that has one keeps it (the preview then shows the mark, as the markdown text would).
    fn clean(text: &str) -> String {
        if !text.contains('\u{e200}') {
            return text.to_owned();
        }
        let once = COMPLETE_CITATION.replace_all(text, "").into_owned();
        STREAMING_CITATION.replace_all(&once, "").into_owned()
    }

    pub fn hide_redaction_marks(text: &str) -> String {
        REDACTION_MARK.replace_all(text, HIDDEN).into_owned()
    }

    fn tool_words(code: &str) -> Option<String> {
        let found = TOOL_ONLY.captures(code).ok().flatten()?;
        let name = found.get(1).or_else(|| found.get(2))?.as_str();
        (!name.is_empty()).then(|| name.replace('_', " "))
    }

    fn readable(text: &str) -> String {
        let text = INLINE_HEADER.replace_all(text, "").replace(&format!("<{HIDDEN}>"), HIDDEN);
        let text = CODE_SPAN
            .replace_all(&text, |found: &fancy_regex::Captures<'_>| {
                tool_words(found[1].trim()).unwrap_or_else(|| found[0].to_owned())
            })
            .into_owned();
        let text = DOTTED_TOOL.replace_all(&text, |found: &fancy_regex::Captures<'_>| found[1].replace('_', " "));
        MCP_TOOL.replace_all(&text, |found: &fancy_regex::Captures<'_>| found[1].replace('_', " ")).into_owned()
    }

    fn message_parts(text: &str) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        let mut headings: Vec<String> = Vec::new();
        let mut code: Vec<String> = Vec::new();
        let mut fence: Option<String> = None;
        let mut paragraph: Vec<String> = Vec::new();
        let mut block_start = true;
        let end_paragraph = |parts: &mut Vec<Part>, paragraph: &mut Vec<String>, block_start: &mut bool| {
            if !paragraph.is_empty() {
                parts.push(Part { text: paragraph.join(" "), item: false, block_start: *block_start });
                *block_start = false;
            }
            paragraph.clear();
        };
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        for line in normalized.split('\n') {
            if let Some(open) = &fence {
                if line.trim().starts_with(open.as_str()) {
                    fence = None;
                } else if !line.trim().is_empty() {
                    code.push(line.trim().to_owned());
                }
                continue;
            }
            if let Some(opening) = FENCE.captures(line).ok().flatten().and_then(|found| found.get(1)) {
                end_paragraph(&mut parts, &mut paragraph, &mut block_start);
                block_start = true;
                fence = Some(opening.as_str().to_owned());
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                end_paragraph(&mut parts, &mut paragraph, &mut block_start);
                block_start = true;
                continue;
            }
            if matches(&SETEXT_UNDERLINE, line) && paragraph.len() == 1 {
                headings.push(paragraph[0].clone());
                paragraph.clear();
                end_paragraph(&mut parts, &mut paragraph, &mut block_start);
                block_start = true;
                continue;
            }
            let heading = HEADING.captures(line).ok().flatten();
            if heading.is_some() || matches(&RULE, line) || trimmed.starts_with('|') {
                if let Some(title) = heading.as_ref().and_then(|found| found.get(1)).filter(|title| !title.as_str().is_empty()) {
                    headings.push(title.as_str().to_owned());
                }
                end_paragraph(&mut parts, &mut paragraph, &mut block_start);
                block_start = true;
                continue;
            }
            if matches(&HEADER_LINE, line) {
                continue;
            }
            if matches(&LIST_ITEM, line) {
                end_paragraph(&mut parts, &mut paragraph, &mut block_start);
                parts.push(Part { text: trimmed.to_owned(), item: true, block_start });
                block_start = false;
                continue;
            }
            if paragraph.is_empty()
                && !block_start
                && line.starts_with(char::is_whitespace)
                && let Some(last) = parts.last_mut().filter(|last| last.item)
            {
                last.text = format!("{} {}", last.text, trimmed);
                continue;
            }
            paragraph.push(trimmed.to_owned());
        }
        end_paragraph(&mut parts, &mut paragraph, &mut block_start);
        if !parts.is_empty() {
            return parts;
        }
        if !headings.is_empty() {
            return vec![Part { text: headings.join(". "), item: false, block_start: true }];
        }
        match code.first() {
            Some(first) => vec![Part { text: format!("`{}`", first.replace('`', "")), item: false, block_start: true }],
            None => Vec::new(),
        }
    }

    fn sentences(text: &str) -> Vec<String> {
        let mut result = Vec::new();
        let mut start = 0;
        for found in SENTENCE_END.find_iter(text).flatten() {
            let end = found.end();
            if text[..end].matches('`').count() % 2 == 1 {
                continue;
            }
            let first = text[found.start()..].chars().next().map_or(0, char::len_utf8);
            if matches(&ABBREVIATION, &text[start..found.start() + first]) {
                continue;
            }
            let sentence = text[start..end].trim();
            if !sentence.is_empty() {
                result.push(sentence.to_owned());
            }
            start = end;
        }
        let rest = text[start..].trim();
        if !rest.is_empty() {
            result.push(rest.to_owned());
        }
        result
    }

    /// `messageSummary(text, limit)`.
    pub fn message_summary(text: &str, limit: usize) -> String {
        let source = hide_redaction_marks(&super::slice_units(&clean(text), 2_000));
        let half = limit as f64 / 2.0;
        let mut summary = String::new();
        let mut length = 0usize;
        for (index, part) in message_parts(&source).iter().enumerate() {
            if index > 0 && part.block_start && length as f64 >= half {
                break;
            }
            let text = readable(&part.text);
            let pieces = if part.item { vec![text] } else { sentences(&text) };
            for (piece_index, piece) in pieces.iter().enumerate() {
                let size = piece.chars().count();
                if length as f64 >= half && (length + 1 + size) as f64 > limit as f64 {
                    return summary;
                }
                let separator = if length == 0 {
                    ""
                } else if piece_index > 0 {
                    if matches(&CJK_STOP, &summary) { "" } else { " " }
                } else if part.item {
                    "\n"
                } else if part.block_start {
                    "\n\n"
                } else {
                    " "
                };
                summary.push_str(separator);
                summary.push_str(piece);
                length += size + separator.len();
                if length > limit {
                    return summary;
                }
            }
        }
        summary
    }
}

use summary::message_summary;

#[cfg(test)]
mod tests;
