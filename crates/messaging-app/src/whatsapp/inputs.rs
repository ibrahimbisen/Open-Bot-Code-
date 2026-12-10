//! The input checks of the WhatsApp channels (src/main/ipc/messaging-inputs.ts) and the WhatsApp values of
//! packages/contracts/src/ipc-messaging.ts they use (`parseWhatsAppPhoneNumber`, `parseWhatsAppRequestCode`,
//! `isWhatsAppSender`). Same order of checks and same texts; a failed check is a plain `Error` there (no reference).
use codebot_messaging::js::{is_js_space, js_trim, utf16_len};
use codebot_messaging::store::SenderKind;
use codebot_whatsapp::app::connect::{LinkMethod, StartLinkInput, WhatsAppSender};
use serde_json::{Map, Value};

use crate::error::{AppError, AppResult};
use crate::inputs::{IDENTIFIER_LIMIT, object, require_string};
use crate::texts::INVALID_REQUEST;

/// `MESSAGING_LIMITS.name`.
pub(crate) const NAME_LIMIT: usize = 256;

fn invalid() -> AppError {
    AppError::invalid(INVALID_REQUEST)
}

fn record(value: &Value) -> AppResult<&Map<String, Value>> {
    object(value).ok_or_else(invalid)
}

fn workspace(input: &Map<String, Value>) -> AppResult<String> {
    require_string(input.get("workspaceId"), "Workspace id", IDENTIFIER_LIMIT)
}

/// The boolean field of a record (`isObject(value) && isBoolean(value[field])`).
fn flag<'a>(value: &'a Value, field: &str) -> AppResult<(bool, &'a Map<String, Value>)> {
    let input = record(value)?;
    let on = input.get(field).and_then(Value::as_bool).ok_or_else(invalid)?;
    Ok((on, input))
}

/// `WHATSAPP_NUMBER`: `^[0-9]{5,20}$`.
pub(crate) fn is_whatsapp_number(value: &str) -> bool {
    (5..=20).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// `WHATSAPP_GROUP`: `^[0-9-]{5,64}@g\.us$`.
pub(crate) fn is_whatsapp_group(value: &str) -> bool {
    value
        .strip_suffix("@g.us")
        .is_some_and(|id| (5..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'))
}

/// `WHATSAPP_CODE`: `^[A-Z0-9]{6}$`.
pub(crate) fn is_whatsapp_code(value: &str) -> bool {
    value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// `isBoundedString(value, maximum)`: a string of at most `maximum` UTF-16 units.
pub(crate) fn bounded_string(value: Option<&Value>, maximum: usize) -> Option<&str> {
    value.and_then(Value::as_str).filter(|text| utf16_len(text) <= maximum)
}

/// `parseWhatsAppPhoneNumber`: the digits of a number written with spaces, brackets, `+` or `-`.
pub(crate) fn parse_whatsapp_phone_number(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let digits: String = text.chars().filter(|&c| !(is_js_space(c) || matches!(c, '(' | ')' | '+' | '-'))).collect();
    is_whatsapp_number(&digits).then_some(digits)
}

/// `parseWhatsAppRequestCode`: trimmed and in capitals (JavaScript's `toUpperCase`: the Unicode mappings).
pub(crate) fn parse_whatsapp_request_code(value: Option<&Value>) -> Option<String> {
    let code = js_trim(value?.as_str()?).to_uppercase();
    is_whatsapp_code(&code).then_some(code)
}

/// `isWhatsAppSender`: the id, kind and name; `readOnly` absent or a boolean.
pub(crate) fn whatsapp_sender(value: &Map<String, Value>) -> Option<(String, SenderKind, String)> {
    let id = value.get("id")?.as_str()?;
    let kind = match value.get("kind").and_then(Value::as_str) {
        Some("contact") if is_whatsapp_number(id) => SenderKind::Contact,
        Some("group") if is_whatsapp_group(id) => SenderKind::Group,
        _ => return None,
    };
    let name = bounded_string(value.get("name"), NAME_LIMIT)?;
    if value.get("readOnly").is_some_and(|read_only| !read_only.is_boolean()) {
        return None;
    }
    Some((id.to_owned(), kind, name.to_owned()))
}

/// `parseStartWhatsAppLinkInput`: a QR code, or a phone code for a number.
pub(crate) fn parse_start_whatsapp_link_input(value: &Value) -> AppResult<StartLinkInput> {
    let input = record(value)?;
    let method = match input.get("method").and_then(Value::as_str) {
        Some("qr") => LinkMethod::Qr,
        Some("code") => LinkMethod::Code,
        _ => return Err(invalid()),
    };
    let own_number = input.get("ownNumber").and_then(Value::as_bool).ok_or_else(invalid)?;
    if method == LinkMethod::Qr {
        return Ok(StartLinkInput { method, phone_number: None, own_number });
    }
    let phone_number = parse_whatsapp_phone_number(input.get("phoneNumber")).ok_or_else(invalid)?;
    Ok(StartLinkInput { method, phone_number: Some(phone_number), own_number })
}

/// `parseWhatsAppSenderInput`: a contact's number is normalized first; an empty name is the id.
pub(crate) fn parse_whatsapp_sender_input(value: &Value) -> AppResult<(String, WhatsAppSender)> {
    let input = record(value)?;
    let sender = match input.get("sender").and_then(Value::as_object) {
        Some(sender) if sender.get("kind").and_then(Value::as_str) == Some("contact") => {
            let mut sender = sender.clone();
            let id = parse_whatsapp_phone_number(sender.get("id")).unwrap_or_default();
            sender.insert("id".to_owned(), Value::String(id));
            whatsapp_sender(&sender)
        }
        Some(sender) => whatsapp_sender(sender),
        None => None,
    };
    let (id, kind, name) = sender.ok_or_else(invalid)?;
    let workspace_id = workspace(input)?;
    let trimmed = js_trim(&name);
    let name = if trimmed.is_empty() { id.clone() } else { trimmed.to_owned() };
    Ok((workspace_id, WhatsAppSender { id, kind, name, read_only: None }))
}

/// `parseRemoveWhatsAppSenderInput`: `{ workspaceId, senderId }`.
pub(crate) fn parse_remove_whatsapp_sender_input(value: &Value) -> AppResult<(String, String)> {
    let input = record(value)?;
    let workspace_id = workspace(input)?;
    Ok((workspace_id, require_string(input.get("senderId"), "Sender id", IDENTIFIER_LIMIT)?))
}

/// `AnswerWhatsAppRequestInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnswerInput {
    pub workspace_id: String,
    pub code: String,
    pub approve: bool,
}

/// `parseAnswerWhatsAppRequestInput`: `approve` first, then the code, then the number.
pub(crate) fn parse_answer_whatsapp_request_input(value: &Value) -> AppResult<AnswerInput> {
    let (approve, input) = flag(value, "approve")?;
    let code = parse_whatsapp_request_code(input.get("code")).ok_or_else(invalid)?;
    Ok(AnswerInput { workspace_id: workspace(input)?, code, approve })
}

/// `parseSetWhatsAppOwnNumberInput`, `parseSetWhatsAppWorkingMessageInput`, `parseSetWhatsAppStatusReactionsInput`:
/// the boolean `field` first, then the number.
pub(crate) fn parse_whatsapp_flag_input(value: &Value, field: &str) -> AppResult<(String, bool)> {
    let (on, input) = flag(value, field)?;
    Ok((workspace(input)?, on))
}

/// `SetWhatsAppSenderReadOnlyInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadOnlyInput {
    pub workspace_id: String,
    pub sender_id: String,
    pub read_only: bool,
}

/// `parseSetWhatsAppSenderReadOnlyInput`: `readOnly` first, then the number, then the sender.
pub(crate) fn parse_set_whatsapp_sender_read_only_input(value: &Value) -> AppResult<ReadOnlyInput> {
    let (read_only, input) = flag(value, "readOnly")?;
    let workspace_id = workspace(input)?;
    let sender_id = require_string(input.get("senderId"), "Sender id", IDENTIFIER_LIMIT)?;
    Ok(ReadOnlyInput { workspace_id, sender_id, read_only })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn phone_numbers_lose_their_signs() {
        let parse = |value: Value| parse_whatsapp_phone_number(Some(&value));
        assert_eq!(parse(json!("+1 (555) 000-1111")), Some("15550001111".to_owned()));
        assert_eq!(parse(json!("\u{feff}1555\u{3000}0001111\u{2028}")), Some("15550001111".to_owned()));
        // NEL is white space for Rust but not for JavaScript's `\s`.
        assert_eq!(parse(json!("1555\u{85}0001111")), None);
        assert_eq!(parse(json!("1234")), None);
        assert_eq!(parse(json!("1".repeat(21))), None);
        assert_eq!(parse(json!("١٢٣٤٥")), None);
        assert_eq!(parse(json!(15550001111_u64)), None);
    }

    #[test]
    fn request_codes_are_trimmed_and_in_capitals() {
        let parse = |value: Value| parse_whatsapp_request_code(Some(&value));
        assert_eq!(parse(json!(" abc123 ")), Some("ABC123".to_owned()));
        // `toUpperCase` maps the dotless i and the long s to ASCII letters.
        assert_eq!(parse(json!("ıſ1234")), Some("IS1234".to_owned()));
        assert_eq!(parse(json!("abc-12")), None);
        assert_eq!(parse(json!("ABC1234")), None);
    }

    #[test]
    fn groups_and_senders() {
        assert!(is_whatsapp_group("120363000000000001@g.us"));
        assert!(is_whatsapp_group("12-34@g.us"));
        assert!(!is_whatsapp_group("1234@g.us"));
        assert!(!is_whatsapp_group(&format!("{}@g.us", "1".repeat(65))));
        let sender = json!({ "id": "15550001111", "kind": "contact", "name": "x".repeat(256), "readOnly": false });
        assert!(whatsapp_sender(sender.as_object().unwrap()).is_some());
        let sender = json!({ "id": "15550001111", "kind": "contact", "name": "x".repeat(257) });
        assert!(whatsapp_sender(sender.as_object().unwrap()).is_none());
        let sender = json!({ "id": "15550001111", "kind": "contact", "name": "A", "readOnly": null });
        assert!(whatsapp_sender(sender.as_object().unwrap()).is_none());
    }
}
