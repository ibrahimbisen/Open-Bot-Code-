//! Snappy raw block decompression (the format of `snappy::RawUncompress`, which LevelDB uses for compressed blocks).
//! Read only: the migration never writes LevelDB files.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnappyError(pub &'static str);

impl std::fmt::Display for SnappyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "snappy: {}", self.0)
    }
}

/// The largest block the reader accepts (LevelDB blocks are a few KiB; Chromium never writes one near this size).
const MAX_OUTPUT: usize = 256 * 1024 * 1024;

pub fn decompress(input: &[u8]) -> Result<Vec<u8>, SnappyError> {
    let mut cursor = super::coding::Cursor::new(input);
    let expected = cursor.varint32().ok_or(SnappyError("bad length preamble"))? as usize;
    if expected > MAX_OUTPUT {
        return Err(SnappyError("block too large"));
    }
    let mut pos = cursor.position();
    let mut out = Vec::with_capacity(expected);
    while pos < input.len() {
        let tag = input[pos];
        pos += 1;
        match tag & 0b11 {
            0 => {
                let mut len = usize::from(tag >> 2);
                if len >= 60 {
                    let extra = len - 59;
                    let bytes = input.get(pos..pos + extra).ok_or(SnappyError("truncated literal length"))?;
                    pos += extra;
                    len = bytes.iter().rev().fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
                }
                let len = len.checked_add(1).ok_or(SnappyError("literal length overflow"))?;
                let end = pos.checked_add(len).ok_or(SnappyError("literal length overflow"))?;
                let bytes = input.get(pos..end).ok_or(SnappyError("truncated literal"))?;
                if out.len() + len > expected {
                    return Err(SnappyError("output longer than its preamble"));
                }
                out.extend_from_slice(bytes);
                pos = end;
            }
            kind => {
                let (len, offset) = match kind {
                    1 => {
                        let next = *input.get(pos).ok_or(SnappyError("truncated copy"))?;
                        pos += 1;
                        (4 + usize::from((tag >> 2) & 0b111), (usize::from(tag >> 5) << 8) | usize::from(next))
                    }
                    2 => {
                        let bytes = input.get(pos..pos + 2).ok_or(SnappyError("truncated copy"))?;
                        pos += 2;
                        (1 + usize::from(tag >> 2), usize::from(u16::from_le_bytes([bytes[0], bytes[1]])))
                    }
                    _ => {
                        let bytes = input.get(pos..pos + 4).ok_or(SnappyError("truncated copy"))?;
                        pos += 4;
                        let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
                        (1 + usize::from(tag >> 2), offset)
                    }
                };
                if offset == 0 || offset > out.len() {
                    return Err(SnappyError("copy offset out of range"));
                }
                if out.len() + len > expected {
                    return Err(SnappyError("output longer than its preamble"));
                }
                let start = out.len() - offset;
                for i in 0..len {
                    let byte = out[start + i];
                    out.push(byte);
                }
            }
        }
    }
    if out.len() != expected {
        return Err(SnappyError("output shorter than its preamble"));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A tiny Snappy compressor for tests: literals and copies with 1-, 2- and 4-byte offsets, chosen by a greedy
    /// match of at least 4 bytes. Not the real encoder, but every element kind of the format appears.
    pub fn compress_for_tests(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        super::super::coding::put_varint64(&mut out, input.len() as u64);
        let mut literal_start = 0;
        let mut pos = 0;
        while pos < input.len() {
            let mut best = (0usize, 0usize);
            let window_start = pos.saturating_sub(70_000);
            for candidate in window_start..pos {
                let mut len = 0;
                while pos + len < input.len() && input[candidate + len] == input[pos + len] && len < 64 {
                    len += 1;
                }
                if len > best.1 {
                    best = (pos - candidate, len);
                }
            }
            if best.1 >= 4 {
                emit_literal(&mut out, &input[literal_start..pos]);
                emit_copy(&mut out, best.0, best.1);
                pos += best.1;
                literal_start = pos;
            } else {
                pos += 1;
            }
        }
        emit_literal(&mut out, &input[literal_start..]);
        out
    }

    fn emit_literal(out: &mut Vec<u8>, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let n = bytes.len() - 1;
        if n < 60 {
            out.push((n as u8) << 2);
        } else if n < 256 {
            out.push(60 << 2);
            out.push(n as u8);
        } else if n < 65_536 {
            out.push(61 << 2);
            out.extend_from_slice(&(n as u16).to_le_bytes());
        } else {
            out.push(63 << 2);
            out.extend_from_slice(&(n as u32).to_le_bytes());
        }
        out.extend_from_slice(bytes);
    }

    fn emit_copy(out: &mut Vec<u8>, offset: usize, len: usize) {
        if (4..12).contains(&len) && offset < 2048 {
            out.push(1 | (((len - 4) as u8) << 2) | (((offset >> 8) as u8) << 5));
            out.push(offset as u8);
        } else if offset < 65_536 {
            out.push(2 | (((len - 1) as u8) << 2));
            out.extend_from_slice(&(offset as u16).to_le_bytes());
        } else {
            out.push(3 | (((len - 1) as u8) << 2));
            out.extend_from_slice(&(offset as u32).to_le_bytes());
        }
    }

    #[test]
    fn decodes_literals_and_every_copy_kind() {
        let mut input = Vec::new();
        input.extend_from_slice(b"abcdabcdabcdabcd");
        input.extend((0..300u32).map(|i| (i % 251) as u8));
        input.extend_from_slice(&input.clone()[..200]);
        input.extend(std::iter::repeat_n(b'z', 5000));
        input.extend((0..70_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
        input.extend_from_slice(b"abcdabcdabcdabcd");
        let compressed = compress_for_tests(&input);
        assert!(compressed.len() < input.len());
        assert_eq!(decompress(&compressed).unwrap(), input);
    }

    #[test]
    fn decodes_a_block_from_the_reference_encoder() {
        let hello = [0x0b, 0x14, b'h', b'e', b'l', b'l', b'o', b' ', 0x05, 0x06];
        assert_eq!(decompress(&hello).unwrap(), b"hello hello");
        let one_byte_offset = [0x0a, 0x00, b'a', 0x15, 0x01];
        assert_eq!(decompress(&one_byte_offset).unwrap(), b"aaaaaaaaaa");
        let two_byte_offset = [0x0a, 0x00, b'a', 0x22, 0x01, 0x00];
        assert_eq!(decompress(&two_byte_offset).unwrap(), b"aaaaaaaaaa");
        let four_byte_offset = [0x0a, 0x00, b'a', 0x23, 0x01, 0x00, 0x00, 0x00];
        assert_eq!(decompress(&four_byte_offset).unwrap(), b"aaaaaaaaaa");
    }

    #[test]
    fn refuses_bad_input() {
        assert!(decompress(&[]).is_err());
        assert!(decompress(&[0x05, 0x00, b'a']).is_err());
        assert!(decompress(&[0x01, 0x04, b'a', b'b']).is_err());
        assert!(decompress(&[0x04, 0x05, 0x00]).is_err());
        assert!(decompress(&[0x02, 0x00, b'a', 0x01, 0x05]).is_err());
        assert!(decompress(&[0x03, 0x08, b'a', b'b']).is_err());
        assert!(decompress(&[0x80, 0x80, 0x80, 0x80, 0x10]).is_err());
    }
}
