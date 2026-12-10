//! LevelDB sorted tables (`table/format.cc`, `table/block.cc`): the `NNNNNN.ldb` (or old `.sst`) files. Read only.
//! Every entry of every data block is read in file order; the caller merges by sequence number.
use super::coding::{Cursor, crc32c, unmask};
use super::snappy;

pub const FOOTER_SIZE: usize = 48;
pub const TABLE_MAGIC: u64 = 0xdb47_7524_8b80_fb57;
const BLOCK_TRAILER_SIZE: usize = 5;
const NO_COMPRESSION: u8 = 0;
const SNAPPY_COMPRESSION: u8 = 1;
const ZSTD_COMPRESSION: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockHandle {
    pub offset: u64,
    pub size: u64,
}

impl BlockHandle {
    fn decode(cursor: &mut Cursor<'_>) -> Option<Self> {
        Some(Self { offset: cursor.varint64()?, size: cursor.varint64()? })
    }
}

/// An entry of a data block: the internal key (user key + 8-byte tag) and the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableEntry {
    pub internal_key: Vec<u8>,
    pub value: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct TableRead {
    pub entries: Vec<TableEntry>,
    /// Blocks that could not be read (bad checksum, unknown compression, bad layout).
    pub problems: Vec<String>,
}

pub fn read_table(data: &[u8]) -> Result<TableRead, String> {
    if data.len() < FOOTER_SIZE {
        return Err("file is too short to be an sstable".to_owned());
    }
    let footer = &data[data.len() - FOOTER_SIZE..];
    let magic = u64::from_le_bytes(footer[40..48].try_into().map_err(|_| "bad footer")?);
    if magic != TABLE_MAGIC {
        return Err("not an sstable (bad magic number)".to_owned());
    }
    let mut cursor = Cursor::new(&footer[..40]);
    let _metaindex = BlockHandle::decode(&mut cursor).ok_or("bad footer")?;
    let index = BlockHandle::decode(&mut cursor).ok_or("bad footer")?;
    let index_block = read_block(data, index)?;
    let mut read = TableRead::default();
    for (_, handle_bytes) in block_entries(&index_block)? {
        let Some(handle) = BlockHandle::decode(&mut Cursor::new(&handle_bytes)) else {
            read.problems.push("bad block handle in the index".to_owned());
            continue;
        };
        match read_block(data, handle).and_then(|block| block_entries(&block)) {
            Ok(entries) => read
                .entries
                .extend(entries.into_iter().map(|(internal_key, value)| TableEntry { internal_key, value })),
            Err(problem) => read.problems.push(format!("data block at offset {}: {problem}", handle.offset)),
        }
    }
    Ok(read)
}

fn read_block(data: &[u8], handle: BlockHandle) -> Result<Vec<u8>, String> {
    let start = usize::try_from(handle.offset).map_err(|_| "block offset too large")?;
    let size = usize::try_from(handle.size).map_err(|_| "block size too large")?;
    let end = start.checked_add(size).and_then(|e| e.checked_add(BLOCK_TRAILER_SIZE)).ok_or("block out of range")?;
    let raw = data.get(start..end).ok_or("truncated block read")?;
    let (contents, trailer) = raw.split_at(size);
    let kind = trailer[0];
    let stored = u32::from_le_bytes([trailer[1], trailer[2], trailer[3], trailer[4]]);
    let mut crc_input = Vec::with_capacity(size + 1);
    crc_input.extend_from_slice(contents);
    crc_input.push(kind);
    if crc32c(&crc_input) != unmask(stored) {
        return Err("block checksum mismatch".to_owned());
    }
    match kind {
        NO_COMPRESSION => Ok(contents.to_vec()),
        SNAPPY_COMPRESSION => snappy::decompress(contents).map_err(|e| e.to_string()),
        ZSTD_COMPRESSION => Err("zstd-compressed block (not supported)".to_owned()),
        other => Err(format!("unknown block compression {other}")),
    }
}

/// A key and its value.
type Entry = (Vec<u8>, Vec<u8>);

/// All entries of a block, with the prefix compression undone.
fn block_entries(block: &[u8]) -> Result<Vec<Entry>, String> {
    if block.len() < 4 {
        return Err("block too small".to_owned());
    }
    let restarts = u32::from_le_bytes(block[block.len() - 4..].try_into().map_err(|_| "bad block")?) as usize;
    let restart_bytes = restarts.checked_mul(4).and_then(|n| n.checked_add(4)).ok_or("bad restart count")?;
    if restart_bytes > block.len() {
        return Err("bad restart count".to_owned());
    }
    let limit = block.len() - restart_bytes;
    let mut cursor = Cursor::new(&block[..limit]);
    let mut key: Vec<u8> = Vec::new();
    let mut out = Vec::new();
    while !cursor.is_empty() {
        let shared = cursor.varint32().ok_or("bad entry")? as usize;
        let non_shared = cursor.varint32().ok_or("bad entry")? as usize;
        let value_len = cursor.varint32().ok_or("bad entry")? as usize;
        if shared > key.len() {
            return Err("bad entry (shared prefix longer than the last key)".to_owned());
        }
        key.truncate(shared);
        key.extend_from_slice(cursor.bytes(non_shared).ok_or("bad entry")?);
        let value = cursor.bytes(value_len).ok_or("bad entry")?.to_vec();
        out.push((key.clone(), value));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::coding::{mask, put_varint64};
    use super::*;

    fn block(entries: &[(Vec<u8>, Vec<u8>)], restart_interval: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut restarts = Vec::new();
        let mut last: Vec<u8> = Vec::new();
        for (i, (key, value)) in entries.iter().enumerate() {
            let shared = if i % restart_interval == 0 {
                restarts.push(out.len() as u32);
                0
            } else {
                last.iter().zip(key).take_while(|(a, b)| a == b).count()
            };
            put_varint64(&mut out, shared as u64);
            put_varint64(&mut out, (key.len() - shared) as u64);
            put_varint64(&mut out, value.len() as u64);
            out.extend_from_slice(&key[shared..]);
            out.extend_from_slice(value);
            last.clone_from(key);
        }
        if restarts.is_empty() {
            restarts.push(0);
        }
        for restart in &restarts {
            out.extend_from_slice(&restart.to_le_bytes());
        }
        out.extend_from_slice(&(restarts.len() as u32).to_le_bytes());
        out
    }

    fn push_block(file: &mut Vec<u8>, contents: &[u8], compress: bool) -> BlockHandle {
        let (body, kind) = if compress {
            (super::super::snappy::tests::compress_for_tests(contents), SNAPPY_COMPRESSION)
        } else {
            (contents.to_vec(), NO_COMPRESSION)
        };
        let handle = BlockHandle { offset: file.len() as u64, size: body.len() as u64 };
        let mut crc_input = body.clone();
        crc_input.push(kind);
        file.extend_from_slice(&body);
        file.push(kind);
        file.extend_from_slice(&mask(crc32c(&crc_input)).to_le_bytes());
        handle
    }

    fn handle_bytes(handle: BlockHandle) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint64(&mut out, handle.offset);
        put_varint64(&mut out, handle.size);
        out
    }

    pub fn internal_key(user_key: &[u8], sequence: u64, is_value: bool) -> Vec<u8> {
        let mut key = user_key.to_vec();
        key.extend_from_slice(&((sequence << 8) | u64::from(is_value)).to_le_bytes());
        key
    }

    /// A LevelDB table for tests: the entries split into data blocks of `per_block` entries.
    pub fn build_table(entries: &[(Vec<u8>, Vec<u8>)], per_block: usize, compress: bool) -> Vec<u8> {
        let mut file = Vec::new();
        let mut index = Vec::new();
        for chunk in entries.chunks(per_block.max(1)) {
            let handle = push_block(&mut file, &block(chunk, 4), compress);
            index.push((chunk.last().map(|e| e.0.clone()).unwrap_or_default(), handle_bytes(handle)));
        }
        let metaindex = push_block(&mut file, &block(&[], 16), false);
        let index_handle = push_block(&mut file, &block(&index, 1), false);
        let mut footer = Vec::new();
        footer.extend(handle_bytes(metaindex));
        footer.extend(handle_bytes(index_handle));
        footer.resize(40, 0);
        footer.extend_from_slice(&TABLE_MAGIC.to_le_bytes());
        file.extend(footer);
        file
    }

    fn sample(n: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
        (0..n)
            .map(|i| (internal_key(format!("key-{i:05}").as_bytes(), i + 1, true), format!("value {i} {}", "x".repeat((i % 40) as usize)).into_bytes()))
            .collect()
    }

    #[test]
    fn reads_plain_and_snappy_tables() {
        let entries = sample(500);
        for compress in [false, true] {
            let table = build_table(&entries, 37, compress);
            let read = read_table(&table).unwrap();
            assert!(read.problems.is_empty(), "{:?}", read.problems);
            let got: Vec<(Vec<u8>, Vec<u8>)> = read.entries.into_iter().map(|e| (e.internal_key, e.value)).collect();
            assert_eq!(got, entries);
        }
    }

    #[test]
    fn a_damaged_data_block_is_reported_and_the_others_are_read() {
        let entries = sample(100);
        let mut table = build_table(&entries, 10, false);
        table[5] ^= 0x55;
        let read = read_table(&table).unwrap();
        assert_eq!(read.problems.len(), 1);
        assert_eq!(read.entries.len(), 90);
    }

    #[test]
    fn refuses_files_that_are_not_tables() {
        assert!(read_table(b"short").is_err());
        assert!(read_table(&[0u8; 100]).is_err());
        let mut table = build_table(&sample(3), 10, false);
        let len = table.len();
        table[len - 60] ^= 0xff;
        assert!(read_table(&table).is_err());
    }
}
