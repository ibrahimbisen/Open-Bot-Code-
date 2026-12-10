//! Version helpers: `@codebot/contracts/cli-version` (`isVersion`, `olderVersion`, `compareReleases`) and the version
//! parsers of `src/backend/cli.ts`.
use crate::failure::Failure;
use crate::texts;
use regex::Regex;
use std::cmp::Ordering;
use std::sync::OnceLock;

fn pattern(cell: &'static OnceLock<Regex>, source: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(source).expect("version pattern"))
}

/// `isVersion(value)`.
pub fn is_version(value: &str) -> bool {
    static VERSION: OnceLock<Regex> = OnceLock::new();
    pattern(&VERSION, r"^[0-9]+\.[0-9]+\.[0-9]+(?:(?:-[0-9]{2}-[0-9]{2}-[0-9]{2})?-[0-9a-f]{7,40})?$").is_match(value)
}

/// `olderVersion(installed, target)`.
pub fn older_version(installed: &str, target: &str) -> bool {
    is_version(installed) && is_version(target) && compare_releases(installed, target) == Ordering::Less
}

/// `compareReleases(a, b)`: the release part (build hash removed, `-` as `.`) compared with `localeCompare(..., "en",
/// { numeric: true })`.
pub fn compare_releases(a: &str, b: &str) -> Ordering {
    static HASH: OnceLock<Regex> = OnceLock::new();
    let hash = pattern(&HASH, r"-[0-9a-f]{7,40}$");
    let release = |version: &str| hash.replace(version, "").replace('-', ".");
    locale_compare_numeric(&release(a), &release(b))
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    Number(&'a str),
    Character(char),
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < text.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < text.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            tokens.push(Token::Number(&text[start..index]));
        } else {
            let character = text[index..].chars().next().unwrap_or_default();
            tokens.push(Token::Character(character));
            index += character.len_utf8();
        }
    }
    tokens
}

fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

const PUNCTUATION_ORDER: &str = "\t\n\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

fn primary_class(character: char) -> (u8, u32) {
    if let Some(position) = PUNCTUATION_ORDER.find(character) {
        return (0, position as u32);
    }
    if character.is_alphabetic() {
        let lower = character.to_lowercase().next().unwrap_or(character);
        return (2, lower as u32);
    }
    if character.is_whitespace() || character.is_ascii_punctuation() {
        return (0, 1000 + character as u32);
    }
    (3, character as u32)
}

/// `String.prototype.localeCompare` with `{ numeric: true }` in English: digit runs by value, punctuation before
/// digits before letters, letters without case first, then lower case before upper case.
pub fn locale_compare_numeric(a: &str, b: &str) -> Ordering {
    let left = tokens(a);
    let right = tokens(b);
    for (one, other) in left.iter().zip(right.iter()) {
        let order = match (one, other) {
            (Token::Number(x), Token::Number(y)) => compare_numbers(x, y),
            (Token::Number(_), Token::Character(c)) => {
                if primary_class(*c).0 == 0 { Ordering::Greater } else { Ordering::Less }
            }
            (Token::Character(c), Token::Number(_)) => {
                if primary_class(*c).0 == 0 { Ordering::Less } else { Ordering::Greater }
            }
            (Token::Character(x), Token::Character(y)) => primary_class(*x).cmp(&primary_class(*y)),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    let length = left.len().cmp(&right.len());
    if length != Ordering::Equal {
        return length;
    }
    for (one, other) in left.iter().zip(right.iter()) {
        if let (Token::Character(x), Token::Character(y)) = (one, other)
            && x != y
        {
            return x.is_uppercase().cmp(&y.is_uppercase());
        }
    }
    Ordering::Equal
}

/// `Number(text)` printed again: leading zeros removed.
fn js_number_text(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() { "0".to_owned() } else { trimmed.to_owned() }
}

fn three_numbers(captures: &regex::Captures<'_>) -> String {
    format!("{}.{}.{}", js_number_text(&captures[1]), js_number_text(&captures[2]), js_number_text(&captures[3]))
}

/// A version text that a CLI printed could not be read (`CodexCliError` with code `invalid`).
fn unreadable(key: &str) -> Failure {
    Failure { reference: Some("code/invalid".to_owned()), ..Failure::text(key) }
}

fn unreadable_native(provider: &str) -> Failure {
    Failure {
        reference: Some("code/invalid".to_owned()),
        ..Failure::text_with("error.provider.nativeVersionUnreadable", &[texts::provider_param(provider)])
    }
}

pub fn parse_codex_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)(?:codex-cli\s+)?([0-9]+)\.([0-9]+)\.([0-9]+)")
        .captures(output)
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.codexVersionUnreadable"))
}

pub fn parse_claude_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)([0-9]+)\.([0-9]+)\.([0-9]+)(?:\s+\(Claude Code\))?")
        .captures(output)
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.claudeVersionUnreadable"))
}

pub fn parse_grok_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)(?:grok(?:-cli)?\s+)?v?([0-9]+)\.([0-9]+)\.([0-9]+)")
        .captures(output)
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.grokVersionUnreadable"))
}

pub fn parse_opencode_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)^(?:opencode\s+)?v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+][0-9A-Za-z_.-]+)?$")
        .captures(js_trim(output))
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.opencodeVersionUnreadable"))
}

pub fn parse_cline_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)^(?:cline\s+)?v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+][0-9A-Za-z_.-]+)?$")
        .captures(js_trim(output))
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.clineVersionUnreadable"))
}

pub fn parse_kimi_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?i)^(?:kimi,?\s+version\s+)?v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+.][0-9A-Za-z_.-]+)?$")
        .captures(js_trim(output))
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.kimiVersionUnreadable"))
}

pub fn parse_bun_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"^v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+][0-9A-Za-z_.-]+)?$")
        .captures(js_trim(output))
        .map(|c| three_numbers(&c))
        .ok_or_else(|| unreadable("error.provider.bunVersionUnreadable"))
}

pub fn parse_cursor_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    let version = js_trim(output);
    if pattern(&P, r"^[0-9]{4}\.[0-9]{2}\.[0-9]{2}(?:-[0-9]{2}-[0-9]{2}-[0-9]{2})?-[0-9a-f]{7,40}$").is_match(version) {
        Ok(version.to_owned())
    } else {
        Err(unreadable("error.provider.cursorVersionUnreadable"))
    }
}

/// `parseCursorManifestVersion(manifest)`: the `version` of the JSON manifest.
pub fn parse_cursor_manifest_version(manifest: &str) -> Result<String, Failure> {
    let version = serde_json::from_str::<serde_json::Value>(manifest)
        .ok()
        .and_then(|value| value.as_object().and_then(|object| object.get("version")).and_then(|v| v.as_str()).map(str::to_owned));
    match version {
        Some(version) => parse_cursor_version(&version),
        None => Err(unreadable("error.provider.cursorVersionUnreadable")),
    }
}

pub fn parse_pi_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?:^|\s)v?([0-9]+\.[0-9]+\.[0-9]+)(?:[-+][0-9A-Za-z_.-]+)?(?:\s|$)")
        .captures(js_trim(output))
        .map(|c| c[1].to_owned())
        .ok_or_else(|| unreadable_native("Pi"))
}

pub fn parse_muse_version(output: &str) -> Result<String, Failure> {
    static R: OnceLock<Regex> = OnceLock::new();
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&R, r"(?-u:\b)[0-9]+\.[0-9]+\.[0-9]+-R[0-9]+(?:\.[0-9]+)?(?-u:\b)")
        .find(output)
        .or_else(|| pattern(&P, r"(?-u:\b)[0-9]+\.[0-9]+\.[0-9]+(?-u:\b)").find(output))
        .map(|found| found.as_str().to_owned())
        .ok_or_else(|| unreadable_native("Muse"))
}

fn named_or_plain(output: &str, named: &Regex, provider: &str) -> Result<String, Failure> {
    static PLAIN: OnceLock<Regex> = OnceLock::new();
    if let Some(captures) = named.captures(output) {
        return Ok(captures[1].to_owned());
    }
    pattern(&PLAIN, r"(?-u:\b)[0-9]+\.[0-9]+\.[0-9]+(?-u:\b)")
        .find(output)
        .map(|found| found.as_str().to_owned())
        .ok_or_else(|| unreadable_native(provider))
}

pub fn parse_devin_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    named_or_plain(output, pattern(&P, r"(?i)(?-u:\b)devin[ \t]+v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)"), "Devin")
}

pub fn parse_copilot_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    named_or_plain(output, pattern(&P, r"(?i)(?-u:\b)Copilot CLI[ \t]+v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)"), "GitHub Copilot")
}

pub fn parse_mistral_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    named_or_plain(output, pattern(&P, r"(?i)(?-u:\b)vibe-acp[ \t]+v?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)"), "Mistral Vibe")
}

pub fn parse_antigravity_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"^\s*([0-9]+\.[0-9]+\.[0-9]+)\s*$")
        .captures(output)
        .map(|c| c[1].to_owned())
        .ok_or_else(|| unreadable("error.provider.antigravityVersionUnreadable"))
}

pub fn parse_hermes_version(output: &str) -> Result<String, Failure> {
    static P: OnceLock<Regex> = OnceLock::new();
    pattern(&P, r"(?m)^(?:Hermes Agent v)?([0-9]+\.[0-9]+\.[0-9]+)(?-u:\b)")
        .captures(output)
        .map(|c| c[1].to_owned())
        .ok_or_else(|| unreadable("error.provider.hermesVersionUnreadable"))
}

/// `isMinimumVersion(version, minimum)` of cli.ts.
pub fn is_minimum_version(version: &str, minimum: &[u64]) -> bool {
    let parts: Vec<Option<f64>> = version.split('.').map(|part| js_number(part)).collect();
    for (index, required) in minimum.iter().enumerate() {
        let Some(Some(part)) = parts.get(index) else { continue };
        let required = *required as f64;
        if *part > required {
            return true;
        }
        if *part < required {
            return false;
        }
    }
    true
}

/// JavaScript `Number(text)` for a part of a version: `None` is `NaN`.
fn js_number(text: &str) -> Option<f64> {
    let trimmed = js_trim(text);
    if trimmed.is_empty() {
        return Some(0.0);
    }
    trimmed.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// JavaScript `String.prototype.trim`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_compare_by_number() {
        assert!(older_version("0.156.0", "0.157.0"));
        assert!(older_version("1.2.9", "1.2.10"));
        assert!(!older_version("1.2.10", "1.2.9"));
        assert!(!older_version("1.0.0-R12", "1.0.1"));
        assert!(older_version("2025.08.25-ab12cd3", "2025.09.01-ab12cd4"));
        assert!(older_version("2025.08.25-01-02-03-ab12cd3", "2025.08.25-04-02-03-ab12cd3"));
        assert_eq!(compare_releases("1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(compare_releases("1.2", "1.2.3"), Ordering::Less);
    }

    #[test]
    fn parsers_read_cli_output() {
        assert_eq!(parse_codex_version("codex-cli 0.157.0\n").unwrap(), "0.157.0");
        assert_eq!(parse_claude_version("2.1.300 (Claude Code)").unwrap(), "2.1.300");
        assert_eq!(parse_opencode_version("  v1.04.2-beta\n").unwrap(), "1.4.2");
        assert!(parse_opencode_version("opencode 1.2").is_err());
        assert_eq!(parse_kimi_version("kimi, version 1.52.0").unwrap(), "1.52.0");
        assert_eq!(parse_pi_version("pi v1.2.3").unwrap(), "1.2.3");
        assert_eq!(parse_muse_version("muse 0.4.1-R12.3 build").unwrap(), "0.4.1-R12.3");
        assert_eq!(parse_copilot_version("GitHub Copilot CLI 1.0.4.\n").unwrap(), "1.0.4");
        assert_eq!(parse_hermes_version("log\nHermes Agent v0.22.7 (x)").unwrap(), "0.22.7");
        assert_eq!(parse_cursor_manifest_version(r#"{"version":"2025.09.01-ab12cd3"}"#).unwrap(), "2025.09.01-ab12cd3");
        let error = parse_pi_version("none").unwrap_err();
        assert_eq!(error.message, texts::text_with("error.provider.nativeVersionUnreadable", &[("provider", "Pi".into())]));
        assert!(is_minimum_version("1.1.0", &[1, 1, 0]));
        assert!(!is_minimum_version("1.0.9", &[1, 1, 0]));
        assert!(is_minimum_version("x.1.0", &[1, 1, 0]));
        assert!(is_minimum_version("1.1", &[1, 1, 0]));
    }
}
