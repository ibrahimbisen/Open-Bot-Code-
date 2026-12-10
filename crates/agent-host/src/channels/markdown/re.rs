//! JS regular expressions on `fancy-regex`: the sources and flags of `marked` (`rules.rs`) are translated once so
//! `\s`, `\S`, `\d`, `\w`, `\b`, `.`, `^`/`$` with `m`, and `i` (ASCII only, as a JS regex without `u`) match as in JS.
//! Indexes are byte offsets of the Rust string.
use fancy_regex::{Regex, RegexBuilder};

const SPACE: &str = r"\t\n\x{0B}\x{0C}\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";
const LINE: &str = r"\n\r\x{2028}\x{2029}";
const WORD: &str = "A-Za-z0-9_";

/// A compiled JS regex.
pub struct Re {
    re: Regex,
}

/// The groups of one match.
pub struct Caps<'t> {
    pub text: &'t str,
    groups: Vec<Option<(usize, usize)>>,
}

impl<'t> Caps<'t> {
    pub fn get(&self, index: usize) -> Option<&'t str> {
        self.groups.get(index).copied().flatten().map(|(start, end)| &self.text[start..end])
    }
    /// A group that is set and not empty (JS truthiness of a matched group).
    pub fn truthy(&self, index: usize) -> Option<&'t str> {
        self.get(index).filter(|text| !text.is_empty())
    }
    /// Byte offset where group `index` starts in the subject text.
    pub fn group_start(&self, index: usize) -> Option<usize> {
        self.groups.get(index).copied().flatten().map(|span| span.0)
    }
    pub fn start(&self) -> usize {
        self.groups[0].map_or(0, |span| span.0)
    }
    pub fn end(&self) -> usize {
        self.groups[0].map_or(0, |span| span.1)
    }
    pub fn whole(&self) -> &'t str {
        self.get(0).unwrap_or("")
    }
}

fn hex(c: char) -> String {
    format!("\\x{{{:x}}}", c as u32)
}

fn other_case(c: char) -> Option<char> {
    if c.is_ascii_lowercase() {
        Some(c.to_ascii_uppercase())
    } else if c.is_ascii_uppercase() {
        Some(c.to_ascii_lowercase())
    } else {
        None
    }
}

/// Translates a JS pattern.
pub fn translate(source: &str, flags: &str) -> String {
    let multiline = flags.contains('m');
    let fold = flags.contains('i');
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len() * 2);
    let mut i = 0;
    let mut class = false;
    let mut class_extra = String::new();
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '\\' {
            let Some(&next) = chars.get(i) else {
                out.push_str("\\\\");
                break;
            };
            i += 1;
            match next {
                's' => out.push_str(&if class { SPACE.to_string() } else { format!("[{SPACE}]") }),
                'S' => out.push_str(&format!("[^{SPACE}]")),
                'd' => out.push_str(if class { "0-9" } else { "[0-9]" }),
                'D' => out.push_str("[^0-9]"),
                'w' => out.push_str(&if class { WORD.to_string() } else { format!("[{WORD}]") }),
                'W' => out.push_str(&format!("[^{WORD}]")),
                'b' if !class => out.push_str(&format!("(?:(?<=[{WORD}])(?![{WORD}])|(?<![{WORD}])(?=[{WORD}]))")),
                'p' | 'P' => {
                    out.push('\\');
                    out.push(next);
                    // `{Name}` stays as it is.
                    if chars.get(i) == Some(&'{') {
                        while i < chars.len() {
                            out.push(chars[i]);
                            i += 1;
                            if chars[i - 1] == '}' {
                                break;
                            }
                        }
                    }
                }
                'n' | 't' | 'r' | 'f' | 'v' => {
                    out.push('\\');
                    out.push(next);
                }
                'x' => {
                    let digits: String = chars[i..i + 2].iter().collect();
                    i += 2;
                    out.push_str(&format!("\\x{{{digits}}}"));
                }
                'u' => {
                    let digits: String = chars[i..i + 4].iter().collect();
                    i += 4;
                    out.push_str(&format!("\\x{{{digits}}}"));
                }
                '0'..='9' => {
                    out.push('\\');
                    out.push(next);
                }
                'k' => {
                    out.push_str("\\k");
                }
                other if other.is_ascii_alphabetic() => {
                    out.push('\\');
                    out.push(other);
                }
                other => out.push_str(&hex(other)),
            }
            continue;
        }
        if class {
            if c == ']' {
                class = false;
                out.push_str(&class_extra);
                class_extra.clear();
                out.push(']');
                continue;
            }
            // A range `a-z` (both ends ASCII letters) gets its other case too.
            if fold
                && let Some(lo) = other_case(c)
                && chars.get(i) == Some(&'-')
                && let Some(&hi) = chars.get(i + 1)
                && let Some(hi_other) = other_case(hi)
            {
                out.push(c);
                out.push('-');
                out.push(hi);
                i += 2;
                class_extra.push(lo);
                class_extra.push('-');
                class_extra.push(hi_other);
                continue;
            }
            if fold && let Some(other) = other_case(c) {
                class_extra.push(other);
            }
            if matches!(c, '[' | '&' | '~') {
                out.push_str(&hex(c));
            } else {
                out.push(c);
            }
            continue;
        }
        match c {
            '[' => {
                class = true;
                out.push('[');
                if chars.get(i) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
            }
            '.' => out.push_str(&format!("[^{LINE}]")),
            '^' if multiline => out.push_str(&format!("(?<![^{LINE}])")),
            '$' if multiline => out.push_str(&format!("(?![^{LINE}])")),
            '(' if chars.get(i) == Some(&'?') => {
                // `(?:`, `(?=`, `(?!`, `(?<=`, `(?<!` stay; a named group `(?<name>` is copied up to `>`.
                out.push('(');
                out.push('?');
                i += 1;
                match (chars.get(i), chars.get(i + 1)) {
                    (Some('<'), Some(x)) if *x != '=' && *x != '!' => {
                        while i < chars.len() {
                            out.push(chars[i]);
                            i += 1;
                            if chars[i - 1] == '>' {
                                break;
                            }
                        }
                    }
                    (Some('<'), _) => {
                        out.push('<');
                        out.push(chars[i + 1]);
                        i += 2;
                    }
                    (Some(x), _) => {
                        out.push(*x);
                        i += 1;
                    }
                    _ => {}
                }
            }
            '{' => {
                // A quantifier `{n,m}`: digits and a comma.
                out.push('{');
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == ',') {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            letter if fold && other_case(letter).is_some() => {
                let other = other_case(letter).unwrap_or(letter);
                out.push_str(&format!("[{letter}{other}]"));
            }
            other => out.push(other),
        }
    }
    out
}

impl Re {
    pub fn new(source: &str, flags: &str) -> Self {
        let translated = translate(source, flags);
        let re = RegexBuilder::new(&translated)
            .backtrack_limit(50_000_000)
            .build()
            .unwrap_or_else(|error| panic!("bad regex {source}: {error}"));
        Self { re }
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.re.is_match(text).unwrap_or(false)
    }

    /// `exec` from byte `from` (the `lastIndex` of a global regex).
    pub fn exec_from<'t>(&self, text: &'t str, from: usize) -> Option<Caps<'t>> {
        if from > text.len() {
            return None;
        }
        let caps = self.re.captures_from_pos(text, from).ok().flatten()?;
        let groups = (0..caps.len()).map(|index| caps.get(index).map(|m| (m.start(), m.end()))).collect();
        Some(Caps { text, groups })
    }

    pub fn exec<'t>(&self, text: &'t str) -> Option<Caps<'t>> {
        self.exec_from(text, 0)
    }

    /// `matchAll` of a global regex (an empty match moves on by one char).
    pub fn all<'t>(&self, text: &'t str) -> Vec<Caps<'t>> {
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(caps) = self.exec_from(text, from) {
            let (start, end) = (caps.start(), caps.end());
            from = if end == start { next_char(text, end) } else { end };
            found.push(caps);
            if from > text.len() {
                break;
            }
        }
        found
    }

    /// `text.replace(re, replacer)` with the global flag.
    pub fn replace_all(&self, text: &str, mut replacer: impl FnMut(&Caps<'_>) -> String) -> String {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for caps in self.all(text) {
            out.push_str(&text[last..caps.start()]);
            out.push_str(&replacer(&caps));
            last = caps.end();
        }
        out.push_str(&text[last..]);
        out
    }

    /// `text.replace(re, replacer)` without the global flag.
    pub fn replace_first(&self, text: &str, mut replacer: impl FnMut(&Caps<'_>) -> String) -> String {
        match self.exec(text) {
            Some(caps) => format!("{}{}{}", &text[..caps.start()], replacer(&caps), &text[caps.end()..]),
            None => text.to_string(),
        }
    }
}

fn next_char(text: &str, at: usize) -> usize {
    text[at.min(text.len())..].chars().next().map_or(text.len() + 1, |c| at + c.len_utf8())
}
