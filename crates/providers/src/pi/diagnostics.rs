//! `createDiagnosticStream` of `src/backend/stderr-diagnostics.ts`: splits a provider's stderr into records. A record
//! ends at a newline, except inside a JSON value or an indented `util.inspect` value that spans lines; a record longer
//! than the limit goes out at once and the rest of it is dropped. Each record loses its ANSI sequences, is trimmed and
//! redacted, and an empty one is not sent.

use regex::Regex;
use std::sync::OnceLock;

/// `DEFAULT_LIMIT`: UTF-16 units.
pub const DEFAULT_LIMIT: usize = 64 * 1024;

fn ansi_sequence() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new("\u{1b}(?:\\[[0-9;?]*[ -/]*[@-~]|\\][^\u{1b}\u{7}]*(?:\u{7}|\u{1b}\\\\)|[@-Z\\\\-_])").expect("ANSI pattern")
    })
}

/// JS `String.prototype.trim`: white space, line terminators and the BOM.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

#[derive(Clone, Copy)]
struct Undecided {
    open: usize,
    at: usize,
    newline: bool,
    indented: bool,
}

/// One stderr stream.
pub struct DiagnosticStream<R, E>
where
    R: Fn(&str) -> String,
    E: FnMut(String),
{
    redact: R,
    emit: E,
    limit: usize,
    pending: Vec<char>,
    cursor: usize,
    depth: usize,
    in_string: bool,
    escaped: bool,
    inspect: bool,
    quote: char,
    undecided: Option<Undecided>,
    dropping: bool,
}

fn utf16_len(chars: &[char]) -> usize {
    chars.iter().map(|c| c.len_utf16()).sum()
}

impl<R, E> DiagnosticStream<R, E>
where
    R: Fn(&str) -> String,
    E: FnMut(String),
{
    pub fn new(redact: R, emit: E) -> Self {
        Self::with_limit(redact, emit, DEFAULT_LIMIT)
    }

    pub fn with_limit(redact: R, emit: E, limit: usize) -> Self {
        Self {
            redact,
            emit,
            limit,
            pending: Vec::new(),
            cursor: 0,
            depth: 0,
            in_string: false,
            escaped: false,
            inspect: false,
            quote: '"',
            undecided: None,
            dropping: false,
        }
    }

    fn reset_scan(&mut self) {
        self.cursor = 0;
        self.depth = 0;
        self.in_string = false;
        self.escaped = false;
        self.inspect = false;
        self.undecided = None;
    }

    fn emit_record(&mut self, record: &str) {
        let plain = ansi_sequence().replace_all(record, "");
        let message = (self.redact)(js_trim(&plain));
        if !message.is_empty() {
            (self.emit)(message);
        }
    }

    fn take_record(&mut self, end: usize) {
        if !self.dropping {
            let record: String = self.pending[..end].iter().collect();
            self.emit_record(&record);
        }
        self.dropping = false;
        self.pending.drain(..=end);
        self.reset_scan();
    }

    fn decide_undecided(&mut self) -> bool {
        let Some(mut held) = self.undecided else { return true };
        while held.at < self.pending.len() {
            let char = self.pending[held.at];
            if char == '\n' {
                held.newline = true;
                held.indented = false;
                held.at += 1;
                continue;
            }
            if char == ' ' || char == '\t' {
                if held.newline && self.pending[held.at - 1] == '\n' {
                    held.indented = true;
                }
                held.at += 1;
                continue;
            }
            if char == '\r' {
                held.at += 1;
                continue;
            }
            self.undecided = None;
            self.cursor = held.open + 1;
            if char == '"' || char == '{' || char == '[' {
                self.depth = 1;
            } else if held.indented && char != '}' && char != ']' {
                self.depth = 1;
                self.inspect = true;
            }
            return true;
        }
        self.undecided = Some(held);
        false
    }

    fn scan(&mut self) {
        loop {
            if self.undecided.is_some() {
                if !self.decide_undecided() {
                    return;
                }
                continue;
            }
            if self.cursor >= self.pending.len() {
                return;
            }
            let char = self.pending[self.cursor];
            if self.depth > 0 && self.inspect && char == '\n' {
                let Some(&next) = self.pending.get(self.cursor + 1) else { return };
                self.in_string = false;
                self.escaped = false;
                if next != ' ' && next != '\t' && next != '}' && next != ']' {
                    self.take_record(self.cursor);
                    continue;
                }
                self.cursor += 1;
                continue;
            }
            if self.depth > 0 {
                if self.in_string {
                    if self.escaped {
                        self.escaped = false;
                    } else if char == '\\' {
                        self.escaped = true;
                    } else if char == self.quote {
                        self.in_string = false;
                    }
                } else if char == '"' || (self.inspect && (char == '\'' || char == '`')) {
                    self.in_string = true;
                    self.quote = char;
                } else if char == '{' || char == '[' {
                    self.depth += 1;
                } else if char == '}' || char == ']' {
                    self.depth -= 1;
                    if self.depth == 0 {
                        self.inspect = false;
                    }
                }
                self.cursor += 1;
                continue;
            }
            if char == '\n' {
                self.take_record(self.cursor);
                continue;
            }
            if char == '{' || char == '[' {
                self.undecided = Some(Undecided { open: self.cursor, at: self.cursor + 1, newline: false, indented: false });
                continue;
            }
            self.cursor += 1;
        }
    }

    /// `push(chunk)`.
    pub fn push(&mut self, chunk: &str) {
        self.pending.extend(chunk.chars());
        self.scan();
        if utf16_len(&self.pending) <= self.limit {
            return;
        }
        if !self.dropping {
            let record: String = self.pending.iter().collect();
            self.emit_record(&record);
        }
        let keep_newline = self.inspect && self.depth > 0 && self.pending.last() == Some(&'\n');
        self.pending = if keep_newline { vec!['\n'] } else { Vec::new() };
        self.cursor = 0;
        if self.undecided.is_some() {
            self.undecided = None;
            self.depth = 1;
            self.in_string = false;
            self.escaped = false;
            self.inspect = false;
        }
        self.dropping = true;
    }

    /// `flush()`.
    pub fn flush(&mut self) {
        let record: String = if self.dropping { String::new() } else { self.pending.iter().collect() };
        self.pending.clear();
        self.dropping = false;
        self.reset_scan();
        if !record.is_empty() {
            self.emit_record(&record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(chunks: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        {
            let mut stream = DiagnosticStream::new(|text: &str| text.to_string(), |message| out.push(message));
            for chunk in chunks {
                stream.push(chunk);
            }
            stream.flush();
        }
        out
    }

    #[test]
    fn lines_and_multi_line_json_are_records() {
        assert_eq!(records(&["one\ntw", "o\n\n"]), vec!["one", "two"]);
        assert_eq!(records(&["error: {\n  \"a\": 1\n}\nnext\n"]), vec!["error: {\n  \"a\": 1\n}", "next"]);
        assert_eq!(records(&["\u{1b}[31mred\u{1b}[0m\n"]), vec!["red"]);
        assert_eq!(records(&["Error {\n  code: 'x'\n}\nafter"]), vec!["Error {\n  code: 'x'\n}", "after"]);
    }

    #[test]
    fn a_record_over_the_limit_goes_out_and_its_rest_is_dropped() {
        let mut out = Vec::new();
        {
            let mut stream = DiagnosticStream::with_limit(|text: &str| text.to_string(), |message| out.push(message), 8);
            stream.push("0123456789");
            stream.push("abc\nnext\n");
            stream.flush();
        }
        assert_eq!(out, vec!["0123456789", "next"]);
    }
}
