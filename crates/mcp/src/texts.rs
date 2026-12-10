//! `sourceText` of `packages/i18n/src/source-text.ts` for the MCP texts.
//!
//! `source_texts.json` holds the English texts whose key names MCP. `tools/gen-source-texts.ts` makes it from
//! `packages/i18n/src/messages/en/source.ts`. Run `bun crates/mcp/tools/gen-source-texts.ts` after a change of the
//! catalog.
use serde_json::{Map, Value};
use std::sync::OnceLock;

fn catalog() -> &'static Map<String, Value> {
    static CATALOG: OnceLock<Map<String, Value>> = OnceLock::new();
    CATALOG.get_or_init(|| serde_json::from_str(include_str!("source_texts.json")).unwrap_or_default())
}

/// A placeholder value: `String(value)` of a string or a number.
#[derive(Debug, Clone, PartialEq)]
pub enum Param<'a> {
    Text(&'a str),
    Number(f64),
}

impl Param<'_> {
    fn render(&self) -> String {
        match self {
            Param::Text(text) => (*text).to_owned(),
            Param::Number(number) => js_number(*number),
        }
    }
}

impl<'a> From<&'a str> for Param<'a> {
    fn from(value: &'a str) -> Self {
        Param::Text(value)
    }
}

impl<'a> From<&'a String> for Param<'a> {
    fn from(value: &'a String) -> Self {
        Param::Text(value.as_str())
    }
}

impl From<f64> for Param<'_> {
    fn from(value: f64) -> Self {
        Param::Number(value)
    }
}

impl From<u16> for Param<'_> {
    fn from(value: u16) -> Self {
        Param::Number(f64::from(value))
    }
}

impl From<u64> for Param<'_> {
    fn from(value: u64) -> Self {
        Param::Number(value as f64)
    }
}

/// `String(number)` for the numbers that texts carry (integers and plain decimals).
pub fn js_number(number: f64) -> String {
    if number.is_nan() {
        return "NaN".to_owned();
    }
    if number.is_infinite() {
        return if number > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if number == number.trunc() && number.abs() < 1e21 {
        return format!("{}", number as i128);
    }
    format!("{number}")
}

/// `sourceText(key)`.
pub fn text(key: &str) -> String {
    text_with(key, &[])
}

/// `sourceText(key, params)`: a plural message picks its form by `count`, then every `{name}` with a value is
/// replaced in one pass.
pub fn text_with(key: &str, params: &[(&str, Param<'_>)]) -> String {
    let Some(message) = catalog().get(key) else {
        return key.to_owned();
    };
    let template = match message {
        Value::String(text) => text.clone(),
        Value::Object(forms) => {
            let count = params
                .iter()
                .find(|(name, _)| *name == "count")
                .and_then(|(_, value)| match value {
                    Param::Number(number) => Some(*number),
                    Param::Text(_) => None,
                })
                .unwrap_or(0.0);
            let form = if count.abs() == 1.0 { "one" } else { "other" };
            forms.get(form).or_else(|| forms.get("other")).and_then(Value::as_str).unwrap_or_default().to_owned()
        }
        _ => return key.to_owned(),
    };
    if params.is_empty() {
        return template;
    }
    interpolate(&template, params)
}

fn interpolate(template: &str, params: &[(&str, Param<'_>)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            let name = &after[..name_len];
            match params.iter().find(|(key, _)| *key == name) {
                Some((_, value)) => out.push_str(&value.render()),
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_texts() {
        assert_eq!(
            text_with("error.backend.mcpCommandNotFound", &[("command", "npx".into())]),
            text("error.backend.mcpCommandNotFound").replace("{command}", "npx")
        );
        assert_eq!(text("no.such.key"), "no.such.key");
    }
}
