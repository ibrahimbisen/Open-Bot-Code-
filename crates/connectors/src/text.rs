use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::LazyLock;

static TEXTS: LazyLock<BTreeMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("data/text.json")).expect("connector text data"));

pub fn text(key: &str) -> String {
    match TEXTS.get(key) {
        Some(text) => text.clone(),
        None => {
            debug_assert!(false, "no connector text for {key}");
            key.to_owned()
        }
    }
}

pub fn text_with(key: &str, values: &[(&str, &str)]) -> String {
    interpolate(&text(key), values)
}

fn interpolate(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            let name = &after[..name_len];
            match values.iter().find(|(key, _)| *key == name) {
                Some((_, value)) => out.push_str(value),
                None => out.push_str(&rest[open..open + name_len + 2]),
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

pub fn is_fixed_error_text(message: &str) -> bool {
    TEXTS.iter().any(|(key, text)| key.starts_with("error.") && text == message)
}

pub fn keys() -> Vec<String> {
    TEXTS.keys().cloned().collect()
}

pub fn all() -> Value {
    serde_json::to_value(&*TEXTS).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_like_interpolate() {
        assert_eq!(interpolate("a {detail} b", &[("detail", "x")]), "a x b");
        assert_eq!(interpolate("a {other} b", &[("detail", "x")]), "a {other} b");
        assert_eq!(interpolate("{a}{b}", &[("a", "1"), ("b", "2")]), "12");
        assert_eq!(interpolate("{ x } {", &[("x", "1")]), "{ x } {");
        assert_eq!(interpolate("{detail}", &[("detail", "$& {detail}")]), "$& {detail}");
    }

    fn catalog_texts() -> BTreeMap<String, String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/i18n/src/messages/en");
        let mut files = vec![root.join("dialog.ts")];
        for entry in std::fs::read_dir(root.join("error")).expect("error catalog") {
            files.push(entry.expect("entry").path());
        }
        let pattern = regex::Regex::new(r#""([a-zA-Z0-9_.]+)":\s*"((?:[^"\\]|\\.)*)""#).expect("regex");
        let mut texts = BTreeMap::new();
        for file in files {
            let source = std::fs::read_to_string(&file).expect("catalog file");
            for found in pattern.captures_iter(&source) {
                let value: String = serde_json::from_str(&format!("\"{}\"", &found[2])).expect("json string");
                texts.insert(found[1].to_owned(), value);
            }
        }
        texts
    }

    #[test]
    fn the_data_is_the_catalog() {
        let catalog = catalog_texts();
        for key in keys() {
            assert_eq!(catalog.get(&key), Some(&text(&key)), "{key}: run `bun crates/connectors/tools/gen-text.ts`");
        }
        for (key, _) in catalog.iter().filter(|(key, _)| key.starts_with("error.vault.") || key.starts_with("error.connector.")) {
            assert!(TEXTS.contains_key(key), "{key} is missing: run `bun crates/connectors/tools/gen-text.ts`");
        }
    }
}
