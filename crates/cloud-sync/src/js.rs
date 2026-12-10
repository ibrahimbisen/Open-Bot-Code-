pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(char::from(*byte))
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(name, value)| format!("{}={}", form_component(name), form_component(value))).collect::<Vec<_>>().join("&")
}

fn form_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(char::from(*byte)),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes.get(at + 1..at + 3)?;
            let value = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            out.push(value);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_components_are_encoded_and_decoded_like_javascript() {
        assert_eq!(encode_uri_component("a b/ü!'()*~"), "a%20b%2F%C3%BC!'()*~");
        assert_eq!(form_encode(&[("token", "a b&c=d~")]), "token=a+b%26c%3Dd%7E");
        assert_eq!(decode_uri_component("a%20b%2F%C3%BC").as_deref(), Some("a b/ü"));
        assert_eq!(decode_uri_component("%E0%A4%A"), None);
        assert_eq!(decode_uri_component("%C3"), None);
        assert_eq!(trim("\u{feff} a \u{3000}"), "a");
    }
}

pub fn io_message(error: &std::io::Error, syscall: &str, path: &std::path::Path) -> String {
    use std::io::ErrorKind as Kind;
    let known = match error.kind() {
        Kind::NotFound => Some(("ENOENT", "no such file or directory")),
        Kind::PermissionDenied => Some(("EACCES", "permission denied")),
        Kind::AlreadyExists => Some(("EEXIST", "file already exists")),
        Kind::IsADirectory => Some(("EISDIR", "illegal operation on a directory")),
        Kind::NotADirectory => Some(("ENOTDIR", "not a directory")),
        Kind::DirectoryNotEmpty => Some(("ENOTEMPTY", "directory not empty")),
        Kind::ReadOnlyFilesystem => Some(("EROFS", "read-only file system")),
        Kind::StorageFull => Some(("ENOSPC", "no space left on device")),
        Kind::InvalidFilename => Some(("ENAMETOOLONG", "name too long")),
        _ => None,
    };
    match known {
        Some((code, text)) => format!("{code}: {text}, {syscall} '{}'", path.display()),
        None => error.to_string(),
    }
}

pub fn node_base64(text: &str) -> Vec<u8> {
    use base64::Engine;
    let mut clean: String = text
        .chars()
        .take_while(|character| *character != '=')
        .filter_map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => Some(character),
            '-' => Some('+'),
            '_' => Some('/'),
            _ => None,
        })
        .collect();
    if clean.len() % 4 == 1 {
        clean.pop();
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone),
    );
    engine.decode(clean).unwrap_or_default()
}

pub fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn safe_int(value: &serde_json::Value) -> Option<i64> {
    let number = value.as_f64()?;
    let safe = number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0;
    #[allow(clippy::cast_possible_truncation)]
    safe.then_some(number as i64)
}

pub fn slice_units(text: &str, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(end).collect();
    String::from_utf16_lossy(&units)
}
