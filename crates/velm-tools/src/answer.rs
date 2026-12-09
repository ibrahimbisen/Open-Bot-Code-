//! What a tool call answers, in the shape every CodeBot tool answers: `{ success, contentItems: [{ type: "inputText",
//! text }] }`, where `text` is JSON. Success carries the result object; failure carries `{ error }` (with optional
//! number details first), exactly like `codeBotToolResult` and `codeBotToolFailure` in
//! `src/backend/agent/routine-tools.ts`, so the TypeScript router and the Rust router pass it through unchanged.

use serde_json::{Map, Value, json};

/// A failure the agent reads: plain sentences that say what went wrong and what to do next.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub message: String,
    /// Number details, written before `error` (`codeBotToolFailure(message, details)`).
    pub details: Map<String, Value>,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), details: Map::new() }
    }

    pub fn with_detail(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.details.insert(key.to_owned(), value.into());
        self
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

pub type Outcome<T> = Result<T, Failure>;

/// `codeBotToolResult(value)`.
pub fn success(value: &Value) -> Value {
    json!({ "success": true, "contentItems": [{ "type": "inputText", "text": value.to_string() }] })
}

/// `codeBotToolFailure(message, details)`.
pub fn failure(failure: &Failure) -> Value {
    let mut body = failure.details.clone();
    body.insert("error".to_owned(), Value::String(failure.message.clone()));
    json!({ "success": false, "contentItems": [{ "type": "inputText", "text": Value::Object(body).to_string() }] })
}

/// Either answer, from a tool's result.
pub fn answer(result: Outcome<Value>) -> Value {
    match result {
        Ok(value) => success(&value),
        Err(error) => failure(&error),
    }
}

/// The text of an answer (its one content item), for tests and logs.
pub fn answer_text(answer: &Value) -> &str {
    answer["contentItems"][0]["text"].as_str().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_and_failure_have_the_typescript_shape() {
        let ok = success(&json!({ "id": "a" }));
        assert_eq!(ok, json!({ "success": true, "contentItems": [{ "type": "inputText", "text": "{\"id\":\"a\"}" }] }));
        let bad = failure(&Failure::new("No.").with_detail("limit", 3));
        assert_eq!(bad["success"], false);
        assert_eq!(answer_text(&bad), "{\"limit\":3,\"error\":\"No.\"}");
    }
}
