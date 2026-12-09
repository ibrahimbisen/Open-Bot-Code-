//! `displayMessageReferences` of `delivery-content.ts` and the helpers it uses:
//! `chat-tag-references.ts` (`chatTagReferences`, `expandChatTagReferences`, file quotes) and
//! `attachment-references.ts` (`expandAttachmentReferences`, `attachmentReferences`).
//!
//! The parts that read the live app are inputs: the names of the agents, the attachments of the message, the browser
//! tabs and task threads that a message tags (`TagSource`), and the home skill folder. Redaction uses the service
//! `Redactor`. Offsets in `ChatTagReference` are UTF-16 units, like the TS ones.
//! Checked against `tests/fixtures/display-references.json` (recorded from the real TS by `tools/record-display-references.ts`).
use crate::js_text::{is_js_space, js_regex, js_trim, js_trim_end, utf16_len};
use crate::redaction::Redactor;
use fancy_regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const TAG_TITLE_LIMIT: usize = 80;
const TAG_URL_LIMIT: usize = 60;
const TAG_DETAIL_LIMIT: usize = 300;
const HOME_SKILL_ID_PREFIX: &str = "home:";
const HOME_SKILL_FOLDER: &str = ".agents/skills";

fn chat_tag_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        js_regex(
            r"@\[([^\]\r\n]+)\]\((agent|skill|mcp|quote|tab|thread)(\+uri)?:([^)\r\n]+)\)",
            true,
            false,
        )
    })
}

fn attachment_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| js_regex(r"@\[([^\]\r\n]+)\]\(attachment:([^)\r\n]+)\)", true, false))
}

fn file_quote_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // JS `.` does not match \n, \r, U+2028, U+2029.
    RE.get_or_init(|| {
        js_regex(r"^(workspace|shared|attachment)-file:([^\n\r\x{2028}\x{2029}]+?)(?:#L([0-9]+)(?:-([0-9]+))?)?$", true, false)
    })
}

fn url_scheme_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| js_regex(r"^[a-z][a-z\d+.-]*://(www\.)?", true, true))
}

/// A `@[name](kind:id)` marker. `start` and `end` are UTF-16 offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatTagReference {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// `decodeURIComponent`, or the value itself when it is malformed (`decodeChatTagComponent`).
pub fn decode_chat_tag_component(value: &str, encoded: bool) -> String {
    if !encoded {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => return value.to_string(),
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

/// `chatTagReferences(value)`.
pub fn chat_tag_references(value: &str) -> Vec<ChatTagReference> {
    let mut out = Vec::new();
    for caps in chat_tag_pattern().captures_iter(value).flatten() {
        let whole = caps.get(0).expect("whole match");
        let encoded = caps.get(3).is_some();
        let start = utf16_len(&value[..whole.start()]);
        out.push(ChatTagReference {
            kind: caps.get(2).map_or("agent", |m| m.as_str()).to_string(),
            id: decode_chat_tag_component(caps.get(4).map_or("", |m| m.as_str()), encoded),
            name: decode_chat_tag_component(caps.get(1).map_or("", |m| m.as_str()), encoded),
            start,
            end: start + utf16_len(whole.as_str()),
        });
    }
    out
}

/// `attachmentReferences(value)`: `(attachmentId, name, start, end, marker)` in UTF-16 offsets.
pub fn attachment_references(value: &str) -> Vec<(String, String, usize, usize, String)> {
    attachment_pattern()
        .captures_iter(value)
        .flatten()
        .map(|caps| {
            let whole = caps.get(0).expect("whole match");
            let start = utf16_len(&value[..whole.start()]);
            (
                caps.get(2).map_or("", |m| m.as_str()).to_string(),
                caps.get(1).map_or("file", |m| m.as_str()).to_string(),
                start,
                start + utf16_len(whole.as_str()),
                whole.as_str().to_string(),
            )
        })
        .collect()
}

/// `expandAttachmentReferences(value, resolveName)`: a marker becomes the resolved name, else its own name.
pub fn expand_attachment_references(
    value: &str,
    resolve: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last = 0;
    for caps in attachment_pattern().captures_iter(value).flatten() {
        let whole = caps.get(0).expect("whole match");
        out.push_str(&value[last..whole.start()]);
        let name = caps.get(1).map_or("", |m| m.as_str());
        let id = caps.get(2).map_or("", |m| m.as_str());
        out.push_str(&resolve(id).unwrap_or_else(|| name.to_string()));
        last = whole.end();
    }
    out.push_str(&value[last..]);
    out
}

/// JS `String(number)` for the line numbers of a file quote.
fn js_number_text(v: f64) -> String {
    if v.is_infinite() {
        return "Infinity".to_string();
    }
    if v >= 1e21 {
        let text = format!("{v:e}");
        return text.replacen('e', "e+", 1);
    }
    format!("{v}")
}

#[derive(Clone, Debug, PartialEq)]
enum FileQuote {
    Path {
        shared: bool,
        path: String,
        lines: Option<(f64, f64)>,
    },
    Attachment {
        name: String,
        lines: Option<(f64, f64)>,
    },
}

fn file_quote_target(id: &str) -> Option<FileQuote> {
    let caps = file_quote_pattern().captures(id).ok().flatten()?;
    let file = caps.get(2)?.as_str();
    let start = caps
        .get(3)
        .map(|m| m.as_str().parse::<f64>().unwrap_or(f64::NAN));
    let lines = match start {
        Some(start) if start >= 1.0 => {
            let end = caps
                .get(4)
                .map_or(start, |m| m.as_str().parse::<f64>().unwrap_or(f64::NAN));
            Some((start, if start >= end { start } else { end }))
        }
        _ => None,
    };
    if caps.get(1)?.as_str() != "attachment" {
        return Some(FileQuote::Path {
            shared: caps.get(1)?.as_str() == "shared",
            path: file.to_string(),
            lines,
        });
    }
    let slash = file.find('/')?;
    // `slash < 1 || slash === file.length - 1`
    if slash < 1 || slash == file.len() - 1 {
        return None;
    }
    Some(FileQuote::Attachment {
        name: file[slash + 1..].to_string(),
        lines,
    })
}

fn file_quote_heading(file: &FileQuote) -> String {
    let (name, kind, lines) = match file {
        FileQuote::Attachment { name, lines } => (name.as_str(), "the attached file ", lines),
        FileQuote::Path {
            shared,
            path,
            lines,
        } => (
            path.as_str(),
            if *shared { "the shared file " } else { "" },
            lines,
        ),
    };
    let quoted = if name.contains('`') {
        name.to_string()
    } else {
        format!("`{name}`")
    };
    let from = format!("From {kind}{quoted}");
    match lines {
        None => format!("{from}:"),
        Some((start, end)) if end > start => format!(
            "{from}, lines {}-{}:",
            js_number_text(*start),
            js_number_text(*end)
        ),
        Some((start, _)) => format!("{from}, line {}:", js_number_text(*start)),
    }
}

struct QuoteText {
    first: i64,
    last: usize,
    quote_end: i64,
}

fn starts_with_at(value: &str, needle: &str, at: i64) -> bool {
    let at = at.max(0) as usize;
    value
        .as_bytes()
        .get(at..)
        .is_some_and(|rest| rest.starts_with(needle.as_bytes()))
}

fn expanded_quote(
    quoted: &str,
    file: Option<&FileQuote>,
    value: &str,
    start: usize,
    end: usize,
    text: &QuoteText,
) -> String {
    let parts: Vec<&str> = quoted.split('\n').collect();
    let last_index = parts.len() - 1;
    let mut lines: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let line = if i < last_index {
                part.strip_suffix('\r').unwrap_or(part)
            } else {
                part
            };
            if js_trim(line).is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    if let Some(file) = file {
        lines.insert(0, file_quote_heading(file));
    }
    let quote = lines.join("\n");
    let after_quote = text.quote_end >= 0
        && value[text.quote_end as usize..start]
            .chars()
            .all(|c| is_js_space(c) && c != '\r' && c != '\n');
    let separated = (start as i64) <= text.first
        || starts_with_at(value, "\n\n", start as i64 - 2)
        || after_quote;
    let byte_at = |i: usize| value.as_bytes().get(i).copied();
    let prefix = if separated {
        ""
    } else if start >= 1 && byte_at(start - 1) == Some(b'\n') {
        "\n"
    } else {
        "\n\n"
    };
    let suffix = if end >= text.last || starts_with_at(value, "\n\n", end as i64) {
        ""
    } else if byte_at(end) == Some(b'\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{prefix}{quote}{suffix}")
}

fn expanded_chat_tag(kind: &str, name: &str) -> String {
    match kind {
        "agent" => format!("@{name}"),
        "mcp" => format!("{name} (MCP server)"),
        _ => format!("{name} (skill)"),
    }
}

/// `expandChatTagReferences(value, resolveName, { fileHeadings })`.
pub fn expand_chat_tag_references(
    value: &str,
    resolve: &mut dyn FnMut(&ChatTagReference) -> Option<String>,
    file_headings: bool,
) -> String {
    let first = value
        .char_indices()
        .find(|(_, c)| !is_js_space(*c))
        .map_or(-1, |(i, _)| i as i64);
    let mut text = QuoteText {
        first,
        last: js_trim_end(value).len(),
        quote_end: -1,
    };
    let mut out = String::with_capacity(value.len());
    let mut last = 0;
    for caps in chat_tag_pattern().captures_iter(value).flatten() {
        let whole = caps.get(0).expect("whole match");
        out.push_str(&value[last..whole.start()]);
        last = whole.end();
        let encoded = caps.get(3).is_some();
        let kind = caps.get(2).map_or("agent", |m| m.as_str());
        let name = decode_chat_tag_component(caps.get(1).map_or("", |m| m.as_str()), encoded);
        let id = decode_chat_tag_component(caps.get(4).map_or("", |m| m.as_str()), encoded);
        let start = utf16_len(&value[..whole.start()]);
        let reference = ChatTagReference {
            kind: kind.to_string(),
            id: id.clone(),
            name: name.clone(),
            start,
            end: start + utf16_len(whole.as_str()),
        };
        if kind == "quote" {
            if let Some(inline) = resolve(&reference) {
                out.push_str(&inline);
                continue;
            }
            let file = if file_headings {
                file_quote_target(&id)
            } else {
                None
            };
            out.push_str(&expanded_quote(
                &name,
                file.as_ref(),
                value,
                whole.start(),
                whole.end(),
                &text,
            ));
            text.quote_end = whole.end() as i64;
            continue;
        }
        if kind == "tab" || kind == "thread" {
            out.push_str(&resolve(&reference).unwrap_or(name));
            continue;
        }
        let resolved = resolve(&reference).unwrap_or(name);
        out.push_str(&expanded_chat_tag(kind, &resolved));
    }
    out.push_str(&value[last..]);
    out
}

/// The browser tabs and task threads that a message may tag (`TagReferenceSource`).
pub trait TagSource {
    /// `None`: the tab is closed.
    fn tab(&self, tab_id: &str) -> Option<TabInfo>;
    /// `None`: the thread is deleted.
    fn thread(&self, task_id: &str) -> Option<ThreadInfo>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabInfo {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadInfo {
    pub title: String,
    /// `working`, `queued`, `done`, `failed`, `stopped` or `idle`.
    pub state: Option<String>,
    pub detail: Option<String>,
}

/// A `TagSource` over the JSON the service takes: `{ tabs: { <tabId>: { title, url } | null }, threads: { <taskId>: { title, state, detail } | null } }`.
/// An id that is not in the object counts as closed or deleted.
pub struct JsonTags<'a>(pub &'a Value);

impl TagSource for JsonTags<'_> {
    fn tab(&self, tab_id: &str) -> Option<TabInfo> {
        let tab = self.0.get("tabs")?.get(tab_id)?;
        if tab.is_null() {
            return None;
        }
        Some(TabInfo {
            title: tab
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            url: tab
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }

    fn thread(&self, task_id: &str) -> Option<ThreadInfo> {
        let thread = self.0.get("threads")?.get(task_id)?;
        if thread.is_null() {
            return None;
        }
        Some(ThreadInfo {
            title: thread
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            state: thread
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_string),
            detail: thread
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

fn tag_line(redactor: &Redactor, text: &str, limit: usize) -> String {
    let redacted = redactor.redact_text(text);
    // `.replace(/\s+/gu, " ")`
    let mut collapsed = String::with_capacity(redacted.len());
    let mut in_space = false;
    for c in redacted.chars() {
        if is_js_space(c) {
            if !in_space {
                collapsed.push(' ');
            }
            in_space = true;
        } else {
            in_space = false;
            collapsed.push(c);
        }
    }
    let line = js_trim(&collapsed.replace('"', "'")).to_string();
    let characters: Vec<char> = line.chars().collect();
    if characters.len() <= limit {
        return line;
    }
    let cut: String = characters[..limit - 1].iter().collect();
    format!("{}…", js_trim_end(&cut))
}

fn tag_url(redactor: &Redactor, url: &str) -> String {
    let stripped = url_scheme_pattern().replace(url, "");
    let stripped = stripped.strip_suffix('/').unwrap_or(&stripped);
    tag_line(redactor, stripped, TAG_URL_LIMIT)
}

fn tagged_reference(
    redactor: &Redactor,
    reference: &ChatTagReference,
    source: Option<&dyn TagSource>,
    seen: &mut HashSet<String>,
) -> String {
    let key = format!("{}:{}", reference.kind, reference.id);
    let repeat = !seen.insert(key);
    let named = |title: &str| {
        let shown = if title.is_empty() {
            reference.name.as_str()
        } else {
            title
        };
        format!("\"{}\"", tag_line(redactor, shown, TAG_TITLE_LIMIT))
    };
    if reference.kind == "tab" {
        let tab = match source {
            Some(source) => source.tab(&reference.id),
            None => Some(TabInfo {
                title: reference.name.clone(),
                url: String::new(),
            }),
        };
        let title = named(tab.as_ref().map_or("", |t| t.title.as_str()));
        let Some(tab) = tab else {
            return format!("{title} (closed browser tab)");
        };
        if repeat {
            return title;
        }
        let url = if tab.url.is_empty() {
            String::new()
        } else {
            format!(", {}", tag_url(redactor, &tab.url))
        };
        return format!("{title} (browser tabId {}{url})", reference.id);
    }
    let thread = match source {
        Some(source) => source.thread(&reference.id),
        None => Some(ThreadInfo {
            title: reference.name.clone(),
            state: None,
            detail: None,
        }),
    };
    let title = named(thread.as_ref().map_or("", |t| t.title.as_str()));
    let Some(thread) = thread else {
        return format!("{title} (deleted thread)");
    };
    if repeat {
        return title;
    }
    let detail = match thread.detail.as_deref() {
        Some(detail) if !detail.is_empty() => {
            format!(": {}", tag_line(redactor, detail, TAG_DETAIL_LIMIT))
        }
        _ => String::new(),
    };
    let state = match thread.state.as_deref() {
        Some(state) if !state.is_empty() => format!(", {state}{detail}"),
        _ => String::new(),
    };
    format!("{title} (thread taskId {}{state})", reference.id)
}

/// `homeSkillTagSlug(id)`.
pub fn home_skill_tag_slug(id: &str) -> Option<&str> {
    let slug = id.strip_prefix(HOME_SKILL_ID_PREFIX)?;
    let valid =
        !slug.is_empty() && slug != "." && slug != ".." && !slug.contains(['/', '\\', '\0']);
    valid.then_some(slug)
}

/// `homeSkillRoot(home)` with the platform separator of `windows`.
pub fn home_skill_root(home: &str, windows: bool) -> String {
    let separator = if windows { '\\' } else { '/' };
    let folder = HOME_SKILL_FOLDER.replace('/', &separator.to_string());
    format!("{}{separator}{folder}", home.trim_end_matches(['/', '\\']))
}

/// Where the home skill folder is, for the skill tags of a message.
#[derive(Clone, Debug)]
pub struct HomeSkills {
    pub root: String,
    pub windows: bool,
}

impl HomeSkills {
    pub fn new(home: &str, windows: bool) -> Self {
        Self {
            root: home_skill_root(home, windows),
            windows,
        }
    }

    fn tag_name(&self, id: &str, name: &str) -> Option<String> {
        let slug = home_skill_tag_slug(id)?;
        let separator = if self.windows { '\\' } else { '/' };
        Some(format!(
            "{name} at {}{separator}{slug}{separator}SKILL.md",
            self.root
        ))
    }
}

/// What the caller knows about the message's surroundings.
pub struct DisplayOptions<'a> {
    pub file_headings: bool,
    pub tags: Option<&'a dyn TagSource>,
    pub home_skills: Option<&'a HomeSkills>,
}

impl Default for DisplayOptions<'_> {
    fn default() -> Self {
        Self {
            file_headings: true,
            tags: None,
            home_skills: None,
        }
    }
}

/// `displayMessageReferences(text, attachments, agentNames, options)`.
pub fn display_message_references(
    redactor: &Redactor,
    text: &str,
    attachments: &[(String, String)],
    agent_names: &HashMap<String, String>,
    options: &DisplayOptions,
) -> String {
    let names: HashMap<&str, &str> = attachments
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut resolve = |reference: &ChatTagReference| -> Option<String> {
        match reference.kind.as_str() {
            "agent" => agent_names.get(&reference.id).cloned(),
            "tab" | "thread" if options.file_headings => Some(tagged_reference(
                redactor,
                reference,
                options.tags,
                &mut seen,
            )),
            "tab" | "thread" => None,
            "skill" if options.file_headings => options
                .home_skills
                .and_then(|home| home.tag_name(&reference.id, &reference.name)),
            _ => None,
        }
    };
    let expanded = expand_chat_tag_references(text, &mut resolve, options.file_headings);
    expand_attachment_references(&expanded, |id| {
        names.get(id).map(|name| (*name).to_string())
    })
}

fn pairs(params: &Value, key: &str) -> Vec<(String, String)> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    Some((
                        item.get("id")?.as_str()?.to_string(),
                        item.get("name")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `runtime:displayReferences.*`. `displayMessageReferences` params: `text`, `attachments [{id, name}]`, `agentNames {id: name}`,
/// `fileHeadings` (default true), `tags` (see `JsonTags`, absent: no source), `home` and `windows` (home skill folder).
fn missing(key: &str) -> crate::service::ServiceError {
    crate::service::ServiceError {
        code: crate::service::INVALID_PARAMS,
        message: format!("Missing string parameter {key}."),
    }
}

pub fn call(
    redactor: &Redactor,
    name: &str,
    p: &Value,
) -> Option<Result<Value, crate::service::ServiceError>> {
    Some(match name {
        "displayMessageReferences" => (|| {
            let text = p
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| missing("text"))?;
            let attachments = pairs(p, "attachments");
            let agent_names: HashMap<String, String> = p
                .get("agentNames")
                .and_then(Value::as_object)
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            let tags = p.get("tags").filter(|t| !t.is_null());
            let json_tags = tags.map(JsonTags);
            let home = p.get("home").and_then(Value::as_str).map(|home| {
                HomeSkills::new(
                    home,
                    p.get("windows")
                        .and_then(Value::as_bool)
                        .unwrap_or(cfg!(windows)),
                )
            });
            let options = DisplayOptions {
                file_headings: p
                    .get("fileHeadings")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                tags: json_tags.as_ref().map(|t| t as &dyn TagSource),
                home_skills: home.as_ref(),
            };
            Ok(Value::String(display_message_references(
                redactor,
                text,
                &attachments,
                &agent_names,
                &options,
            )))
        })(),
        "chatTagReferences" => (|| {
            let text = p
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| missing("text"))?;
            Ok(Value::Array(
                chat_tag_references(text)
                    .into_iter()
                    .map(|r| json!({ "kind": r.kind, "id": r.id, "name": r.name, "start": r.start, "end": r.end }))
                    .collect(),
            ))
        })(),
        _ => return None,
    })
}
