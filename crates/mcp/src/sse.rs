//! A server-sent event stream as the MCP SDK reads it: `TextDecoderStream` (UTF-8, a broken sequence as U+FFFD, the
//! leading byte order mark dropped) and `EventSourceParserStream` of `eventsource-parser` 3.1.
//!
//! An event is given when a blank line ends it and it has data; its `id` and `event` are its own (they do not carry
//! over to the next event). `retry: <digits>` reports a reconnection delay.

/// What the parser gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseItem {
    Event { id: Option<String>, event: Option<String>, data: String },
    Retry(u64),
}

/// A streaming UTF-8 decoder (`TextDecoder` with `stream: true`).
#[derive(Debug, Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
    started: bool,
}

impl Utf8Stream {
    /// Decodes a chunk; an incomplete sequence at its end waits for the next chunk.
    pub fn decode(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let keep = incomplete_tail(&self.pending);
        let ready: Vec<u8> = self.pending.drain(..self.pending.len() - keep).collect();
        self.text(&ready)
    }

    /// The end of the stream: what is left decodes with U+FFFD for a cut sequence.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        self.text(&rest)
    }

    fn text(&mut self, bytes: &[u8]) -> String {
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        if !self.started && !text.is_empty() {
            self.started = true;
            if let Some(rest) = text.strip_prefix('\u{feff}') {
                text = rest.to_owned();
            }
        }
        text
    }
}

/// The bytes at the end of `bytes` that start a UTF-8 sequence that is not complete yet.
fn incomplete_tail(bytes: &[u8]) -> usize {
    for back in 1..=3.min(bytes.len()) {
        let byte = bytes[bytes.len() - back];
        if byte & 0b1100_0000 == 0b1000_0000 {
            continue;
        }
        let needed = match byte {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return 0,
        };
        return if needed > back { back } else { 0 };
    }
    0
}

/// The event parser.
#[derive(Debug, Default)]
pub struct SseParser {
    pending: String,
    id: Option<String>,
    data: String,
    data_lines: usize,
    event: Option<String>,
}

impl SseParser {
    /// Feeds decoded text; gives the items that it completes.
    pub fn feed(&mut self, chunk: &str) -> Vec<SseItem> {
        let mut out = Vec::new();
        self.pending.push_str(chunk);
        let input = std::mem::take(&mut self.pending);
        let bytes = input.as_bytes();
        let mut start = 0;
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'\n' => {
                    self.line(&input[start..index], &mut out);
                    index += 1;
                    start = index;
                }
                b'\r' => {
                    if index + 1 == bytes.len() {
                        // A CR at the end may be the first half of CRLF: wait.
                        break;
                    }
                    self.line(&input[start..index], &mut out);
                    index += 1;
                    if bytes.get(index) == Some(&b'\n') {
                        index += 1;
                    }
                    start = index;
                }
                _ => index += 1,
            }
        }
        self.pending = input[start..].to_owned();
        out
    }

    /// The end of the stream: a last line without its line end is read (no event is given for it).
    pub fn finish(&mut self) -> Vec<SseItem> {
        let mut out = Vec::new();
        let rest = std::mem::take(&mut self.pending);
        let rest = rest.strip_suffix('\r').unwrap_or(&rest).to_owned();
        if !rest.is_empty() {
            self.line(&rest, &mut out);
        }
        out
    }

    fn dispatch(&mut self, out: &mut Vec<SseItem>) {
        if self.data_lines > 0 {
            out.push(SseItem::Event { id: self.id.clone(), event: self.event.clone(), data: self.data.clone() });
        }
        self.id = None;
        self.data.clear();
        self.data_lines = 0;
        self.event = None;
    }

    fn line(&mut self, line: &str, out: &mut Vec<SseItem>) {
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.find(':') {
            None => (line, ""),
            Some(at) => {
                let value = &line[at + 1..];
                (&line[..at], value.strip_prefix(' ').unwrap_or(value))
            }
        };
        match field {
            "event" => self.event = (!value.is_empty()).then(|| value.to_owned()),
            "data" => {
                if self.data_lines > 0 {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.data_lines += 1;
            }
            "id" => {
                if !value.contains('\0') {
                    self.id = Some(value.to_owned());
                }
            }
            "retry" => {
                if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
                    out.push(SseItem::Retry(value.parse().unwrap_or(u64::MAX)));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_across_chunks() {
        let mut parser = SseParser::default();
        let mut items = parser.feed("id: 7\nevent: message\ndata: {\"a\"");
        items.extend(parser.feed(":1}\r"));
        items.extend(parser.feed("\n\r\ndata: x\n\nretry: 50\n: comment\ndata\n\n"));
        assert_eq!(
            items,
            [
                SseItem::Event { id: Some("7".into()), event: Some("message".into()), data: "{\"a\":1}".into() },
                SseItem::Event { id: None, event: None, data: "x".into() },
                SseItem::Retry(50),
                SseItem::Event { id: None, event: None, data: String::new() },
            ]
        );
    }

    #[test]
    fn utf8_split_across_chunks() {
        let mut decoder = Utf8Stream::default();
        let bytes = "\u{feff}é😀".as_bytes();
        let mut text = decoder.decode(&bytes[..4]);
        text.push_str(&decoder.decode(&bytes[4..7]));
        text.push_str(&decoder.decode(&bytes[7..]));
        text.push_str(&decoder.finish());
        assert_eq!(text, "é😀");
        let mut cut = Utf8Stream::default();
        let mut text = cut.decode(&[0x61, 0xF0, 0x9F]);
        text.push_str(&cut.finish());
        assert_eq!(text, "a\u{fffd}");
    }
}
