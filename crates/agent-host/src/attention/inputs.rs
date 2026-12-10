//! The payload decoders of the attention channels, with Electron's error texts: `parsePromptResponse`,
//! `parseApprovalResponse`, `parseReadPendingApprovalInput`, `parseBrowserTakeoverResponse`
//! (`src/main/ipc/agent-inputs.ts`) and `parseLocalBrowserSecretResponse` (`packages/contracts/src/ipc-browser-secret.ts`).
//!
//! A request id crosses as JSON: a number that JavaScript reads as an integer (`3.0`) is kept as the integer, so the
//! registry finds the request by the same key as the TypeScript `Map` does.
use crate::error::{AgentError, AgentResult};
use crate::request::IDENTIFIER_LIMIT;
use crate::texts::text;
use codebot_runtime::attention_approvals::takeovers::SecretResponse;
use codebot_runtime::js_text::utf16_len;
use serde_json::{Map, Number, Value};

/// `INPUT_LIMITS.promptQuestions`.
const PROMPT_QUESTIONS: usize = 32;
/// `INPUT_LIMITS.promptAnswersPerQuestion`.
const PROMPT_ANSWERS_PER_QUESTION: usize = 32;
/// `INPUT_LIMITS.promptAnswerText`.
const PROMPT_ANSWER_TEXT: usize = 100_000;
/// `INPUT_LIMITS.promptAnswersTotalText`.
const PROMPT_ANSWERS_TOTAL_TEXT: usize = 100_000;
/// The length limit of a typed secret (`parseBrowserSecretResponse`).
const SECRET_TEXT: usize = 4096;
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

fn invalid(message: &str) -> AgentError {
    AgentError::invalid(message)
}

/// The number as JavaScript has it.
fn number_value(number: &Number) -> f64 {
    number.as_f64().unwrap_or(f64::NAN)
}

/// `Number.isSafeInteger`.
fn safe_integer(number: &Number) -> bool {
    let value = number_value(number);
    value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER
}

/// A request id as the TypeScript `Map` keys it: an integral number becomes the integer (`3.0` and `-0` are `3` and
/// `0` in JavaScript).
pub fn request_key(value: &Value) -> Value {
    match value {
        Value::Number(number) if number.as_i64().is_none() && number.as_u64().is_none() => {
            let float = number_value(number);
            if float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER {
                #[allow(clippy::cast_possible_truncation)]
                return Value::from(float as i64);
            }
            value.clone()
        }
        other => other.clone(),
    }
}

/// `isString(id) && 0 < id.length <= 128` or `isNumber(id) && Number.isSafeInteger(id)`, else `message`.
fn safe_request_id(value: Option<&Value>, message: &str) -> AgentResult<Value> {
    match value {
        Some(Value::String(id)) if !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT => Ok(Value::String(id.clone())),
        Some(Value::Number(number)) if safe_integer(number) => Ok(request_key(&Value::Number(number.clone()))),
        _ => Err(invalid(message)),
    }
}

/// Array-index keys first in ascending order, then the others in insertion order (`Object.entries`).
pub fn js_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let index = |key: &str| -> Option<u64> {
        let canonical = !key.is_empty()
            && key.len() <= 10
            && key.bytes().all(|b| b.is_ascii_digit())
            && (key.len() == 1 || !key.starts_with('0'));
        canonical.then(|| key.parse::<u64>().ok().filter(|n| *n <= 4_294_967_294)).flatten()
    };
    let mut indices: Vec<(u64, (&String, &Value))> =
        map.iter().filter_map(|(key, value)| index(key).map(|n| (n, (key, value)))).collect();
    indices.sort_by_key(|(n, _)| *n);
    indices.into_iter().map(|(_, entry)| entry).chain(map.iter().filter(|(key, _)| index(key).is_none())).collect()
}

/// `RespondToPromptInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptResponse {
    pub request_id: Value,
    /// `Record<string, string[]>`, in the order of `Object.entries`.
    pub answers: Value,
}

/// `parsePromptResponse(value)`.
pub fn parse_prompt_response(value: &Value) -> AgentResult<PromptResponse> {
    const INVALID: &str = "Invalid prompt response.";
    let Some(object) = value.as_object() else {
        return Err(invalid(INVALID));
    };
    if !matches!(object.get("requestId"), Some(Value::String(_) | Value::Number(_))) {
        return Err(invalid(INVALID));
    }
    let request_id = safe_request_id(object.get("requestId"), INVALID)?;
    let Some(answers) = object.get("answers").and_then(Value::as_object) else {
        return Err(invalid("Prompt answers are required."));
    };
    let entries = js_entries(answers);
    if entries.len() > PROMPT_QUESTIONS {
        return Err(invalid("Too many prompt answers."));
    }
    let mut decoded = Map::new();
    let mut total = 0usize;
    for (key, answer) in entries {
        let items = answer.as_array().filter(|items| {
            items.len() <= PROMPT_ANSWERS_PER_QUESTION
                && items.iter().all(|item| item.as_str().is_some_and(|text| utf16_len(text) <= PROMPT_ANSWER_TEXT))
        });
        let Some(items) = items.filter(|_| utf16_len(key) <= IDENTIFIER_LIMIT) else {
            return Err(invalid("Invalid prompt answer."));
        };
        total += items.iter().filter_map(Value::as_str).map(utf16_len).sum::<usize>();
        if total > PROMPT_ANSWERS_TOTAL_TEXT {
            return Err(invalid(&text("error.agent.promptAnswersTooLong")));
        }
        decoded.insert(key.clone(), answer.clone());
    }
    Ok(PromptResponse { request_id, answers: Value::Object(decoded) })
}

/// `ReadPendingApprovalInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPendingApproval {
    pub agent_id: String,
    pub request_id: Value,
}

/// `parseReadPendingApprovalInput(value)`: a finite number is enough here (not a safe integer).
pub fn parse_read_pending_approval(value: &Value) -> AgentResult<ReadPendingApproval> {
    const INVALID: &str = "Invalid pending approval request.";
    let object = value.as_object().ok_or_else(|| invalid(INVALID))?;
    let agent_id = object
        .get("agentId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT)
        .ok_or_else(|| invalid(INVALID))?;
    let request_id = match object.get("requestId") {
        Some(Value::String(id)) if !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT => Value::String(id.clone()),
        Some(number @ Value::Number(_)) => request_key(number),
        _ => return Err(invalid(INVALID)),
    };
    Ok(ReadPendingApproval { agent_id: agent_id.to_string(), request_id })
}

/// `RespondToApprovalInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalResponse {
    pub request_id: Value,
    /// `accept` or `decline`.
    pub decision: String,
}

/// `parseApprovalResponse(value)`.
pub fn parse_approval_response(value: &Value) -> AgentResult<ApprovalResponse> {
    const INVALID: &str = "Invalid approval response.";
    let object = value.as_object().ok_or_else(|| invalid(INVALID))?;
    if !matches!(object.get("requestId"), Some(Value::String(_) | Value::Number(_))) {
        return Err(invalid(INVALID));
    }
    let request_id = safe_request_id(object.get("requestId"), INVALID)?;
    match object.get("decision").and_then(Value::as_str) {
        Some(decision @ ("accept" | "decline")) => Ok(ApprovalResponse { request_id, decision: decision.to_string() }),
        _ => Err(invalid("Invalid approval decision.")),
    }
}

/// `RespondToBrowserTakeoverInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct TakeoverResponse {
    pub request_id: Value,
    /// `complete` or `cancel`.
    pub decision: String,
}

/// `parseBrowserTakeoverResponse(value)`.
pub fn parse_browser_takeover_response(value: &Value) -> AgentResult<TakeoverResponse> {
    const INVALID: &str = "Invalid browser takeover response.";
    let object = value.as_object().ok_or_else(|| invalid(INVALID))?;
    let request_id = safe_request_id(object.get("requestId"), INVALID)?;
    match object.get("decision").and_then(Value::as_str) {
        Some(decision @ ("complete" | "cancel")) => Ok(TakeoverResponse { request_id, decision: decision.to_string() }),
        _ => Err(invalid(INVALID)),
    }
}

/// `parseLocalBrowserSecretResponse(value)` (`parseBrowserSecretResponse` with the local `saveToVault: true`). A
/// request id is `isRequestId`: any number, or an identifier.
pub fn parse_local_browser_secret_response(value: &Value) -> AgentResult<SecretResponse> {
    const INVALID: &str = "Invalid secure authentication response.";
    let object = value.as_object().ok_or_else(|| invalid(INVALID))?;
    let request_id = match object.get("requestId") {
        Some(number @ Value::Number(_)) => request_key(number),
        Some(Value::String(id)) if !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT => Value::String(id.clone()),
        _ => return Err(invalid(INVALID)),
    };
    let agent_id = object
        .get("agentId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && utf16_len(id) <= IDENTIFIER_LIMIT)
        .ok_or_else(|| invalid(INVALID))?
        .to_string();
    let decision = object.get("decision").and_then(Value::as_str);
    let mut parsed = match decision {
        Some(kind @ ("cancel" | "takeover")) => SecretResponse {
            request_id,
            agent_id,
            decision: kind.to_string(),
            secret: String::new(),
            save_to_vault: false,
        },
        Some("submit") => {
            let secret = object
                .get("secret")
                .and_then(Value::as_str)
                .filter(|secret| !secret.is_empty() && utf16_len(secret) <= SECRET_TEXT)
                .ok_or_else(|| invalid(INVALID))?;
            SecretResponse { request_id, agent_id, decision: "submit".into(), secret: secret.to_string(), save_to_vault: false }
        }
        _ => return Err(invalid(INVALID)),
    };
    // `value.saveToVault === undefined`: JSON has no `undefined`, so only a missing key keeps the plain answer.
    match object.get("saveToVault") {
        None => {}
        Some(Value::Bool(true)) if parsed.decision == "submit" => parsed.save_to_vault = true,
        Some(_) => return Err(invalid(INVALID)),
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prompt_responses() {
        let parsed = parse_prompt_response(&json!({ "requestId": 3.0, "answers": { "b": ["x"], "1": [], "0": ["y"] } })).unwrap();
        assert_eq!(parsed.request_id, json!(3));
        assert_eq!(serde_json::to_string(&parsed.answers).unwrap(), r#"{"0":["y"],"1":[],"b":["x"]}"#);
        let error = |value: Value| parse_prompt_response(&value).unwrap_err().message;
        assert_eq!(error(json!([])), "Invalid prompt response.");
        assert_eq!(error(json!({ "requestId": 1.5, "answers": {} })), "Invalid prompt response.");
        assert_eq!(error(json!({ "requestId": "", "answers": {} })), "Invalid prompt response.");
        assert_eq!(error(json!({ "requestId": 9_007_199_254_740_992_u64, "answers": {} })), "Invalid prompt response.");
        assert_eq!(error(json!({ "requestId": "r" })), "Prompt answers are required.");
        assert_eq!(error(json!({ "requestId": "r", "answers": [] })), "Prompt answers are required.");
        assert_eq!(error(json!({ "requestId": "r", "answers": { "q": [1] } })), "Invalid prompt answer.");
        let long = "a".repeat(60_000);
        assert_eq!(error(json!({ "requestId": "r", "answers": { "q": [long.clone()], "p": [long] } })), "Prompt answers are too long.");
    }

    #[test]
    fn approvals_takeovers_and_reads() {
        assert_eq!(parse_approval_response(&json!({ "requestId": "a", "decision": "cancel" })).unwrap_err().message, "Invalid approval decision.");
        assert_eq!(parse_approval_response(&json!({ "requestId": 7, "decision": "accept" })).unwrap().request_id, json!(7));
        assert_eq!(parse_browser_takeover_response(&json!({ "requestId": 7, "decision": "accept" })).unwrap_err().message, "Invalid browser takeover response.");
        assert_eq!(parse_read_pending_approval(&json!({ "agentId": "a", "requestId": 1.5 })).unwrap().request_id, json!(1.5));
        assert_eq!(parse_read_pending_approval(&json!({ "agentId": "", "requestId": 1 })).unwrap_err().message, "Invalid pending approval request.");
    }

    #[test]
    fn browser_secrets() {
        let submit = parse_local_browser_secret_response(&json!({ "requestId": 1, "agentId": "a", "decision": "submit", "secret": "pw", "saveToVault": true })).unwrap();
        assert!(submit.save_to_vault);
        let error = |value: Value| parse_local_browser_secret_response(&value).unwrap_err().message;
        assert_eq!(error(json!({ "requestId": 1, "agentId": "a", "decision": "cancel", "saveToVault": true })), "Invalid secure authentication response.");
        assert_eq!(error(json!({ "requestId": 1, "agentId": "a", "decision": "submit", "secret": "" })), "Invalid secure authentication response.");
        assert_eq!(error(json!({ "requestId": 1, "agentId": "a", "decision": "submit", "secret": "x", "saveToVault": false })), "Invalid secure authentication response.");
        assert_eq!(parse_local_browser_secret_response(&json!({ "requestId": 1.5, "agentId": "a", "decision": "takeover" })).unwrap().request_id, json!(1.5));
    }
}
