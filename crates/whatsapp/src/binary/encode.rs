//! `encodeBinaryNode` of Baileys, byte for byte.
use super::jid::{FullJid, jid_decode};
use super::tokens::{DOUBLE_BYTE_TOKENS, SINGLE_BYTE_TOKENS};
use super::{BinaryError, Content, Node};
use std::collections::HashMap;
use std::sync::LazyLock;

pub const LIST_EMPTY: u8 = 0;
pub const DICTIONARY_0: u8 = 236;
pub const INTEROP_JID: u8 = 245;
pub const FB_JID: u8 = 246;
pub const AD_JID: u8 = 247;
pub const LIST_8: u8 = 248;
pub const LIST_16: u8 = 249;
pub const JID_PAIR: u8 = 250;
pub const HEX_8: u8 = 251;
pub const BINARY_8: u8 = 252;
pub const BINARY_20: u8 = 253;
pub const BINARY_32: u8 = 254;
pub const NIBBLE_8: u8 = 255;
pub const PACKED_MAX: usize = 127;

/// `TOKEN_MAP`: a double-byte entry replaces a single-byte one with the same text, as in the TypeScript loop.
static TOKEN_MAP: LazyLock<HashMap<&'static str, (Option<u8>, u8)>> = LazyLock::new(|| {
    let mut map = HashMap::new();
    for (i, token) in SINGLE_BYTE_TOKENS.iter().enumerate() {
        map.insert(*token, (None, i as u8));
    }
    for (dict, tokens) in DOUBLE_BYTE_TOKENS.iter().enumerate() {
        for (i, token) in tokens.iter().enumerate() {
            map.insert(*token, (Some(dict as u8), i as u8));
        }
    }
    map
});

/// Encodes a node with the leading 0 byte (no compression), as `encodeBinaryNode` does.
pub fn encode_node(node: &Node) -> Result<Vec<u8>, BinaryError> {
    let mut out = vec![0u8];
    encode_inner(node, &mut out)?;
    Ok(out)
}

fn write_byte_length(out: &mut Vec<u8>, length: usize) -> Result<(), BinaryError> {
    if length as u64 >= 4_294_967_296 {
        return Err(BinaryError::Invalid(format!(
            "string too large to encode: {length}"
        )));
    }
    if length >= 1 << 20 {
        out.push(BINARY_32);
        out.extend_from_slice(&(length as u32).to_be_bytes());
    } else if length >= 256 {
        out.push(BINARY_20);
        out.push(((length >> 16) & 0x0f) as u8);
        out.push(((length >> 8) & 0xff) as u8);
        out.push((length & 0xff) as u8);
    } else {
        out.push(BINARY_8);
        out.push(length as u8);
    }
    Ok(())
}

fn write_string_raw(out: &mut Vec<u8>, text: &str) -> Result<(), BinaryError> {
    write_byte_length(out, text.len())?;
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn write_jid(out: &mut Vec<u8>, jid: &FullJid) -> Result<(), BinaryError> {
    if let Some(device) = jid.device {
        out.push(AD_JID);
        out.push((jid.domain_type.unwrap_or(0) & 0xff) as u8);
        out.push((device.unwrap_or(0) & 0xff) as u8);
        write_string(out, Some(&jid.user))?;
    } else {
        out.push(JID_PAIR);
        if !jid.user.is_empty() {
            write_string(out, Some(&jid.user))?;
        } else {
            out.push(LIST_EMPTY);
        }
        write_string(out, Some(&jid.server))?;
    }
    Ok(())
}

fn pack_nibble(c: char) -> Result<u8, BinaryError> {
    match c {
        '-' => Ok(10),
        '.' => Ok(11),
        '\0' => Ok(15),
        '0'..='9' => Ok(c as u8 - b'0'),
        _ => Err(BinaryError::Invalid(format!("invalid byte for nibble \"{c}\""))),
    }
}

fn pack_hex(c: char) -> Result<u8, BinaryError> {
    match c {
        '0'..='9' => Ok(c as u8 - b'0'),
        'A'..='F' => Ok(10 + c as u8 - b'A'),
        'a'..='f' => Ok(10 + c as u8 - b'a'),
        '\0' => Ok(15),
        _ => Err(BinaryError::Invalid(format!("Invalid hex char \"{c}\""))),
    }
}

fn write_packed(out: &mut Vec<u8>, text: &str, nibble: bool) -> Result<(), BinaryError> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > PACKED_MAX {
        return Err(BinaryError::Invalid("Too many bytes to pack".into()));
    }
    out.push(if nibble { NIBBLE_8 } else { HEX_8 });
    let mut rounded = chars.len().div_ceil(2) as u8;
    if !chars.len().is_multiple_of(2) {
        rounded |= 128;
    }
    out.push(rounded);
    let pack = |c: char| if nibble { pack_nibble(c) } else { pack_hex(c) };
    for pair in chars.chunks(2) {
        let high = pack(pair[0])?;
        let low = match pair.get(1) {
            Some(c) => pack(*c)?,
            None => pack('\0')?,
        };
        out.push((high << 4) | low);
    }
    Ok(())
}

fn is_nibble(text: &str) -> bool {
    !text.is_empty()
        && text.encode_utf16().count() <= PACKED_MAX
        && text.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '.')
}

fn is_hex(text: &str) -> bool {
    !text.is_empty()
        && text.encode_utf16().count() <= PACKED_MAX
        && text.chars().all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))
}

fn write_string(out: &mut Vec<u8>, text: Option<&str>) -> Result<(), BinaryError> {
    let Some(text) = text else {
        out.push(LIST_EMPTY);
        return Ok(());
    };
    if text.is_empty() {
        return write_string_raw(out, text);
    }
    if let Some((dict, index)) = TOKEN_MAP.get(text) {
        if let Some(dict) = dict {
            out.push(DICTIONARY_0 + dict);
        }
        out.push(*index);
        return Ok(());
    }
    if is_nibble(text) {
        write_packed(out, text, true)
    } else if is_hex(text) {
        write_packed(out, text, false)
    } else if let Some(jid) = jid_decode(text) {
        write_jid(out, &jid)
    } else {
        write_string_raw(out, text)
    }
}

fn write_list_start(out: &mut Vec<u8>, size: usize) {
    if size == 0 {
        out.push(LIST_EMPTY);
    } else if size < 256 {
        out.push(LIST_8);
        out.push(size as u8);
    } else {
        out.push(LIST_16);
        out.push(((size >> 8) & 0xff) as u8);
        out.push((size & 0xff) as u8);
    }
}

fn encode_inner(node: &Node, out: &mut Vec<u8>) -> Result<(), BinaryError> {
    if node.tag.is_empty() {
        return Err(BinaryError::Invalid(
            "Invalid node: tag cannot be undefined".into(),
        ));
    }
    let has_content = !matches!(node.content, Content::None);
    write_list_start(
        out,
        2 * node.attrs.len() + 1 + usize::from(has_content),
    );
    write_string(out, Some(&node.tag))?;
    for (key, value) in &node.attrs {
        write_string(out, Some(key))?;
        write_string(out, Some(value))?;
    }
    match &node.content {
        Content::None => {}
        Content::Text(text) => write_string(out, Some(text))?,
        Content::Bytes(bytes) => {
            write_byte_length(out, bytes.len())?;
            out.extend_from_slice(bytes);
        }
        Content::Nodes(children) => {
            let valid: Vec<&Node> = children.iter().filter(|c| !c.tag.is_empty()).collect();
            write_list_start(out, valid.len());
            for child in valid {
                encode_inner(child, out)?;
            }
        }
    }
    Ok(())
}
