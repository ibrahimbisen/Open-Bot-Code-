use std::collections::BTreeSet;
use std::sync::LazyLock;

pub const MAX_ENTRIES: u64 = 200;
pub const MAX_EXPANDED: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipInvalid;

fn byte(d: &[u8], at: i64) -> u32 {
    if at < 0 { 0 } else { usize::try_from(at).ok().and_then(|i| d.get(i)).map_or(0, |b| u32::from(*b)) }
}

fn b2(d: &[u8], at: i64) -> u32 {
    byte(d, at) | (byte(d, at + 1) << 8)
}

fn b4(d: &[u8], at: i64) -> u32 {
    b2(d, at) | (b2(d, at + 2) << 16)
}

fn b8(d: &[u8], at: i64) -> u64 {
    u64::from(b4(d, at)) + u64::from(b4(d, at + 4)) * 4_294_967_296
}

fn sub(d: &[u8], start: i64, end: i64) -> &[u8] {
    let len = d.len() as i64;
    let start = start.clamp(0, len) as usize;
    let end = end.clamp(0, len) as usize;
    if start >= end { &[] } else { &d[start..end] }
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

pub fn utf8_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_owned()
}

pub fn entry_name(bytes: &[u8], flags: u32) -> String {
    if flags & 0x800 == 0 { latin1(bytes) } else { utf8_text(bytes) }
}

pub fn is_array_index(key: &str) -> bool {
    if key == "0" {
        return true;
    }
    let b = key.as_bytes();
    !b.is_empty() && b.len() <= 10 && b[0] != b'0' && b.iter().all(u8::is_ascii_digit) && key.parse::<u64>().is_ok_and(|n| n <= 4_294_967_294)
}

#[derive(Debug, Default, Clone)]
pub struct JsObject<T> {
    entries: Vec<(String, T)>,
}

impl<T> JsObject<T> {
    pub fn new() -> Self {
        Self { entries: Vec::new() }
    }

    pub fn set(&mut self, key: String, value: T) {
        if key == "__proto__" {
            return;
        }
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.entries.push((key, value)),
        }
    }

    pub fn into_entries(self) -> Vec<(String, T)> {
        let (mut index, other): (Vec<_>, Vec<_>) = self.entries.into_iter().partition(|(k, _)| is_array_index(k));
        index.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
        index.extend(other);
        index
    }
}

pub struct CentralEntry {
    pub compression: u32,
    pub compressed: u64,
    pub original: u64,
    pub name: String,
    pub next: i64,
    pub offset: u64,
}

fn zip64_sizes(d: &[u8], mut at: i64, extra: i64, zip64: bool, sizes: (u64, u64, u64)) -> Result<(u64, u64, u64), ZipInvalid> {
    let (sc, su, off) = sizes;
    let (nsc, nsu, noff) = (sc == 0xFFFF_FFFF, su == 0xFFFF_FFFF, off == 0xFFFF_FFFF);
    let end = at + extra;
    if zip64 && (nsc || nsu || noff) {
        while at + 4 < end {
            if b2(d, at) == 1 {
                let (nsc_n, nsu_n) = (i64::from(nsc), i64::from(nsu));
                return Ok((
                    if nsc { b8(d, at + 4 + 8 * nsu_n) } else { sc },
                    if nsu { b8(d, at + 4) } else { su },
                    if noff { b8(d, at + 4 + 8 * (nsu_n + nsc_n)) } else { off },
                ));
            }
            at += 4 + i64::from(b2(d, at + 2));
        }
        return Err(ZipInvalid);
    }
    Ok((sc, su, off))
}

fn central_entry(d: &[u8], at: i64, zip64: bool) -> Result<CentralEntry, ZipInvalid> {
    let name_len = i64::from(b2(d, at + 28));
    let extra_len = i64::from(b2(d, at + 30));
    let name = entry_name(sub(d, at + 46, at + 46 + name_len), b2(d, at + 8));
    let extra_start = at + 46 + name_len;
    let (compressed, original, offset) =
        zip64_sizes(d, extra_start, extra_len, zip64, (u64::from(b4(d, at + 20)), u64::from(b4(d, at + 24)), u64::from(b4(d, at + 42))))?;
    Ok(CentralEntry {
        compression: b2(d, at + 10),
        compressed,
        original,
        name,
        next: extra_start + extra_len + i64::from(b2(d, at + 32)),
        offset,
    })
}

pub fn unzip_with_limits(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ZipInvalid> {
    let len = data.len() as i64;
    let mut e = len - 22;
    while b4(data, e) != 0x0605_4B50 {
        if e == 0 || len - e > 65558 {
            return Err(ZipInvalid);
        }
        e -= 1;
    }
    let mut count = u64::from(b2(data, e + 8));
    let mut files = JsObject::new();
    if count == 0 {
        return Ok(files.into_entries());
    }
    let mut at = i64::from(b4(data, e + 16));
    let mut zip64 = b4(data, e - 20) == 0x0706_4B50;
    if zip64 {
        let end64 = i64::from(b4(data, e - 12));
        zip64 = b4(data, end64) == 0x0606_4B50;
        if zip64 {
            count = u64::from(b4(data, end64 + 32));
            at = i64::from(b4(data, end64 + 48));
        }
    }
    let (mut seen, mut expanded) = (0u64, 0u64);
    for _ in 0..count {
        let entry = central_entry(data, at, zip64)?;
        let offset = to_i64(entry.offset);
        let start = offset.saturating_add(30 + i64::from(b2(data, offset.saturating_add(26))) + i64::from(b2(data, offset.saturating_add(28))));
        at = entry.next;
        seen += 1;
        expanded = expanded.saturating_add(entry.original);
        if seen > MAX_ENTRIES || expanded > MAX_EXPANDED {
            return Err(ZipInvalid);
        }
        let end = start.saturating_add(to_i64(entry.compressed));
        let bytes = match entry.compression {
            0 => sub(data, start, end).to_vec(),
            8 => inflate_into(sub(data, start, end), usize::try_from(entry.original).map_err(|_| ZipInvalid)?)?,
            _ => return Err(ZipInvalid),
        };
        files.set(entry.name, bytes);
    }
    Ok(files.into_entries())
}

pub fn executable_entries(bytes: &[u8]) -> BTreeSet<String> {
    let len = bytes.len() as i64;
    let mut names = BTreeSet::new();
    let mut end = len - 22;
    while end > 0 && b4(bytes, end) != 0x0605_4B50 {
        end -= 1;
    }
    let mut count = u64::from(b2(bytes, end + 8));
    let mut offset = i64::from(b4(bytes, end + 16));
    if b4(bytes, end - 20) == 0x0706_4B50 && b4(bytes, i64::from(b4(bytes, end - 12))) == 0x0606_4B50 {
        let end64 = i64::from(b4(bytes, end - 12));
        count = u64::from(b4(bytes, end64 + 32));
        offset = i64::from(b4(bytes, end64 + 48));
    }
    let mut index = 0u64;
    while index < count && b4(bytes, offset) == 0x0201_4B50 {
        let os = byte(bytes, offset + 5);
        let name_len = i64::from(b2(bytes, offset + 28));
        let name = entry_name(sub(bytes, offset + 46, offset + 46 + name_len), b2(bytes, offset + 8));
        if (os == 3 || os == 19) && (b4(bytes, offset + 38) >> 16) & 0o111 != 0 {
            names.insert(name);
        }
        offset += 46 + name_len + i64::from(b2(bytes, offset + 30)) + i64::from(b2(bytes, offset + 32));
        index += 1;
    }
    names
}

const LENGTH_EXTRA: [u32; 32] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0, 0, 0, 0];
const DISTANCE_EXTRA: [u32; 32] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 0, 0];
const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn bases(extra: &[u32; 32], mut start: u32) -> [u32; 31] {
    let mut table = [0u32; 31];
    for (i, slot) in table.iter_mut().enumerate() {
        let shift = if i == 0 { 0 } else { extra[i - 1] };
        start += 1 << shift;
        *slot = start & 0xFFFF;
    }
    table
}

struct Tables {
    length_base: [u32; 31],
    distance_base: [u32; 31],
    reverse: Vec<u32>,
    fixed_lengths: Vec<u32>,
    fixed_distances: Vec<u32>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut length_base = bases(&LENGTH_EXTRA, 2);
    length_base[28] = 258;
    let distance_base = bases(&DISTANCE_EXTRA, 0);
    let reverse: Vec<u32> = (0u32..32768)
        .map(|i| {
            let mut x = ((i & 0xAAAA) >> 1) | ((i & 0x5555) << 1);
            x = ((x & 0xCCCC) >> 2) | ((x & 0x3333) << 2);
            x = ((x & 0xF0F0) >> 4) | ((x & 0x0F0F) << 4);
            ((((x & 0xFF00) >> 8) | ((x & 0x00FF) << 8)) >> 1) & 0xFFFF
        })
        .collect();
    let mut lengths = [0u8; 288];
    for (i, slot) in lengths.iter_mut().enumerate() {
        *slot = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    let fixed_lengths = huffman_map(&lengths, 9, &reverse);
    let fixed_distances = huffman_map(&[5u8; 32], 5, &reverse);
    Tables { length_base, distance_base, reverse, fixed_lengths, fixed_distances }
});

fn huffman_map(lengths: &[u8], max_bits: u32, reverse: &[u32]) -> Vec<u32> {
    let mb = max_bits as usize;
    let mut counts = vec![0u32; mb];
    for &len in lengths {
        if len != 0 {
            counts[usize::from(len) - 1] = (counts[usize::from(len) - 1] + 1) & 0xFFFF;
        }
    }
    let mut next = vec![0u32; mb];
    for i in 1..mb {
        next[i] = ((next[i - 1] + counts[i - 1]) << 1) & 0xFFFF;
    }
    let mut map = vec![0u32; 1 << mb];
    let shift_back = 15 - max_bits;
    for (symbol, &len) in lengths.iter().enumerate() {
        if len == 0 {
            continue;
        }
        let value = ((symbol as u32) << 4 | u32::from(len)) & 0xFFFF;
        let free = max_bits - u32::from(len);
        let slot = &mut next[usize::from(len) - 1];
        let mut code = *slot << free;
        *slot = (*slot + 1) & 0xFFFF;
        let last = code | ((1 << free) - 1);
        while code <= last {
            let target = reverse.get(code as usize).map_or(0, |r| r >> shift_back) as usize;
            if let Some(cell) = map.get_mut(target) {
                *cell = value;
            }
            code += 1;
        }
    }
    map
}

fn max_of(values: &[u8]) -> u32 {
    u32::from(values.iter().copied().max().unwrap_or(0))
}

fn bits(d: &[u8], pos: u64, mask: u32) -> u32 {
    let o = to_i64(pos / 8);
    ((byte(d, o) | (byte(d, o + 1) << 8)) >> (pos & 7)) & mask
}

fn bits16(d: &[u8], pos: u64) -> u32 {
    let o = to_i64(pos / 8);
    (byte(d, o) | (byte(d, o + 1) << 8) | (byte(d, o + 2) << 16)) >> (pos & 7)
}

pub fn inflate_into(data: &[u8], size: usize) -> Result<Vec<u8>, ZipInvalid> {
    let mut buf = vec![0u8; size];
    if data.is_empty() {
        return Ok(buf);
    }
    let tables = &*TABLES;
    let total_bits = data.len() as u64 * 8;
    let (mut pos, mut written) = (0u64, 0u64);
    let mut fin = false;
    while !fin {
        fin = bits(data, pos, 1) == 1;
        let kind = bits(data, pos + 1, 3);
        pos += 3;
        let (lengths_map, distances_map, length_bits, distance_bits): (std::borrow::Cow<'_, [u32]>, std::borrow::Cow<'_, [u32]>, u32, u32) = match kind {
            0 => {
                let s = pos.div_ceil(8) + 4;
                let l = u64::from(byte(data, to_i64(s) - 4) | (byte(data, to_i64(s) - 3) << 8));
                let t = s + l;
                if t > data.len() as u64 {
                    return Err(ZipInvalid);
                }
                if written + l > buf.len() as u64 {
                    return Err(ZipInvalid);
                }
                let at = written as usize;
                buf[at..at + l as usize].copy_from_slice(&data[s as usize..t as usize]);
                written += l;
                pos = t * 8;
                continue;
            }
            1 => (tables.fixed_lengths.as_slice().into(), tables.fixed_distances.as_slice().into(), 9, 5),
            2 => {
                let literal_count = bits(data, pos, 31) as usize + 257;
                let code_length_count = bits(data, pos + 10, 15) as usize + 4;
                let total = literal_count + bits(data, pos + 5, 31) as usize + 1;
                pos += 14;
                let mut code_lengths = [0u8; 19];
                for i in 0..code_length_count {
                    code_lengths[CODE_LENGTH_ORDER[i]] = bits(data, pos + i as u64 * 3, 7) as u8;
                }
                pos += code_length_count as u64 * 3;
                let code_bits = max_of(&code_lengths);
                let code_mask = (1u32 << code_bits) - 1;
                let code_map = huffman_map(&code_lengths, code_bits, &tables.reverse);
                let mut all = vec![0u8; total];
                let mut i = 0usize;
                while i < total {
                    let r = code_map[bits(data, pos, code_mask) as usize];
                    pos += u64::from(r & 15);
                    let symbol = r >> 4;
                    if symbol < 16 {
                        all[i] = symbol as u8;
                        i += 1;
                        continue;
                    }
                    let (count, fill) = match symbol {
                        16 => {
                            let n = 3 + bits(data, pos, 3);
                            pos += 2;
                            (n, if i == 0 { 0 } else { all[i - 1] })
                        }
                        17 => {
                            let n = 3 + bits(data, pos, 7);
                            pos += 3;
                            (n, 0)
                        }
                        18 => {
                            let n = 11 + bits(data, pos, 127);
                            pos += 7;
                            (n, 0)
                        }
                        _ => (0, 0),
                    };
                    for _ in 0..count {
                        if let Some(cell) = all.get_mut(i) {
                            *cell = fill;
                        }
                        i += 1;
                    }
                }
                let (literal, distance) = all.split_at(literal_count.min(all.len()));
                let (lb, db) = (max_of(literal), max_of(distance));
                (huffman_map(literal, lb, &tables.reverse).into(), huffman_map(distance, db, &tables.reverse).into(), lb, db)
            }
            _ => return Err(ZipInvalid),
        };
        if pos > total_bits {
            return Err(ZipInvalid);
        }
        let (length_mask, distance_mask) = ((1u32 << length_bits) - 1, (1u32 << distance_bits) - 1);
        loop {
            let c = lengths_map[(bits16(data, pos) & length_mask) as usize];
            let symbol = c >> 4;
            pos += u64::from(c & 15);
            if pos > total_bits || c == 0 {
                return Err(ZipInvalid);
            }
            if symbol < 256 {
                if let Some(cell) = buf.get_mut(written as usize) {
                    *cell = symbol as u8;
                }
                written += 1;
                continue;
            }
            if symbol == 256 {
                break;
            }
            let mut add = u64::from(symbol - 254);
            if symbol > 264 {
                let i = (symbol - 257) as usize;
                let extra = LENGTH_EXTRA[i];
                add = u64::from(bits(data, pos, (1 << extra) - 1) + tables.length_base[i]);
                pos += u64::from(extra);
            }
            let d = distances_map[(bits16(data, pos) & distance_mask) as usize];
            let distance_symbol = (d >> 4) as usize;
            if d == 0 {
                return Err(ZipInvalid);
            }
            pos += u64::from(d & 15);
            let mut distance = tables.distance_base.get(distance_symbol).map(|b| u64::from(*b));
            if distance_symbol > 3 {
                let extra = DISTANCE_EXTRA[distance_symbol];
                distance = distance.map(|dt| dt + u64::from(bits16(data, pos) & ((1 << extra) - 1)));
                pos += u64::from(extra);
            }
            if pos > total_bits {
                return Err(ZipInvalid);
            }
            let end = written + add;
            match distance {
                Some(dt) if written < dt => return Err(ZipInvalid),
                Some(dt) => {
                    while written < end && (written as usize) < buf.len() {
                        buf[written as usize] = buf[(written - dt) as usize];
                        written += 1;
                    }
                }
                None => {
                    while written < end && (written as usize) < buf.len() {
                        buf[written as usize] = 0;
                        written += 1;
                    }
                }
            }
            written = end;
        }
    }
    buf.truncate(usize::try_from(written).unwrap_or(usize::MAX).min(size));
    Ok(buf)
}
