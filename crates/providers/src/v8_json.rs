//! The `SyntaxError` text of V8's `JSON.parse` (the one `response.json()` throws), for text that is not JSON. The
//! texts and positions follow `src/json/json-parser.cc`; positions count UTF-16 code units like JavaScript.
//! The same code as `codebot_account::json_errors` (the provider crate cannot depend on the account crate).
const CONTEXT: usize = 10;
const SHORT_SOURCE: usize = CONTEXT * 2 + 1;
const SPECIAL: [&str; 4] = ["undefined", "NaN", "Infinity", "[object Object]"];

enum Failure {
    End,
    Token(usize),
    Number(usize),
    Trailing(usize),
    At(&'static str, usize),
}

struct Scanner {
    chars: Vec<char>,
    pos: usize,
}

impl Scanner {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Result<(), Failure> {
        self.skip_space();
        match self.peek() {
            None => Err(Failure::End),
            Some('"') => self.string(),
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('-' | '0'..='9') => self.number(),
            Some('t') => self.literal("true"),
            Some('f') => self.literal("false"),
            Some('n') => self.literal("null"),
            Some(_) => Err(Failure::Token(self.pos)),
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), Failure> {
        for expected in word.chars() {
            match self.peek() {
                None => return Err(Failure::End),
                Some(c) if c == expected => self.pos += 1,
                Some(_) => return Err(Failure::Token(self.pos)),
            }
        }
        Ok(())
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while matches!(self.peek(), Some('0'..='9')) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> Result<(), Failure> {
        if self.peek() == Some('-') {
            self.pos += 1;
            if !matches!(self.peek(), Some('0'..='9')) {
                return Err(Failure::At("No number after minus sign", self.pos));
            }
        }
        if self.peek() == Some('0') {
            self.pos += 1;
            if matches!(self.peek(), Some('0'..='9')) {
                return Err(Failure::Number(self.pos));
            }
        } else {
            self.digits();
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            if self.digits() == 0 {
                return Err(Failure::At("Unterminated fractional number", self.pos));
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(Failure::At("Exponent part is missing a number", self.pos));
            }
        }
        Ok(())
    }

    fn string(&mut self) -> Result<(), Failure> {
        self.pos += 1;
        loop {
            match self.peek() {
                None => return Err(Failure::At("Unterminated string", self.pos)),
                Some('"') => {
                    self.pos += 1;
                    return Ok(());
                }
                Some('\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => self.pos += 1,
                        Some('u') => {
                            self.pos += 1;
                            for _ in 0..4 {
                                match self.peek() {
                                    Some(c) if c.is_ascii_hexdigit() => self.pos += 1,
                                    None => return Err(Failure::At("Unterminated string", self.pos)),
                                    Some(_) => return Err(Failure::At("Bad Unicode escape", self.pos)),
                                }
                            }
                        }
                        None => return Err(Failure::At("Unterminated string", self.pos)),
                        Some(_) => return Err(Failure::At("Bad escaped character", self.pos)),
                    }
                }
                Some(c) if (c as u32) < 0x20 => return Err(Failure::At("Bad control character in string literal", self.pos)),
                Some(_) => self.pos += 1,
            }
        }
    }

    fn object(&mut self) -> Result<(), Failure> {
        self.pos += 1;
        self.skip_space();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(());
        }
        let mut first = true;
        loop {
            self.skip_space();
            if self.peek() != Some('"') {
                let text = if first { "Expected property name or '}'" } else { "Expected double-quoted property name" };
                return Err(Failure::At(text, self.pos));
            }
            first = false;
            self.string()?;
            self.skip_space();
            if self.peek() != Some(':') {
                return Err(Failure::At("Expected ':' after property name", self.pos));
            }
            self.pos += 1;
            self.value()?;
            self.skip_space();
            match self.peek() {
                Some(',') => self.pos += 1,
                Some('}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(Failure::At("Expected ',' or '}' after property value", self.pos)),
            }
        }
    }

    fn array(&mut self) -> Result<(), Failure> {
        self.pos += 1;
        self.skip_space();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.value()?;
            self.skip_space();
            match self.peek() {
                Some(',') => self.pos += 1,
                Some(']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(Failure::At("Expected ',' or ']' after array element", self.pos)),
            }
        }
    }
}

/// The message of `JSON.parse(text)` for a text that does not parse.
pub fn v8_json_error(text: &str) -> String {
    let mut scanner = Scanner { chars: text.chars().collect(), pos: 0 };
    let failure = match scanner.value() {
        Ok(()) => {
            scanner.skip_space();
            match scanner.peek() {
                Some(_) => Failure::Trailing(scanner.pos),
                None => return "Unexpected end of JSON input".to_owned(),
            }
        }
        Err(failure) => failure,
    };
    let chars = &scanner.chars;
    let at = |pos: usize| {
        let (line, column) = line_column(chars, pos);
        format!("at position {} (line {line} column {column})", utf16_offset(chars, pos))
    };
    match failure {
        Failure::End => "Unexpected end of JSON input".to_owned(),
        Failure::Number(pos) => format!("Unexpected number in JSON {}", at(pos)),
        Failure::Trailing(pos) => format!("Unexpected non-whitespace character after JSON {}", at(pos)),
        Failure::At(what, pos) => format!("{what} in JSON {}", at(pos)),
        Failure::Token(_) if SPECIAL.contains(&text) => format!("\"{text}\" is not valid JSON"),
        Failure::Token(pos) => unexpected_token(chars, pos),
    }
}

fn utf16_offset(chars: &[char], pos: usize) -> usize {
    chars[..pos.min(chars.len())].iter().map(|c| c.len_utf16()).sum()
}

fn line_column(chars: &[char], pos: usize) -> (usize, usize) {
    let mut line = 1;
    let mut line_start = 0;
    let mut index = 0;
    while index < pos.min(chars.len()) {
        match chars[index] {
            '\n' => {
                line += 1;
                line_start = index + 1;
            }
            '\r' if chars.get(index + 1) != Some(&'\n') => {
                line += 1;
                line_start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    (line, utf16_offset(chars, pos) - utf16_offset(chars, line_start) + 1)
}

fn unexpected_token(chars: &[char], pos: usize) -> String {
    let token = chars[pos];
    let length = chars.len();
    let slice = |from: usize, to: usize| chars[from..to.min(length)].iter().collect::<String>();
    let context = if length <= SHORT_SOURCE {
        format!("\"{}\"", slice(0, length))
    } else if pos < CONTEXT {
        format!("\"{}\"...", slice(0, pos + CONTEXT))
    } else if pos < length - CONTEXT {
        format!("...\"{}\"...", slice(pos - CONTEXT, pos + CONTEXT))
    } else {
        format!("...\"{}\"", slice(pos - CONTEXT, length))
    };
    format!("Unexpected token '{token}', {context} is not valid JSON")
}

#[cfg(test)]
mod tests {
    use super::v8_json_error;

    #[test]
    fn texts_match_node_24() {
        let cases = [
            ("", "Unexpected end of JSON input"),
            (" ", "Unexpected end of JSON input"),
            ("<html>", "Unexpected token '<', \"<html>\" is not valid JSON"),
            ("<!DOCTYPE html><html><head></head></html>", "Unexpected token '<', \"<!DOCTYPE \"... is not valid JSON"),
            ("{", "Expected property name or '}' in JSON at position 1 (line 1 column 2)"),
            ("{\"a\":1}x", "Unexpected non-whitespace character after JSON at position 7 (line 1 column 8)"),
            ("\"abc", "Unterminated string in JSON at position 4 (line 1 column 5)"),
            ("[1,]", "Unexpected token ']', \"[1,]\" is not valid JSON"),
            ("tru", "Unexpected end of JSON input"),
            ("nul", "Unexpected end of JSON input"),
            ("-", "No number after minus sign in JSON at position 1 (line 1 column 2)"),
            ("1.", "Unterminated fractional number in JSON at position 2 (line 1 column 3)"),
            ("1e", "Exponent part is missing a number in JSON at position 2 (line 1 column 3)"),
            ("{\"a\" 1}", "Expected ':' after property name in JSON at position 5 (line 1 column 6)"),
            ("{a:1}", "Expected property name or '}' in JSON at position 1 (line 1 column 2)"),
            ("[1 2]", "Expected ',' or ']' after array element in JSON at position 3 (line 1 column 4)"),
            ("{\"a\":1 \"b\"}", "Expected ',' or '}' after property value in JSON at position 7 (line 1 column 8)"),
            ("\"\\x\"", "Bad escaped character in JSON at position 2 (line 1 column 3)"),
            ("\"a\nb\"", "Bad control character in string literal in JSON at position 2 (line 1 column 3)"),
            ("abcdefghijklmnopqrstuvwxyz0123456789", "Unexpected token 'a', \"abcdefghij\"... is not valid JSON"),
            (
                "{\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\":1,}",
                "Expected double-quoted property name in JSON at position 36 (line 1 column 37)",
            ),
            ("undefined", "\"undefined\" is not valid JSON"),
            ("NaN", "\"NaN\" is not valid JSON"),
            (
                "[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,]",
                "Unexpected token ']', ...\",17,18,19,]\" is not valid JSON",
            ),
            ("\n\n  x", "Unexpected token 'x', \"\n\n  x\" is not valid JSON"),
            ("01", "Unexpected number in JSON at position 1 (line 1 column 2)"),
            ("1 2", "Unexpected non-whitespace character after JSON at position 2 (line 1 column 3)"),
            ("{\"a\":01}", "Unexpected number in JSON at position 6 (line 1 column 7)"),
            ("{\"a\":\"b\"\n,\n}", "Expected double-quoted property name in JSON at position 11 (line 3 column 1)"),
            ("[\"a\" \"b\"]", "Expected ',' or ']' after array element in JSON at position 5 (line 1 column 6)"),
            ("123abc", "Unexpected non-whitespace character after JSON at position 3 (line 1 column 4)"),
        ];
        for (text, expected) in cases {
            assert_eq!(v8_json_error(text), expected, "{text:?}");
        }
    }
}
