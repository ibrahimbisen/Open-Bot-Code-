//! The result checks of the MCP SDK (zod 4 schemas of `@modelcontextprotocol/sdk/types.js`): a value either parses
//! (unknown keys dropped, defaults filled, the keys of the schema first) or fails with a `ZodError` whose text is zod's
//! (`JSON.stringify(issues, null, 2)`), the text that the probe shows for a server that answers out of shape.
use crate::Failure;
use serde_json::{Map, Value, json};

/// A schema.
#[derive(Debug, Clone)]
pub enum Schema {
    String,
    Number,
    /// `z.number().int()`.
    Int,
    /// `z.number().min(min).max(max)`.
    NumberIn(f64, f64),
    Boolean,
    Unknown,
    /// `z.custom(v => v !== null && typeof v === "object")`.
    AssertObject,
    /// `Base64Schema` (a string that `atob` reads).
    Base64,
    Literal(&'static str),
    Enum(&'static [&'static str]),
    Object { fields: Vec<(&'static str, Schema)>, loose: bool },
    Array(Box<Schema>),
    /// `z.record(z.string(), value)`.
    Record(Box<Schema>),
    Optional(Box<Schema>),
    Default(Box<Schema>, Value),
    Union(Vec<Schema>),
}

impl Schema {
    pub fn optional(self) -> Self {
        Schema::Optional(Box::new(self))
    }

    pub fn array(self) -> Self {
        Schema::Array(Box::new(self))
    }

    pub fn object(fields: Vec<(&'static str, Schema)>) -> Self {
        Schema::Object { fields, loose: false }
    }

    pub fn loose(fields: Vec<(&'static str, Schema)>) -> Self {
        Schema::Object { fields, loose: true }
    }
}

/// zod's `parsedType`: the type name in the texts.
fn received(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

fn invalid_type(expected: &str, value: Option<&Value>) -> Value {
    json!({
        "expected": expected,
        "code": "invalid_type",
        "path": [],
        "message": format!("Invalid input: expected {expected}, received {}", received(value)),
    })
}

/// Puts `key` in front of the path of each issue.
fn prefixed(issues: Vec<Value>, key: Value) -> Vec<Value> {
    issues
        .into_iter()
        .map(|mut issue| {
            if let Some(path) = issue.get_mut("path").and_then(Value::as_array_mut) {
                path.insert(0, key.clone());
            }
            issue
        })
        .collect()
}

/// `atob(value)` succeeds: base64 letters, `=` only at the end, whitespace ignored, a length that is not 1 mod 4.
fn reads_as_base64(value: &str) -> bool {
    let cleaned: String = value.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')).collect();
    let trimmed = if cleaned.len().is_multiple_of(4) {
        cleaned.strip_suffix("==").or_else(|| cleaned.strip_suffix('=')).unwrap_or(&cleaned)
    } else {
        &cleaned
    };
    trimmed.len() % 4 != 1 && trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

/// Parses `value` (`None` is `undefined`): the output (`None` stays undefined) or the issues, paths relative to it.
pub fn parse(schema: &Schema, value: Option<&Value>) -> Result<Option<Value>, Vec<Value>> {
    match schema {
        Schema::Unknown => Ok(value.cloned()),
        Schema::Optional(inner) => match value {
            None => Ok(None),
            Some(_) => parse(inner, value),
        },
        Schema::Default(inner, fallback) => match value {
            None => Ok(Some(fallback.clone())),
            Some(_) => parse(inner, value),
        },
        Schema::String => match value {
            Some(Value::String(_)) => Ok(value.cloned()),
            _ => Err(vec![invalid_type("string", value)]),
        },
        Schema::Number => match value {
            Some(Value::Number(_)) => Ok(value.cloned()),
            _ => Err(vec![invalid_type("number", value)]),
        },
        Schema::Int => match value {
            Some(Value::Number(number)) => {
                let whole = number.as_i64().is_some()
                    || number.as_u64().is_some()
                    || number.as_f64().is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0);
                if whole {
                    Ok(value.cloned())
                } else {
                    Err(vec![json!({
                        "expected": "int",
                        "format": "safeint",
                        "code": "invalid_type",
                        "path": [],
                        "message": "Invalid input: expected int, received number",
                    })])
                }
            }
            _ => Err(vec![invalid_type("number", value)]),
        },
        Schema::NumberIn(min, max) => match value.and_then(Value::as_f64) {
            Some(number) if number < *min => Err(vec![json!({
                "origin": "number",
                "code": "too_small",
                "minimum": min,
                "inclusive": true,
                "path": [],
                "message": format!("Too small: expected number to be >={}", crate::js::number_text(*min)),
            })]),
            Some(number) if number > *max => Err(vec![json!({
                "origin": "number",
                "code": "too_big",
                "maximum": max,
                "inclusive": true,
                "path": [],
                "message": format!("Too big: expected number to be <={}", crate::js::number_text(*max)),
            })]),
            Some(_) => Ok(value.cloned()),
            None => Err(vec![invalid_type("number", value)]),
        },
        Schema::Boolean => match value {
            Some(Value::Bool(_)) => Ok(value.cloned()),
            _ => Err(vec![invalid_type("boolean", value)]),
        },
        Schema::AssertObject => match value {
            Some(Value::Object(_) | Value::Array(_)) => Ok(value.cloned()),
            _ => Err(vec![json!({ "code": "custom", "path": [], "message": "Invalid input" })]),
        },
        Schema::Base64 => match value {
            Some(Value::String(text)) if reads_as_base64(text) => Ok(value.cloned()),
            Some(Value::String(_)) => {
                Err(vec![json!({ "code": "custom", "path": [], "message": "Invalid Base64 string" })])
            }
            _ => Err(vec![invalid_type("string", value)]),
        },
        Schema::Literal(expected) => match value {
            Some(Value::String(text)) if text == expected => Ok(value.cloned()),
            _ => Err(vec![json!({
                "code": "invalid_value",
                "values": [expected],
                "path": [],
                "message": format!("Invalid input: expected {}", serde_json::to_string(expected).unwrap_or_default()),
            })]),
        },
        Schema::Enum(options) => match value {
            Some(Value::String(text)) if options.contains(&text.as_str()) => Ok(value.cloned()),
            _ => {
                let shown: Vec<String> = options.iter().map(|option| serde_json::to_string(option).unwrap_or_default()).collect();
                Err(vec![json!({
                    "code": "invalid_value",
                    "values": options,
                    "path": [],
                    "message": format!("Invalid option: expected one of {}", shown.join("|")),
                })])
            }
        },
        Schema::Array(item) => {
            let Some(Value::Array(items)) = value else {
                return Err(vec![invalid_type("array", value)]);
            };
            let mut out = Vec::with_capacity(items.len());
            let mut issues = Vec::new();
            for (index, entry) in items.iter().enumerate() {
                match parse(item, Some(entry)) {
                    Ok(parsed) => out.push(parsed.unwrap_or(Value::Null)),
                    Err(found) => issues.extend(prefixed(found, json!(index))),
                }
            }
            if issues.is_empty() { Ok(Some(Value::Array(out))) } else { Err(issues) }
        }
        Schema::Record(entry_schema) => {
            let Some(Value::Object(entries)) = value else {
                return Err(vec![invalid_type("record", value)]);
            };
            let mut out = Map::new();
            let mut issues = Vec::new();
            for (key, entry) in entries {
                match parse(entry_schema, Some(entry)) {
                    Ok(Some(parsed)) => {
                        out.insert(key.clone(), parsed);
                    }
                    Ok(None) => {}
                    Err(found) => issues.extend(prefixed(found, json!(key))),
                }
            }
            if issues.is_empty() { Ok(Some(Value::Object(out))) } else { Err(issues) }
        }
        Schema::Object { fields, loose } => {
            let Some(Value::Object(entries)) = value else {
                return Err(vec![invalid_type("object", value)]);
            };
            let mut out = Map::new();
            let mut issues = Vec::new();
            for (key, field) in fields {
                match parse(field, entries.get(*key)) {
                    Ok(Some(parsed)) => {
                        out.insert((*key).to_owned(), parsed);
                    }
                    Ok(None) => {}
                    Err(found) => issues.extend(prefixed(found, json!(key))),
                }
            }
            if *loose {
                for (key, entry) in entries {
                    if !fields.iter().any(|(name, _)| name == key) {
                        out.insert(key.clone(), entry.clone());
                    }
                }
            }
            if issues.is_empty() { Ok(Some(Value::Object(out))) } else { Err(issues) }
        }
        Schema::Union(options) => {
            let mut errors = Vec::new();
            for option in options {
                match parse(option, value) {
                    Ok(parsed) => return Ok(parsed),
                    Err(found) => errors.push(Value::Array(found)),
                }
            }
            Err(vec![json!({ "code": "invalid_union", "errors": errors, "path": [], "message": "Invalid input" })])
        }
    }
}

/// `schema.parse(value)` as the SDK runs it: the output, or the `ZodError`.
pub fn check(schema: &Schema, value: &Value) -> Result<Value, Failure> {
    match parse(schema, Some(value)) {
        Ok(parsed) => Ok(parsed.unwrap_or(Value::Null)),
        Err(issues) => Err(zod_error(&issues)),
    }
}

/// The `ZodError` of a list of issues.
pub fn zod_error(issues: &[Value]) -> Failure {
    let text = serde_json::to_string_pretty(&Value::Array(issues.to_vec())).unwrap_or_default();
    Failure::of("ZodError", "ZodError", text)
}

/// `RequestMetaSchema` (loose).
fn meta() -> Schema {
    Schema::loose(vec![
        ("progressToken", Schema::Union(vec![Schema::String, Schema::Int]).optional()),
        ("io.modelcontextprotocol/related-task", Schema::object(vec![("taskId", Schema::String)]).optional()),
    ])
}

fn icons() -> Schema {
    Schema::object(vec![
        ("src", Schema::String),
        ("mimeType", Schema::String.optional()),
        ("sizes", Schema::String.array().optional()),
        ("theme", Schema::Enum(&["light", "dark"]).optional()),
    ])
    .array()
    .optional()
}

/// `ImplementationSchema`.
fn implementation() -> Schema {
    Schema::object(vec![
        ("name", Schema::String),
        ("title", Schema::String.optional()),
        ("icons", icons()),
        ("version", Schema::String),
        ("websiteUrl", Schema::String.optional()),
        ("description", Schema::String.optional()),
    ])
}

/// `ServerCapabilitiesSchema`.
fn server_capabilities() -> Schema {
    let listed = |extra: Vec<(&'static str, Schema)>| {
        let mut fields = extra;
        fields.push(("listChanged", Schema::Boolean.optional()));
        Schema::object(fields).optional()
    };
    Schema::object(vec![
        ("experimental", Schema::Record(Box::new(Schema::AssertObject)).optional()),
        ("logging", Schema::AssertObject.optional()),
        ("completions", Schema::AssertObject.optional()),
        ("prompts", listed(vec![])),
        ("resources", listed(vec![("subscribe", Schema::Boolean.optional())])),
        ("tools", listed(vec![])),
        (
            "tasks",
            Schema::loose(vec![
                ("list", Schema::AssertObject.optional()),
                ("cancel", Schema::AssertObject.optional()),
                (
                    "requests",
                    Schema::loose(vec![("tools", Schema::loose(vec![("call", Schema::AssertObject.optional())]).optional())])
                        .optional(),
                ),
            ])
            .optional(),
        ),
        ("extensions", Schema::Record(Box::new(Schema::AssertObject)).optional()),
    ])
}

/// `InitializeResultSchema`.
pub fn initialize_result() -> Schema {
    Schema::loose(vec![
        ("_meta", meta().optional()),
        ("protocolVersion", Schema::String),
        ("capabilities", server_capabilities()),
        ("serverInfo", implementation()),
        ("instructions", Schema::String.optional()),
    ])
}

/// `LISTED_TOOLS_PAGE` of the probe.
pub fn listed_tools_page() -> Schema {
    Schema::object(vec![
        ("tools", Schema::object(vec![("name", Schema::String)]).array()),
        ("nextCursor", Schema::String.optional()),
    ])
}

fn annotations() -> Schema {
    Schema::object(vec![
        ("audience", Schema::Enum(&["user", "assistant"]).array().optional()),
        ("priority", Schema::NumberIn(0.0, 1.0).optional()),
        ("lastModified", Schema::String.optional()),
    ])
    .optional()
}

fn record_meta() -> Schema {
    Schema::Record(Box::new(Schema::Unknown)).optional()
}

/// `ContentBlockSchema`.
fn content_block() -> Schema {
    let resource_contents = |field: &'static str, schema: Schema| {
        Schema::object(vec![
            ("uri", Schema::String),
            ("mimeType", Schema::String.optional()),
            ("_meta", record_meta()),
            (field, schema),
        ])
    };
    Schema::Union(vec![
        Schema::object(vec![
            ("type", Schema::Literal("text")),
            ("text", Schema::String),
            ("annotations", annotations()),
            ("_meta", record_meta()),
        ]),
        Schema::object(vec![
            ("type", Schema::Literal("image")),
            ("data", Schema::Base64),
            ("mimeType", Schema::String),
            ("annotations", annotations()),
            ("_meta", record_meta()),
        ]),
        Schema::object(vec![
            ("type", Schema::Literal("audio")),
            ("data", Schema::Base64),
            ("mimeType", Schema::String),
            ("annotations", annotations()),
            ("_meta", record_meta()),
        ]),
        Schema::object(vec![
            ("name", Schema::String),
            ("title", Schema::String.optional()),
            ("icons", icons()),
            ("uri", Schema::String),
            ("description", Schema::String.optional()),
            ("mimeType", Schema::String.optional()),
            ("annotations", annotations()),
            ("size", Schema::Number.optional()),
            ("_meta", record_meta()),
            ("type", Schema::Literal("resource_link")),
        ]),
        Schema::object(vec![
            ("type", Schema::Literal("resource")),
            (
                "resource",
                Schema::Union(vec![resource_contents("text", Schema::String), resource_contents("blob", Schema::Base64)]),
            ),
            ("annotations", annotations()),
            ("_meta", record_meta()),
        ]),
    ])
}

/// `CallToolResultSchema`.
pub fn call_tool_result() -> Schema {
    Schema::loose(vec![
        ("_meta", meta().optional()),
        ("content", Schema::Default(Box::new(content_block().array()), json!([]))),
        ("structuredContent", Schema::Record(Box::new(Schema::Unknown)).optional()),
        ("isError", Schema::Boolean.optional()),
    ])
}

/// `JSONRPCMessageSchema`: whether a message is a request, a notification, a result or an error.
pub fn is_jsonrpc_message(message: &Value) -> bool {
    let Some(object) = message.as_object() else { return false };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return false;
    }
    let id_ok = |id: Option<&Value>| match id {
        Some(Value::String(_)) => true,
        Some(Value::Number(number)) => number.as_i64().is_some() || number.as_f64().is_some_and(|n| n.fract() == 0.0),
        _ => false,
    };
    let params_ok = match object.get("params") {
        None => true,
        Some(params) => params.is_object(),
    };
    let method = object.get("method").map(Value::is_string);
    if method == Some(true) {
        return params_ok;
    }
    if id_ok(object.get("id")) && object.get("result").is_some_and(Value::is_object) {
        return true;
    }
    object.get("error").and_then(Value::as_object).is_some_and(|error| {
        let code_ok = error.get("code").and_then(Value::as_f64).is_some_and(|code| code.fract() == 0.0);
        let id_ok = object.get("id").is_none_or(|id| id_ok(Some(id)));
        code_ok && error.get("message").is_some_and(Value::is_string) && id_ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_match_zod() {
        let missing = check(&listed_tools_page(), &json!({})).expect_err("no tools");
        assert_eq!(
            missing.message,
            "[\n  {\n    \"expected\": \"array\",\n    \"code\": \"invalid_type\",\n    \"path\": [\n      \"tools\"\n    ],\n    \"message\": \"Invalid input: expected array, received undefined\"\n  }\n]"
        );
        let union = check(&call_tool_result(), &json!({ "content": [{ "type": "text" }] })).expect_err("bad block");
        let issues: Value = serde_json::from_str(&union.message).expect("issues");
        assert_eq!(issues[0]["code"], "invalid_union");
        assert_eq!(issues[0]["path"], json!(["content", 0]));
        assert_eq!(issues[0]["errors"].as_array().map(Vec::len), Some(5));
        assert_eq!(issues[0]["errors"][4][1]["errors"][0][0]["message"], "Invalid input: expected object, received undefined");
    }

    #[test]
    fn outputs_drop_unknown_keys() {
        let parsed = check(
            &call_tool_result(),
            &json!({ "content": [{ "type": "text", "text": "hi", "extra": 1 }], "x": 1 }),
        )
        .expect("parses");
        assert_eq!(parsed, json!({ "content": [{ "type": "text", "text": "hi" }], "x": 1 }));
        let init = check(
            &initialize_result(),
            &json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {}, "extra": 1 }, "serverInfo": { "name": "s", "version": "1", "x": 2 }, "other": 5 }),
        )
        .expect("parses");
        assert_eq!(
            serde_json::to_string(&init).expect("text"),
            r#"{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"s","version":"1"},"other":5}"#
        );
        assert_eq!(check(&call_tool_result(), &json!({})).expect("parses"), json!({ "content": [] }));
    }

    #[test]
    fn messages() {
        assert!(is_jsonrpc_message(&json!({ "jsonrpc": "2.0", "id": 1, "result": {} })));
        assert!(is_jsonrpc_message(&json!({ "jsonrpc": "2.0", "method": "ping", "id": "a" })));
        assert!(!is_jsonrpc_message(&json!({ "jsonrpc": "2.0" })));
        assert!(reads_as_base64("aGk="));
        assert!(!reads_as_base64("a"));
    }
}
