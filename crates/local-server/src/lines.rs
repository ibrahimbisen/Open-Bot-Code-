//! `onJsonLines` of `src/main/rust-bridge/json-lines.ts`, which the child uses for its control input: a line ends at
//! `\n` only (found in the bytes, so U+2028 and U+2029 stay inside it), one `\r` before it is dropped, each line is
//! decoded as UTF-8 with U+FFFD for bad bytes (`Buffer.toString("utf8")`), and text without a `\n` at the end of the
//! input is a last line. After a read error no last line is given (the stream's `end` never comes).

/// Cuts bytes into lines.
#[derive(Debug, Default)]
pub struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    /// The lines that end in `chunk`, in order.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        let mut start = 0;
        while let Some(offset) = chunk[start..].iter().position(|byte| *byte == b'\n') {
            let end = start + offset;
            self.pending.extend_from_slice(&chunk[start..end]);
            lines.push(line_text(&std::mem::take(&mut self.pending)));
            start = end + 1;
        }
        self.pending.extend_from_slice(&chunk[start..]);
        lines
    }

    /// The last line at the end of the input (text after the last `\n`), if any.
    pub fn finish(&mut self) -> Option<String> {
        (!self.pending.is_empty()).then(|| line_text(&std::mem::take(&mut self.pending)))
    }
}

/// One line's text: UTF-8 with U+FFFD for bad bytes, without one `\r` at the end.
pub fn line_text(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if text.ends_with('\r') {
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_at_newline_only() {
        let mut splitter = LineSplitter::default();
        assert_eq!(splitter.push("a\u{2028}b\r\nc\rd\n".as_bytes()), ["a\u{2028}b", "c\rd"]);
        assert_eq!(splitter.push(b"e"), Vec::<String>::new());
        assert_eq!(splitter.push(b"f\r\r\n\n"), ["ef\r", ""]);
        assert_eq!(splitter.finish(), None);
        assert_eq!(splitter.push(b"tail\r"), Vec::<String>::new());
        assert_eq!(splitter.finish(), Some("tail".to_owned()));
    }

    #[test]
    fn a_character_split_between_chunks_stays_whole() {
        let mut splitter = LineSplitter::default();
        let bytes = "\u{e9}\u{1f600}\n".as_bytes();
        assert!(splitter.push(&bytes[..2]).is_empty());
        assert_eq!(splitter.push(&bytes[2..]), ["\u{e9}\u{1f600}"]);
        assert_eq!(splitter.push(b"\xff\xc3(\n"), ["\u{fffd}\u{fffd}("]);
    }
}
