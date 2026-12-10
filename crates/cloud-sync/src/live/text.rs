use super::charsets;
use regex::Regex;
use std::sync::LazyLock;

const CHARSET_HEAD_BYTES: usize = 4096;
const WINDOWS_1252_C1: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{2c6}', '\u{2030}',
    '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}',
    '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}',
    '\u{17e}', '\u{178}',
];
const WHITE_SPACE: &str = r"\t\n\x0B\x0C\r \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}";

static CHARSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?i)charset[{WHITE_SPACE}]*=[{WHITE_SPACE}]*["']?[{WHITE_SPACE}]*([A-Za-z0-9_:.-]+)"#
    ))
    .expect("charset")
});
static UNKNOWN_CHARSETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:iso8859-?1[14]|x-cp125[2-8]|x-user-defined)$").expect("unknown charsets"));
static ASCII_CHARSETS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:us-ascii|ascii|ansi_x3\.4-19(?:68|86)|cp367|iso646-us|iso_646\.irv:1991|us)$").expect("ascii charsets")
});
static UTF16_CHARSETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:utf-16|unicode|csunicode|ucs-2|iso-10646-ucs-2)$").expect("utf-16 charsets"));

const CHARSET_ALIASES: [(&str, &str); 28] = [
    ("latin-1", "iso-8859-1"),
    ("iso_8859_1", "iso-8859-1"),
    ("iso8859_1", "iso-8859-1"),
    ("8859_1", "iso-8859-1"),
    ("windows-28591", "iso-8859-1"),
    ("latin9", "iso-8859-15"),
    ("latin-9", "iso-8859-15"),
    ("iso8859_15", "iso-8859-15"),
    ("windows1252", "windows-1252"),
    ("windows_1252", "windows-1252"),
    ("cp-1252", "windows-1252"),
    ("cyrillic", "x-mac-cyrillic"),
    ("cp874", "windows-874"),
    ("cp932", "shift-jis"),
    ("windows-932", "shift-jis"),
    ("cp936", "gbk"),
    ("windows-936", "gbk"),
    ("ms936", "gbk"),
    ("cp949", "windows-949"),
    ("ms949", "windows-949"),
    ("cp950", "big5"),
    ("windows-950", "big5"),
    ("ms950", "big5"),
    ("eucjp", "euc-jp"),
    ("eucjis", "euc-jp"),
    ("euckr", "euc-kr"),
    ("gb-18030", "gb18030"),
    ("utf_16", "utf-16"),
];

struct SingleByteRules {
    rejected: &'static str,
    replaced: &'static [(u8, char)],
    keeps_c1: bool,
}

fn single_byte_rules(encoding: &str) -> Option<SingleByteRules> {
    let rules = |rejected, replaced, keeps_c1| Some(SingleByteRules { rejected, replaced, keeps_c1 });
    match encoding {
        "iso-8859-7" => rules("\u{a4}\u{a5}\u{aa}", &[], false),
        "iso-8859-8" | "iso-8859-8-i" => rules("\u{fd}\u{fe}", &[(175, '\u{203e}')], false),
        "iso-8859-9" | "iso-8859-11" => rules("", &[], true),
        "iso-8859-13" => rules("", &[(255, '\u{b4}')], false),
        "koi8-r" => rules("", &[(149, '\u{2022}')], false),
        "koi8-u" => rules("", &[(174, '\u{255d}'), (190, '\u{256c}')], false),
        "windows-1250" => rules("\u{81}\u{83}\u{88}\u{90}\u{98}", &[], false),
        "windows-1251" => rules("\u{98}", &[], false),
        "windows-1252" => rules("\u{81}\u{8d}\u{8f}\u{90}\u{9d}", &[], false),
        "windows-1253" => rules(
            "\u{81}\u{88}\u{8a}\u{8c}\u{8d}\u{8e}\u{8f}\u{90}\u{98}\u{9a}\u{9c}\u{9d}\u{9e}\u{9f}",
            &[],
            false,
        ),
        "windows-1254" => rules("\u{81}\u{8d}\u{8e}\u{8f}\u{90}\u{9d}\u{9e}", &[], false),
        "windows-1255" => rules(
            "\u{81}\u{8a}\u{8c}\u{8d}\u{8e}\u{8f}\u{90}\u{9a}\u{9c}\u{9d}\u{9e}\u{9f}\u{ca}",
            &[],
            false,
        ),
        "windows-1256" => rules("\u{8a}\u{8f}\u{98}\u{9a}\u{9f}\u{aa}\u{c0}\u{ff}", &[], false),
        "windows-1258" => rules("\u{81}\u{8a}\u{8d}\u{8e}\u{8f}\u{90}\u{9a}\u{9d}\u{9e}", &[], false),
        "windows-874" => rules(
            "\u{81}\u{82}\u{83}\u{84}\u{86}\u{87}\u{88}\u{89}\u{8a}\u{8b}\u{8c}\u{8d}\u{8e}\u{8f}\u{90}\u{98}\u{99}\u{9a}\u{9b}\u{9c}\u{9d}\u{9e}\u{9f}",
            &[],
            false,
        ),
        _ => None,
    }
}

fn table_source(encoding: &str) -> &str {
    match encoding {
        "iso-8859-9" => "windows-1254",
        "iso-8859-11" => "windows-874",
        other => other,
    }
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

fn decode_utf16(bytes: &[u8], little: bool) -> Option<String> {
    let even = &bytes[..bytes.len() - bytes.len() % 2];
    let units: Vec<u16> = even
        .chunks_exact(2)
        .map(|pair| if little { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) })
        .collect();
    String::from_utf16(&units).ok()
}

fn decode_strict(bytes: &[u8], encoding: &str) -> Option<String> {
    match encoding {
        "utf-8" => std::str::from_utf8(bytes).ok().map(str::to_owned),
        "utf-16le" => decode_utf16(bytes, true),
        "utf-16be" => decode_utf16(bytes, false),
        _ => {
            let table = charsets::single_byte(encoding)?;
            let mut out = String::with_capacity(bytes.len());
            for byte in bytes {
                if *byte < 0x80 {
                    out.push(char::from(*byte));
                } else {
                    out.push(table[usize::from(*byte - 0x80)]?);
                }
            }
            Some(out)
        }
    }
}

fn decode_single_byte(bytes: &[u8], encoding: &str) -> Option<String> {
    let Some(rules) = single_byte_rules(encoding) else { return decode_strict(bytes, encoding) };
    let raw = latin1(bytes);
    if rules.rejected.chars().any(|byte| raw.contains(byte)) {
        return None;
    }
    if encoding == "windows-1252" {
        return Some(
            raw.chars()
                .map(|character| match u32::from(character) {
                    code @ 0x80..=0x9f => WINDOWS_1252_C1[(code - 0x80) as usize],
                    _ => character,
                })
                .collect(),
        );
    }
    let decoded: Vec<char> = decode_strict(bytes, table_source(encoding))?.chars().collect();
    Some(
        raw.chars()
            .enumerate()
            .map(|(index, character)| {
                let code = u32::from(character);
                if !(0x80..=0xff).contains(&code) || (rules.keeps_c1 && code < 0xa0) {
                    return character;
                }
                let replaced = rules.replaced.iter().find(|(byte, _)| u32::from(*byte) == code).map(|(_, to)| *to);
                replaced.unwrap_or_else(|| decoded.get(index).copied().unwrap_or(character))
            })
            .collect(),
    )
}

fn decode_declared(bytes: &[u8]) -> Option<String> {
    let head: String = bytes[..bytes.len().min(CHARSET_HEAD_BYTES)]
        .iter()
        .map(|byte| if *byte >= 0x80 { ' ' } else { char::from(*byte) })
        .collect();
    let declared = CHARSET.captures(&head)?.get(1)?.as_str().to_ascii_lowercase();
    if UNKNOWN_CHARSETS.is_match(&declared) || ASCII_CHARSETS.is_match(&declared) {
        return None;
    }
    let label = CHARSET_ALIASES.iter().find(|(alias, _)| *alias == declared).map_or(declared.as_str(), |(_, to)| *to);
    if UTF16_CHARSETS.is_match(label) {
        return decode_utf16(bytes, false);
    }
    let encoding = charsets::encoding_name(label)?;
    if encoding == "utf-8" {
        return None;
    }
    if encoding == "utf-16le" || encoding == "utf-16be" {
        return decode_utf16(bytes, encoding == "utf-16le");
    }
    if encoding == "windows-1252" && !label.ends_with("1252") {
        return Some(latin1(bytes));
    }
    if encoding == "windows-1254" && !label.ends_with("1254") {
        return decode_single_byte(bytes, "iso-8859-9");
    }
    if encoding == "windows-874" && label == "iso-8859-11" {
        return decode_single_byte(bytes, "iso-8859-11");
    }
    decode_single_byte(bytes, encoding)
}

pub fn decode_live_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        decode_utf16(rest, true)
    } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        decode_utf16(rest, false)
    } else {
        None
    };
    utf16
        .or_else(|| decode_strict(bytes, "utf-8"))
        .or_else(|| decode_declared(bytes))
        .or_else(|| decode_single_byte(bytes, "windows-1252"))
        .unwrap_or_else(|| latin1(bytes))
}
