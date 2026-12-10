//! JavaScript string rules that the transport's limits use: lengths and slices count UTF-16 units.
pub use codebot_team::js::{js_trim as trim, stringify, utf16_len};

/// `text.slice(start, end)` in UTF-16 units. A surrogate pair that the cut splits becomes U+FFFD (Rust strings have
/// no lone surrogates).
pub fn slice_utf16(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = end.min(units.len());
    if start >= end {
        return String::new();
    }
    String::from_utf16_lossy(&units[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_count_utf16_units() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("é"), 1);
        assert_eq!(utf16_len("😀"), 2);
        assert_eq!(slice_utf16("a😀b", 0, 2), "a\u{fffd}");
        assert_eq!(slice_utf16("a😀b", 0, 3), "a😀");
        assert_eq!(slice_utf16("abc", 1, 10), "bc");
    }
}
