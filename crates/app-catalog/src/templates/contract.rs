//! The agent template contract: `agent-template-links.ts`, `ipc-agent-templates.ts` (snapshot, detail, card) and the
//! payload decoders of `agent-template-handlers.ts`.
use serde_json::{Map, Value, json};

use crate::agent_text::{source_text, text};
use crate::error::ChannelError;
use crate::js::{IDENTIFIER_LIMIT, js_trim};
use crate::marketplace::contract::{is_avatar_hue, is_avatar_seed, require_string};

/// `CODEBOT_AGENT_TEMPLATE_ORIGIN`.
pub const SHARE_ORIGIN: &str = "https://codebot.example";
/// `CODEBOT_AGENT_TEMPLATE_PATH_PREFIX`.
const PATH_PREFIX: &str = "/agents/";
/// `AGENT_TEMPLATE_CARD`.
const CARD_WIDTH: u32 = 1200;
const CARD_HEIGHT: u32 = 630;
const CARD_MAX_BYTES: usize = 1_500_000;

/// `isAgentTemplateId(value)`: `/^[A-Za-z0-9_-]{22}$/`.
pub fn is_template_id(value: &str) -> bool {
    value.len() == 22 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `isAgentTemplateShareOrigin(origin)`.
pub fn is_share_origin(origin: &str) -> bool {
    if origin == SHARE_ORIGIN {
        return true;
    }
    let Ok(url) = url::Url::parse(origin) else { return false };
    url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        && url.origin().ascii_serialization() == origin
}

/// `agentTemplateShareOrigin(apiOrigin)`.
pub fn share_origin(api_origin: &str) -> String {
    if api_origin != SHARE_ORIGIN && is_share_origin(api_origin) { api_origin.to_owned() } else { SHARE_ORIGIN.to_owned() }
}

/// `createAgentTemplateShareUrl(id, origin)`.
pub fn share_url(id: &str, origin: &str) -> Result<String, ChannelError> {
    if !is_template_id(id) {
        return Err(ChannelError::plain("The CodeBot agent link is invalid."));
    }
    if !is_share_origin(origin) {
        return Err(ChannelError::plain("The CodeBot agent link origin is invalid."));
    }
    Ok(format!("{origin}{PATH_PREFIX}{id}"))
}

/// `isAgentTemplateCardPng(bytes)`: a 1200 x 630 PNG of 24 bytes to 1.5 MB.
pub fn is_card_png(bytes: &[u8]) -> bool {
    const SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || bytes.len() > CARD_MAX_BYTES || bytes[..8] != SIGNATURE {
        return false;
    }
    let word = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    &bytes[12..16] == b"IHDR" && word(16) == CARD_WIDTH && word(20) == CARD_HEIGHT
}

/// `PublishAgentTemplateInput`.
pub struct Publication {
    pub agent_id: String,
    pub card: Option<Vec<u8>>,
}

/// `parsePublishAgentTemplate(input)`.
pub fn parse_publication(value: Option<&Value>) -> Result<Publication, ChannelError> {
    let Some(Value::Object(input)) = value else { return Err(ChannelError::plain("Invalid agent publication.")) };
    let card = match input.get("card") {
        Some(Value::Null) => None,
        other => match crate::bytes::decode(other) {
            Some(bytes) if is_card_png(&bytes) => Some(bytes),
            _ => return Err(ChannelError::plain(text("error.marketplace.shareCardInvalid"))),
        },
    };
    let agent_id = require_string(input.get("agentId"), "agentId", IDENTIFIER_LIMIT)?;
    Ok(Publication { agent_id, card })
}

/// `InstallAgentTemplateInput`.
pub struct Installation {
    pub template_id: String,
    pub timezone: String,
    pub expected_updated_at: String,
}

/// `parseInstallAgentTemplate(input)`.
pub fn parse_installation(value: Option<&Value>) -> Result<Installation, ChannelError> {
    let Some(Value::Object(input)) = value else { return Err(ChannelError::plain("Invalid agent installation.")) };
    Ok(Installation {
        template_id: require_string(input.get("templateId"), "templateId", IDENTIFIER_LIMIT)?,
        timezone: require_string(input.get("timezone"), "timezone", 255)?,
        expected_updated_at: require_string(input.get("expectedUpdatedAt"), "expectedUpdatedAt", 64)?,
    })
}

fn picked(value: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    for key in keys {
        if let Some(found) = value.get(*key) {
            out.insert((*key).to_owned(), found.clone());
        }
    }
    out
}

fn trimmed(value: &Value, key: &str) -> Value {
    value.get(key).and_then(Value::as_str).map_or(Value::Null, |text| json!(js_trim(text)))
}

/// `toAgentTemplateSnapshot(value)`: the known fields, the texts trimmed.
pub fn to_snapshot(value: &Value) -> Value {
    let skills: Vec<Value> = value
        .get("skills")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|skill| {
            if skill.get("kind").and_then(Value::as_str) == Some("marketplace") {
                let mut out = Map::new();
                out.insert("kind".to_owned(), json!("marketplace"));
                out.extend(picked(skill, &["skillId", "versionId", "slug", "name", "version"]));
                Value::Object(out)
            } else {
                let mut out = Map::new();
                out.insert("kind".to_owned(), json!("embedded"));
                out.extend(picked(skill, &["slug", "name", "markdown"]));
                Value::Object(out)
            }
        })
        .collect();
    let routines: Vec<Value> = value
        .get("routines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|routine| Value::Object(picked(routine, &["name", "instruction", "active", "schedule"])))
        .collect();
    let mut snapshot = Map::new();
    snapshot.insert("name".to_owned(), trimmed(value, "name"));
    snapshot.insert("title".to_owned(), trimmed(value, "title"));
    snapshot.insert("description".to_owned(), trimmed(value, "description"));
    snapshot.extend(picked(value, &["avatarSeed", "avatarHue"]));
    snapshot.insert("skills".to_owned(), Value::Array(skills));
    snapshot.insert("routines".to_owned(), Value::Array(routines));
    Value::Object(snapshot)
}

/// `isAgentTemplateDetail(value) && isAgentTemplateId(value.id)`.
fn is_detail(value: &Value) -> bool {
    let card = value.get("cardUrl");
    codebot_catalog::agents::is_template_snapshot(value)
        && value.get("id").and_then(Value::as_str).is_some_and(is_template_id)
        && value.get("avatarUrl").is_some_and(|url| url.is_null() || url.is_string())
        && (card.is_none() || card.is_some_and(|url| url.is_null() || url.is_string()))
        && value.get("creatorName").is_some_and(Value::is_string)
        && value.get("updatedAt").is_some_and(Value::is_string)
}

/// `decodeAgentTemplateDetail(value)`.
pub fn decode_detail(value: &Value) -> Result<Value, String> {
    if !is_detail(value) {
        return Err("Invalid agent template.".to_owned());
    }
    let Value::Object(mut detail) = to_snapshot(value) else { return Err("Invalid agent template.".to_owned()) };
    detail.extend(picked(value, &["id", "creatorName", "updatedAt", "avatarUrl"]));
    Ok(Value::Object(detail))
}

/// `isOwnedTemplate(value)` and `decodeOwnedTemplate(value)`.
pub fn decode_owned(value: &Value) -> Result<Value, String> {
    let id = value.get("id").and_then(Value::as_str);
    let valid = value.is_object()
        && id.is_some_and(is_template_id)
        && value.get("sourceAgentId").is_some_and(Value::is_string)
        && value.get("updatedAt").is_some_and(Value::is_string);
    if !valid {
        return Err("Invalid agent template response.".to_owned());
    }
    Ok(Value::Object(picked(value, &["id", "sourceAgentId", "updatedAt"])))
}

/// `decodeOwnedTemplates(value)`.
pub fn decode_owned_list(value: &Value) -> Result<Value, String> {
    let Some(items) = value.as_array() else { return Err("Invalid agent template list.".to_owned()) };
    items.iter().map(decode_owned).collect::<Result<Vec<_>, _>>().map(Value::Array)
}

/// `decodeDeleted(value)`.
pub fn decode_deleted(value: &Value) -> Result<Value, String> {
    if value.get("deleted") == Some(&Value::Bool(true)) {
        Ok(json!({ "deleted": true }))
    } else {
        Err("Invalid agent template response.".to_owned())
    }
}

/// `INPUT_LIMITS` and `AGENT_TEMPLATE_LIMITS` of the problem texts.
const AGENT_NAME: &str = "80";
const AGENT_TITLE: &str = "120";
const AGENT_DESCRIPTION: &str = "2000";
const TEMPLATE_SKILLS: &str = "32";
const TEMPLATE_EMBEDDED_SKILLS: &str = "10";
const AGENT_ROUTINES: &str = "64";
const ROUTINE_NAME: &str = "80";

/// `snapshotProblemText(problem)`.
pub fn problem_text(problem: &codebot_catalog::agents::SnapshotProblem) -> String {
    use codebot_catalog::agents::SnapshotProblem;
    match problem {
        SnapshotProblem::Name => source_text("error.marketplace.templateName", &[("count", AGENT_NAME)]),
        SnapshotProblem::Title => source_text("error.marketplace.templateRole", &[("count", AGENT_TITLE)]),
        SnapshotProblem::NoInstructions => text("error.marketplace.templateNoInstructions"),
        SnapshotProblem::Instructions => {
            source_text("error.marketplace.templateInstructions", &[("count", AGENT_DESCRIPTION)])
        }
        SnapshotProblem::Avatar => text("error.marketplace.templateAvatar"),
        SnapshotProblem::Skills => source_text("error.marketplace.templateSkills", &[("count", TEMPLATE_SKILLS)]),
        SnapshotProblem::LocalSkills => {
            source_text("error.marketplace.templateLocalSkills", &[("count", TEMPLATE_EMBEDDED_SKILLS)])
        }
        SnapshotProblem::Skill { name } => source_text("error.marketplace.templateSkill", &[("name", name)]),
        SnapshotProblem::Routines => source_text("error.marketplace.templateRoutines", &[("count", AGENT_ROUTINES)]),
        SnapshotProblem::Routine { name } => {
            let fallback = text("error.marketplace.templateRoutineNoName");
            let name = if name.is_empty() { fallback.as_str() } else { name.as_str() };
            source_text("error.marketplace.templateRoutine", &[("name", name), ("count", ROUTINE_NAME)])
        }
        SnapshotProblem::TooLarge => text("error.marketplace.templateTooLarge"),
    }
}

/// `agentTemplateSecretFields(snapshot)`: the text of each field with the message for a secret in it.
pub fn secret_fields(snapshot: &Value) -> Vec<(String, String)> {
    let text_of = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut fields = vec![
        (text("error.marketplace.secretInName"), text_of(snapshot, "name")),
        (text("error.marketplace.secretInTitle"), text_of(snapshot, "title")),
        (text("error.marketplace.secretInInstructions"), text_of(snapshot, "description")),
    ];
    for routine in snapshot.get("routines").and_then(Value::as_array).into_iter().flatten() {
        let name = text_of(routine, "name");
        let message = source_text("error.marketplace.secretInRoutine", &[("name", &name)]);
        fields.push((message.clone(), name));
        fields.push((message, text_of(routine, "instruction")));
    }
    for skill in snapshot.get("skills").and_then(Value::as_array).into_iter().flatten() {
        if skill.get("kind").and_then(Value::as_str) == Some("embedded") {
            let message = source_text("error.marketplace.secretInSkill", &[("name", &text_of(skill, "name"))]);
            fields.push((message, text_of(skill, "markdown")));
        }
    }
    fields
}

/// `assertNoSecrets(snapshot)` with `containsSecret` of `@codebot/logging`: the process registry, so the built-in
/// patterns and every secret value the app registered (RP-021).
pub fn assert_no_secrets(snapshot: &Value) -> Result<(), ChannelError> {
    match secret_fields(snapshot).into_iter().find(|(_, field)| codebot_runtime::redaction::contains_secret(field)) {
        Some((message, _)) => Err(ChannelError::plain(message)),
        None => Ok(()),
    }
}

/// `isAvatarSeed` and `isAvatarHue` as the snapshot checks use them.
pub fn valid_avatar(value: &Value) -> bool {
    is_avatar_seed(value.get("avatarSeed"))
        && value.get("avatarHue").is_some_and(|hue| hue.is_null() || is_avatar_hue(Some(hue)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_cards_follow_the_contract() {
        assert!(is_template_id("abcdefghijABCDEFGHIJ_-"));
        assert!(!is_template_id("abc"));
        assert_eq!(share_origin("http://127.0.0.1:3000"), "http://127.0.0.1:3000");
        assert_eq!(share_origin("https://api.example.test"), SHARE_ORIGIN);
        assert_eq!(share_origin("http://localhost:3000/x"), SHARE_ORIGIN);
        assert_eq!(
            share_url("abcdefghijABCDEFGHIJ_-", SHARE_ORIGIN).unwrap(),
            "https://codebot.example/agents/abcdefghijABCDEFGHIJ_-"
        );
        let mut card = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        card.extend_from_slice(b"IHDR");
        card.extend_from_slice(&1200u32.to_be_bytes());
        card.extend_from_slice(&630u32.to_be_bytes());
        assert!(is_card_png(&card));
        card[23] = 0;
        assert!(!is_card_png(&card));
        assert_eq!(
            parse_publication(Some(&json!({ "agentId": "a" }))).err().map(|error| error.message),
            Some(text("error.marketplace.shareCardInvalid"))
        );
        assert_eq!(parse_publication(Some(&json!({ "agentId": "a", "card": null }))).unwrap().agent_id, "a");
    }

    #[test]
    fn a_snapshot_keeps_known_fields_trimmed() {
        let snapshot = to_snapshot(&json!({ "name": " A ", "title": "", "description": " d", "avatarSeed": "s",
            "avatarHue": null, "x": 1, "skills": [{ "kind": "embedded", "slug": "s", "name": "n", "markdown": "m",
            "y": 2 }], "routines": [] }));
        assert_eq!(snapshot, json!({ "name": "A", "title": "", "description": "d", "avatarSeed": "s", "avatarHue": null,
            "skills": [{ "kind": "embedded", "slug": "s", "name": "n", "markdown": "m" }], "routines": [] }));
    }
}
