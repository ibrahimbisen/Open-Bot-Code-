//! Telegram updates to inbound events (`telegram-updates.ts`).
use super::chats::{TelegramChatState, TelegramMessage};
use crate::js::{iso_from_ms, js_trim, now_ms, slice_utf16, utf16_len};
use crate::types::{
    ActionBase, ContextEntry, Decision, InboundAction, InboundFile, InboundMessage, InboundQuote,
    MessageTarget,
};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

pub const CALLBACK_ACCEPT: &str = "a:";
pub const CALLBACK_DECLINE: &str = "d:";
pub const CALLBACK_STOP: &str = "s:";

const TELEGRAM_DIRECT_THREAD: &str = "dm";

/// JavaScript `\s` as a character-class body.
const WS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

static START_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^/start(?:@[A-Za-z0-9_]{{1,64}})?(?:[{WS}]+([^{WS}]+))?[{WS}]*$"
    ))
    .unwrap()
});
static LINK_CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{32,64}$").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub enum TelegramUpdateEvent {
    Message(Box<InboundMessage>),
    Action {
        callback_query_id: String,
        action: Option<InboundAction>,
    },
    Removed,
    Renamed {
        title: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramLink {
    pub title: String,
    pub is_direct: bool,
}

/// A JSON object, or nothing.
pub fn parse_telegram_update(body: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn record(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn is_number(value: Option<&Value>) -> bool {
    value.is_some_and(Value::is_number)
}

/// `String(value)` for the ids Telegram sends.
fn id_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Null) | None => if value.is_some() { "null" } else { "undefined" }.to_string(),
        Some(other) => other.to_string(),
    }
}

fn message_id(value: Option<&Value>) -> Option<i64> {
    let n = value?.as_number()?;
    n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))
}

/// `/start CODE` in a message: the link code and the chat it came from.
pub fn telegram_link(update: &Map<String, Value>) -> Option<TelegramLink> {
    let message = record(update.get("message"))?;
    let message_text = text(message.get("text"))?;
    let chat = record(message.get("chat"))?;
    let code = START_COMMAND
        .captures(js_trim(message_text))?
        .get(1)?
        .as_str();
    if !LINK_CODE.is_match(code) {
        return None;
    }
    let is_direct = text(chat.get("type")) == Some("private");
    let named = text(chat.get("title"))
        .map(js_trim)
        .filter(|t| !t.is_empty());
    let title = match named {
        Some(title) => title.to_string(),
        None if is_direct => person_name(chat),
        None => String::new(),
    };
    Some(TelegramLink {
        title: if title.is_empty() {
            id_string(chat.get("id"))
        } else {
            title
        },
        is_direct,
    })
}

pub fn telegram_update_event(
    update: &Map<String, Value>,
    bot_id: &str,
    chat_id: &str,
    state: &TelegramChatState,
) -> Option<TelegramUpdateEvent> {
    if telegram_removal(update, bot_id, chat_id) {
        return Some(TelegramUpdateEvent::Removed);
    }
    if record(update.get("my_chat_member")).is_some() {
        return None;
    }
    if let Some(query) = record(update.get("callback_query")) {
        return callback_event(query, chat_id, state);
    }
    let message = record(update.get("message"))?;
    let chat = record(message.get("chat"))?;
    if id_string(chat.get("id")) != chat_id {
        return None;
    }
    if let Some(title) = text(message.get("new_chat_title"))
        .map(js_trim)
        .filter(|t| !t.is_empty())
    {
        state.set_title(title);
        return Some(TelegramUpdateEvent::Renamed {
            title: title.to_string(),
        });
    }
    message_event(message, bot_id, chat_id, state)
}

pub fn telegram_removal(update: &Map<String, Value>, bot_id: &str, chat_id: &str) -> bool {
    if let Some(member) = record(update.get("my_chat_member")) {
        let new_member = record(member.get("new_chat_member"));
        let user = new_member.and_then(|m| m.get("user"));
        let status = new_member
            .and_then(|m| m.get("status"))
            .and_then(Value::as_str);
        return record(user).is_some_and(|u| id_string(u.get("id")) == bot_id)
            && matches!(status, Some("left" | "kicked"));
    }
    let Some(message) = record(update.get("message")) else {
        return false;
    };
    let Some(chat) = record(message.get("chat")) else {
        return false;
    };
    if id_string(chat.get("id")) != chat_id {
        return false;
    }
    message.get("migrate_to_chat_id").is_some()
        || record(message.get("left_chat_member")).is_some_and(|m| id_string(m.get("id")) == bot_id)
}

fn message_event(
    message: &Map<String, Value>,
    bot_id: &str,
    chat_id: &str,
    state: &TelegramChatState,
) -> Option<TelegramUpdateEvent> {
    let from = record(message.get("from"))?;
    let message_id_value =
        message_id(message.get("message_id")).filter(|_| is_number(message.get("message_id")))?;
    if from.get("is_bot") == Some(&Value::Bool(true)) {
        return None;
    }
    let author_id = id_string(from.get("id"));
    state.remember_name(&author_id, &person_name(from));
    let raw_text = text(message.get("text"))
        .or_else(|| text(message.get("caption")))
        .unwrap_or("")
        .to_string();
    let entities: Vec<Value> = message
        .get("entities")
        .and_then(Value::as_array)
        .or_else(|| message.get("caption_entities").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    let chat = record(message.get("chat"));
    let is_direct = chat.is_some_and(|c| text(c.get("type")) == Some("private"));
    if START_COMMAND.is_match(js_trim(&raw_text)) {
        return None;
    }
    let thread_key = thread_key_of(message, state);
    state.remember_thread(message_id_value, &thread_key);
    let reply = record(message.get("reply_to_message"));
    let reply_from = reply.and_then(|r| record(r.get("from")));
    let reply_to_bot = reply_from.is_some_and(|f| id_string(f.get("id")) == bot_id);
    let reply_files = reply.map(inbound_files).unwrap_or_default();
    let reply_text = match reply {
        Some(r) => {
            let own = text(r.get("text"))
                .or_else(|| text(r.get("caption")))
                .unwrap_or("");
            if own.is_empty() {
                file_names(&reply_files)
            } else {
                own.to_string()
            }
        }
        None => String::new(),
    };
    if let (Some(reply), Some(reply_from)) = (reply, reply_from)
        && !reply_to_bot
        && let Some(reply_id) =
            message_id(reply.get("message_id")).filter(|_| is_number(reply.get("message_id")))
    {
        let reply_author = id_string(reply_from.get("id"));
        state.remember_name(&reply_author, &person_name(reply_from));
        state.remember_message(TelegramMessage {
            entry: ContextEntry {
                id: reply_id.to_string(),
                author_name: state
                    .name(&reply_author)
                    .unwrap_or_else(|| reply_author.clone()),
                text: reply_text.clone(),
                sent_at: sent_at(reply.get("date")),
                files: (!reply_files.is_empty()).then(|| reply_files.clone()),
            },
            thread_key: thread_key.clone(),
            author_id: reply_author,
        });
    }
    let quoted_text = record(message.get("quote"))
        .and_then(|q| text(q.get("text")))
        .unwrap_or("");
    let reply_to = match (reply, reply_from) {
        (Some(reply), Some(reply_from)) if !quoted_text.is_empty() || !reply_text.is_empty() => {
            let reply_user = id_string(reply_from.get("id"));
            let name = state.name(&reply_user).unwrap_or_else(|| {
                let own = person_name(reply_from);
                if own.is_empty() {
                    reply_user.clone()
                } else {
                    own
                }
            });
            Some(InboundQuote {
                author_name: name,
                text: if quoted_text.is_empty() {
                    reply_text.clone()
                } else {
                    quoted_text.to_string()
                },
                mentioned_user_ids: Vec::new(),
                sent_at: sent_at(reply.get("date")),
                message_id: None,
                files: None,
            })
        }
        _ => None,
    };
    let (clean_text, mentioned) =
        without_mention(&raw_text, &entities, bot_id, &state.bot_username());
    let files = inbound_files(message);
    state.remember_message(TelegramMessage {
        entry: ContextEntry {
            id: message_id_value.to_string(),
            author_name: state.name(&author_id).unwrap_or_else(|| author_id.clone()),
            text: if clean_text.is_empty() {
                file_names(&files)
            } else {
                clean_text.clone()
            },
            sent_at: sent_at(message.get("date")),
            files: (!files.is_empty()).then(|| files.clone()),
        },
        thread_key: thread_key.clone(),
        author_id: author_id.clone(),
    });
    let in_chain = reply.is_some() || message.get("message_thread_id").is_some();
    if !is_direct && !mentioned && !reply_to_bot && !in_chain {
        return None;
    }
    Some(TelegramUpdateEvent::Message(Box::new(InboundMessage {
        dedup_key: format!("{chat_id}:{message_id_value}"),
        platform_channel_id: chat_id.to_string(),
        thread_key: thread_key.clone(),
        target: MessageTarget {
            platform_channel_id: chat_id.to_string(),
            reply_thread_id: Some(format!("{thread_key}:{message_id_value}")),
        },
        platform_message_id: message_id_value.to_string(),
        is_direct,
        requires_link: !is_direct && !mentioned && !reply_to_bot,
        author_id,
        text: clean_text,
        mentioned_user_ids: Vec::new(),
        files,
        author_role_ids: None,
        reply_to,
    })))
}

fn callback_event(
    query: &Map<String, Value>,
    chat_id: &str,
    state: &TelegramChatState,
) -> Option<TelegramUpdateEvent> {
    let callback_query_id = text(query.get("id"))?.to_string();
    let none = |id: &str| {
        Some(TelegramUpdateEvent::Action {
            callback_query_id: id.to_string(),
            action: None,
        })
    };
    let (Some(from), Some(message), Some(data)) = (
        record(query.get("from")),
        record(query.get("message")),
        text(query.get("data")),
    ) else {
        return none(&callback_query_id);
    };
    let Some(message_id_value) =
        message_id(message.get("message_id")).filter(|_| is_number(message.get("message_id")))
    else {
        return none(&callback_query_id);
    };
    let Some(chat) = record(message.get("chat")) else {
        return none(&callback_query_id);
    };
    if id_string(chat.get("id")) != chat_id {
        return none(&callback_query_id);
    }
    let actor_id = id_string(from.get("id"));
    state.remember_name(&actor_id, &person_name(from));
    let target = MessageTarget {
        platform_channel_id: chat_id.to_string(),
        reply_thread_id: Some(format!(
            "{}:{message_id_value}",
            thread_key_of(message, state)
        )),
    };
    let base = |token: &str| ActionBase {
        token: token.to_string(),
        actor_id: actor_id.clone(),
        target: target.clone(),
        platform_message_id: message_id_value.to_string(),
        reply_handle: None,
    };
    let token = |prefix: &str| data.strip_prefix(prefix).filter(|t| !t.is_empty());
    let action = if let Some(t) = token(CALLBACK_ACCEPT) {
        Some(InboundAction::Approval {
            decision: Decision::Accept,
            base: base(t),
        })
    } else if let Some(t) = token(CALLBACK_DECLINE) {
        Some(InboundAction::Approval {
            decision: Decision::Decline,
            base: base(t),
        })
    } else {
        token(CALLBACK_STOP).map(|t| InboundAction::Stop { base: base(t) })
    };
    Some(TelegramUpdateEvent::Action {
        callback_query_id,
        action,
    })
}

fn thread_key_of(message: &Map<String, Value>, state: &TelegramChatState) -> String {
    let empty = Map::new();
    let chat = record(message.get("chat")).unwrap_or(&empty);
    if text(chat.get("type")) == Some("private") {
        return TELEGRAM_DIRECT_THREAD.to_string();
    }
    let thread_id = message.get("message_thread_id").filter(|v| v.is_number());
    if chat.get("is_forum") == Some(&Value::Bool(true)) {
        let topic = if message.get("is_topic_message") == Some(&Value::Bool(true)) {
            thread_id.filter(|v| v.as_f64().is_some_and(|f| f != 0.0))
        } else {
            None
        };
        return format!(
            "t{}",
            topic.map_or_else(|| "0".to_string(), |v| id_string(Some(v)))
        );
    }
    if let Some(id) = thread_id.filter(|v| v.as_f64().is_some_and(|f| f != 0.0)) {
        return id_string(Some(id));
    }
    if let Some(reply) = record(message.get("reply_to_message"))
        && is_number(reply.get("message_id"))
    {
        let reply_id = message_id(reply.get("message_id")).unwrap_or(0);
        return state
            .thread_of(reply_id)
            .unwrap_or_else(|| id_string(reply.get("message_id")));
    }
    id_string(message.get("message_id"))
}

/// `message_thread_id` and `reply_parameters` for a send to this target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Placement {
    pub message_thread_id: Option<i64>,
    pub reply_to_message_id: Option<i64>,
}

fn digits_only(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

pub fn telegram_placement(target: &MessageTarget) -> Placement {
    let raw = target.reply_thread_id.as_deref().unwrap_or("");
    let mut parts = raw.split(':');
    let thread_key = parts.next().unwrap_or("");
    let reply_to = parts.next().unwrap_or("");
    let topic = thread_key
        .strip_prefix('t')
        .map_or(0, |n| n.parse::<i64>().unwrap_or(0));
    let reply_id = if digits_only(reply_to) {
        reply_to.parse::<i64>().unwrap_or(0)
    } else if digits_only(thread_key) {
        thread_key.parse::<i64>().unwrap_or(0)
    } else {
        0
    };
    Placement {
        message_thread_id: (topic > 0).then_some(topic),
        reply_to_message_id: (reply_id > 0).then_some(reply_id),
    }
}

pub fn telegram_thread_key(target: &MessageTarget) -> String {
    target
        .reply_thread_id
        .as_deref()
        .unwrap_or(TELEGRAM_DIRECT_THREAD)
        .split(':')
        .next()
        .unwrap_or(TELEGRAM_DIRECT_THREAD)
        .to_string()
}

/// Removes the mention of the bot from the text (the offsets are UTF-16 units). Returns the text and whether it was mentioned.
fn without_mention(
    text: &str,
    entities: &[Value],
    bot_id: &str,
    bot_username: &str,
) -> (String, bool) {
    let handle = (!bot_username.is_empty()).then(|| format!("@{}", bot_username.to_lowercase()));
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for entity in entities {
        let Some(entity) = entity.as_object() else {
            continue;
        };
        let (Some(offset), Some(length)) = (
            entity
                .get("offset")
                .and_then(Value::as_f64)
                .filter(|n| *n >= 0.0),
            entity
                .get("length")
                .and_then(Value::as_f64)
                .filter(|n| *n >= 0.0),
        ) else {
            continue;
        };
        let (offset, length) = (offset as usize, length as usize);
        let Some(part) = slice_utf16(text, offset, offset + length) else {
            continue;
        };
        let part = part.to_lowercase();
        let kind = entity.get("type").and_then(Value::as_str);
        let bot_mention = kind == Some("mention") && handle.as_deref() == Some(part.as_str());
        let bot_text_mention = kind == Some("text_mention")
            && record(entity.get("user")).is_some_and(|u| id_string(u.get("id")) == bot_id);
        if bot_mention || bot_text_mention {
            cuts.push((offset, length));
        } else if kind == Some("bot_command")
            && let Some(handle) = handle.as_deref()
            && part.ends_with(handle)
        {
            let handle_len = utf16_len(handle);
            cuts.push((offset + length - handle_len, handle_len));
        }
    }
    let mentioned = !cuts.is_empty();
    cuts.sort_by_key(|&(offset, _)| std::cmp::Reverse(offset));
    let mut result = text.to_string();
    for (offset, length) in cuts {
        let total = utf16_len(&result);
        let (Some(head), Some(tail)) = (
            slice_utf16(&result, 0, offset),
            slice_utf16(&result, offset + length, total),
        ) else {
            continue;
        };
        result = format!("{head}{tail}");
    }
    (js_trim(&result).to_string(), mentioned)
}

fn inbound_files(message: &Map<String, Value>) -> Vec<InboundFile> {
    let mut files: Vec<InboundFile> = Vec::new();
    let mut add = |value: Option<&Value>, fallback_name: &str, fallback_type: &str| {
        let Some(item) = record(value) else { return };
        let Some(file_id) = text(item.get("file_id")) else {
            return;
        };
        if files.iter().any(|f| f.id == file_id) {
            return;
        }
        files.push(InboundFile {
            id: file_id.to_string(),
            name: text(item.get("file_name"))
                .filter(|n| !n.is_empty())
                .unwrap_or(fallback_name)
                .to_string(),
            mime_type: text(item.get("mime_type"))
                .unwrap_or(fallback_type)
                .to_string(),
            size: item
                .get("file_size")
                .and_then(Value::as_f64)
                .map_or(0, |n| n as u64),
            url: file_id.to_string(),
            path: None,
        });
    };
    if let Some(photos) = message.get("photo").and_then(Value::as_array) {
        add(
            photos.iter().rfind(|p| p.is_object()),
            "photo.jpg",
            "image/jpeg",
        );
    }
    add(
        message.get("document"),
        "document",
        "application/octet-stream",
    );
    add(message.get("video"), "video.mp4", "video/mp4");
    add(message.get("audio"), "audio.mp3", "audio/mpeg");
    add(message.get("voice"), "voice.ogg", "audio/ogg");
    add(message.get("animation"), "animation.mp4", "video/mp4");
    add(message.get("video_note"), "video-note.mp4", "video/mp4");
    files
}

fn file_names(files: &[InboundFile]) -> String {
    files
        .iter()
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn person_name(value: &Map<String, Value>) -> String {
    let parts: Vec<&str> = ["first_name", "last_name"]
        .iter()
        .filter_map(|k| text(value.get(*k)))
        .collect();
    let name = js_trim(&parts.join(" ")).to_string();
    if !name.is_empty() {
        return name;
    }
    text(value.get("username")).unwrap_or("").to_string()
}

fn sent_at(date: Option<&Value>) -> String {
    let seconds = date
        .and_then(Value::as_f64)
        .unwrap_or_else(|| now_ms() as f64 / 1_000.0);
    iso_from_ms((seconds * 1_000.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn update(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn mention_in_group_becomes_a_message() {
        let state = TelegramChatState::new("Team", "codebot_bot");
        let event = telegram_update_event(
            &update(json!({"update_id": 1, "message": {
                "message_id": 7, "date": 1_700_000_000,
                "chat": {"id": -100, "type": "supergroup"},
                "from": {"id": 5, "first_name": "Ana", "is_bot": false},
                "text": "@codebot_bot hello",
                "entities": [{"type": "mention", "offset": 0, "length": 12}]
            }})),
            "99",
            "-100",
            &state,
        );
        let Some(TelegramUpdateEvent::Message(message)) = event else {
            panic!("expected a message")
        };
        assert_eq!(message.text, "hello");
        assert_eq!(message.thread_key, "7");
        assert_eq!(message.target.reply_thread_id.as_deref(), Some("7:7"));
        assert!(!message.requires_link && !message.is_direct);
        assert_eq!(state.name("5").as_deref(), Some("Ana"));
    }

    #[test]
    fn plain_group_message_is_ignored_but_remembered() {
        let state = TelegramChatState::new("Team", "codebot_bot");
        let event = telegram_update_event(
            &update(json!({"message": {
                "message_id": 8, "date": 1_700_000_000, "chat": {"id": -100, "type": "group"},
                "from": {"id": 5, "first_name": "Ana"}, "text": "just talking"
            }})),
            "99",
            "-100",
            &state,
        );
        assert_eq!(event, None);
        assert_eq!(state.recent(None, 10, &Default::default()).len(), 1);
    }

    #[test]
    fn callback_actions_and_removal() {
        let state = TelegramChatState::new("Team", "bot");
        let event = telegram_update_event(
            &update(
                json!({"callback_query": {"id": "cq", "from": {"id": 5}, "data": "a:tok",
                "message": {"message_id": 3, "chat": {"id": 42, "type": "private"}}}}),
            ),
            "99",
            "42",
            &state,
        );
        let Some(TelegramUpdateEvent::Action {
            callback_query_id,
            action: Some(InboundAction::Approval { decision, base }),
        }) = event
        else {
            panic!("expected an approval")
        };
        assert_eq!(
            (callback_query_id.as_str(), decision, base.token.as_str()),
            ("cq", Decision::Accept, "tok")
        );
        assert_eq!(base.target.reply_thread_id.as_deref(), Some("dm:3"));
        let removed = update(
            json!({"my_chat_member": {"new_chat_member": {"status": "kicked", "user": {"id": 99}}}}),
        );
        assert!(telegram_removal(&removed, "99", "42"));
        assert_eq!(
            telegram_update_event(&removed, "99", "42", &state),
            Some(TelegramUpdateEvent::Removed)
        );
    }

    #[test]
    fn placement_reads_topic_and_reply() {
        let target = |id: &str| MessageTarget {
            platform_channel_id: "1".into(),
            reply_thread_id: Some(id.into()),
        };
        assert_eq!(
            telegram_placement(&target("t5:77")),
            Placement {
                message_thread_id: Some(5),
                reply_to_message_id: Some(77)
            }
        );
        assert_eq!(
            telegram_placement(&target("12")),
            Placement {
                message_thread_id: None,
                reply_to_message_id: Some(12)
            }
        );
        assert_eq!(
            telegram_placement(&target("dm:9")).reply_to_message_id,
            Some(9)
        );
        assert_eq!(telegram_thread_key(&target("t5:77")), "t5");
    }

    #[test]
    fn link_command_needs_a_valid_code() {
        let code = "A".repeat(40);
        let link = telegram_link(&update(
            json!({"message": {"text": format!("/start {code}"),
            "chat": {"id": 7, "type": "private", "first_name": "Bo"}}}),
        ));
        assert_eq!(
            link,
            Some(TelegramLink {
                title: "Bo".into(),
                is_direct: true
            })
        );
        assert_eq!(
            telegram_link(&update(
                json!({"message": {"text": "/start short", "chat": {"id": 7}}})
            )),
            None
        );
    }
}
