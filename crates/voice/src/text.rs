//! The English source texts (`sourceText(key)`) that the voice services show. `data/text.json` comes from the real
//! catalog (`bun crates/voice/tools/gen-data.ts`); a test compares it with the catalog files.
use std::collections::BTreeMap;
use std::sync::LazyLock;

static TEXTS: LazyLock<BTreeMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("data/text.json")).expect("voice text data"));

/// `sourceText(key)`. A key that is not in the data gives the key itself, as `sourceText` does.
pub fn text(key: &str) -> String {
    match TEXTS.get(key) {
        Some(text) => text.clone(),
        None => {
            debug_assert!(false, "no voice text for {key}");
            key.to_owned()
        }
    }
}

/// `sourceText(key, values)`: each `{name}` that has a value is replaced; other placeholders stay.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_like_interpolate() {
        assert_eq!(interpolate("a {provider} b", &[("provider", "x")]), "a x b");
        assert_eq!(interpolate("a {other} b", &[("provider", "x")]), "a {other} b");
        assert_eq!(interpolate("{a}{b}", &[("a", "1"), ("b", "2")]), "12");
        assert_eq!(interpolate("{ x } {", &[("x", "1")]), "{ x } {");
        assert_eq!(interpolate("{reason}", &[("reason", "$& {reason}")]), "$& {reason}");
    }

    fn catalog_texts() -> BTreeMap<String, String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/i18n/src/messages/en/error");
        let pattern = regex::Regex::new(r#""([a-zA-Z0-9_.]+)":\s*"((?:[^"\\]|\\.)*)""#).expect("regex");
        let mut texts = BTreeMap::new();
        for entry in std::fs::read_dir(root).expect("error catalog") {
            let source = std::fs::read_to_string(entry.expect("entry").path()).expect("catalog file");
            for found in pattern.captures_iter(&source) {
                let value: String = serde_json::from_str(&format!("\"{}\"", &found[2])).expect("json string");
                texts.insert(found[1].to_owned(), value);
            }
        }
        texts
    }

    #[test]
    fn the_texts_are_the_catalog_texts() {
        let catalog = catalog_texts();
        for (key, value) in TEXTS.iter() {
            assert_eq!(catalog.get(key), Some(value), "{key} differs from the catalog; run tools/gen-data.ts");
        }
        for key in catalog.keys().filter(|key| key.starts_with("error.voice.")) {
            assert!(TEXTS.contains_key(key), "{key} is missing; run tools/gen-data.ts");
        }
    }
}
