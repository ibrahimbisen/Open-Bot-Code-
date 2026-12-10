//! LevelDB log files (`db/log_reader.cc`, `db/log_format.h`): the write-ahead `NNNNNN.log` and the `MANIFEST-NNNNNN`
//! files. Records are split over 32 KiB blocks; each fragment has a masked CRC-32C. Like LevelDB without
//! `paranoid_checks`, a damaged fragment drops the rest of its block and the reader goes on; a record cut off at the
//! end of the file (the writer stopped) is dropped without a report.
use super::coding::{Cursor, crc32c, unmask};

pub const BLOCK_SIZE: usize = 32 * 1024;
pub const HEADER_SIZE: usize = 7;

const ZERO: u8 = 0;
const FULL: u8 = 1;
const FIRST: u8 = 2;
const MIDDLE: u8 = 3;
const LAST: u8 = 4;

#[derive(Debug, Default)]
pub struct LogRead {
    pub records: Vec<Vec<u8>>,
    /// Damage found (each line names the file offset). A record cut off at the end is not damage.
    pub problems: Vec<String>,
}

pub fn read_records(data: &[u8]) -> LogRead {
    let mut read = LogRead::default();
    let mut fragment: Option<Vec<u8>> = None;
    // After damage, the tail fragments of a record whose start was dropped are skipped without a second report.
    let mut skipping = false;
    let mut block_start = 0;
    while block_start < data.len() {
        let block = &data[block_start..data.len().min(block_start + BLOCK_SIZE)];
        let at_end = block_start + block.len() >= data.len();
        let mut pos = 0;
        while pos + HEADER_SIZE <= block.len() {
            let header = &block[pos..pos + HEADER_SIZE];
            let stored = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
            let length = usize::from(u16::from_le_bytes([header[4], header[5]]));
            let kind = header[6];
            if kind == ZERO && length == 0 {
                break;
            }
            let body_start = pos + HEADER_SIZE;
            let Some(body) = block.get(body_start..body_start + length) else {
                if !at_end {
                    read.problems.push(format!("bad record length at offset {}", block_start + pos));
                    fragment = None;
                    skipping = true;
                }
                break;
            };
            let mut crc_input = Vec::with_capacity(length + 1);
            crc_input.push(kind);
            crc_input.extend_from_slice(body);
            if crc32c(&crc_input) != unmask(stored) {
                read.problems.push(format!("checksum mismatch at offset {}", block_start + pos));
                fragment = None;
                skipping = true;
                break;
            }
            pos = body_start + length;
            if skipping && matches!(kind, MIDDLE | LAST) {
                continue;
            }
            skipping = false;
            match kind {
                FULL => {
                    if fragment.take().is_some() {
                        read.problems.push(format!("partial record without end at offset {}", block_start + pos));
                    }
                    read.records.push(body.to_vec());
                }
                FIRST => {
                    if fragment.replace(body.to_vec()).is_some() {
                        read.problems.push(format!("partial record without end at offset {}", block_start + pos));
                    }
                }
                MIDDLE => match fragment.as_mut() {
                    Some(buffer) => buffer.extend_from_slice(body),
                    None => read.problems.push(format!("missing start of fragmented record at offset {}", block_start + pos)),
                },
                LAST => match fragment.take() {
                    Some(mut buffer) => {
                        buffer.extend_from_slice(body);
                        read.records.push(buffer);
                    }
                    None => read.problems.push(format!("missing start of fragmented record at offset {}", block_start + pos)),
                },
                other => {
                    read.problems.push(format!("unknown record type {other} at offset {}", block_start + pos));
                    fragment = None;
                }
            }
        }
        block_start += BLOCK_SIZE;
    }
    read
}

/// One operation of a `WriteBatch` (`db/write_batch.cc`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchOp {
    pub sequence: u64,
    pub key: Vec<u8>,
    /// None: a deletion.
    pub value: Option<Vec<u8>>,
}

const TYPE_DELETION: u8 = 0;
const TYPE_VALUE: u8 = 1;

/// Decodes a `WriteBatch` record: sequence (fixed64), count (fixed32), then the operations.
pub fn decode_batch(record: &[u8]) -> Result<Vec<BatchOp>, String> {
    let mut cursor = Cursor::new(record);
    let sequence = cursor.fixed64().ok_or("write batch too small")?;
    let count = cursor.fixed32().ok_or("write batch too small")?;
    let mut ops = Vec::with_capacity(count.min(1 << 16) as usize);
    let mut next = sequence;
    while !cursor.is_empty() {
        let tag = cursor.u8().ok_or("bad write batch")?;
        let key = cursor.length_prefixed().ok_or("bad write batch put/delete")?.to_vec();
        let value = match tag {
            TYPE_VALUE => Some(cursor.length_prefixed().ok_or("bad write batch put")?.to_vec()),
            TYPE_DELETION => None,
            _ => return Err(format!("unknown write batch tag {tag}")),
        };
        ops.push(BatchOp { sequence: next, key, value });
        next += 1;
    }
    if ops.len() as u64 != u64::from(count) {
        return Err("write batch has wrong count".to_owned());
    }
    Ok(ops)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::coding::{mask, put_varint64};
    use super::*;

    /// A LevelDB log writer for tests (`db/log_writer.cc`).
    pub struct LogWriter {
        pub data: Vec<u8>,
    }

    impl LogWriter {
        pub fn new() -> Self {
            Self { data: Vec::new() }
        }

        pub fn add(&mut self, record: &[u8]) {
            let mut left = record;
            let mut begin = true;
            loop {
                let leftover = BLOCK_SIZE - self.data.len() % BLOCK_SIZE;
                if leftover < HEADER_SIZE {
                    self.data.extend(std::iter::repeat_n(0u8, leftover));
                    continue;
                }
                let avail = BLOCK_SIZE - self.data.len() % BLOCK_SIZE - HEADER_SIZE;
                let len = left.len().min(avail);
                let end = len == left.len();
                let kind = match (begin, end) {
                    (true, true) => FULL,
                    (true, false) => FIRST,
                    (false, true) => LAST,
                    (false, false) => MIDDLE,
                };
                let mut crc_input = vec![kind];
                crc_input.extend_from_slice(&left[..len]);
                self.data.extend_from_slice(&mask(crc32c(&crc_input)).to_le_bytes());
                self.data.extend_from_slice(&(len as u16).to_le_bytes());
                self.data.push(kind);
                self.data.extend_from_slice(&left[..len]);
                left = &left[len..];
                begin = false;
                if end {
                    break;
                }
            }
        }
    }

    pub fn batch(sequence: u64, ops: &[(&[u8], Option<&[u8]>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&sequence.to_le_bytes());
        out.extend_from_slice(&(ops.len() as u32).to_le_bytes());
        for (key, value) in ops {
            out.push(if value.is_some() { TYPE_VALUE } else { TYPE_DELETION });
            put_varint64(&mut out, key.len() as u64);
            out.extend_from_slice(key);
            if let Some(value) = value {
                put_varint64(&mut out, value.len() as u64);
                out.extend_from_slice(value);
            }
        }
        out
    }

    #[test]
    fn reads_small_and_fragmented_records() {
        let mut writer = LogWriter::new();
        let big: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
        writer.add(b"one");
        writer.add(&big);
        writer.add(b"");
        writer.add(b"three");
        let read = read_records(&writer.data);
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        assert_eq!(read.records, vec![b"one".to_vec(), big, Vec::new(), b"three".to_vec()]);
    }

    #[test]
    fn a_record_cut_off_at_the_end_is_dropped_quietly() {
        let mut writer = LogWriter::new();
        writer.add(b"kept");
        writer.add(&vec![7u8; 50_000]);
        let cut = &writer.data[..writer.data.len() - 10];
        let read = read_records(cut);
        assert_eq!(read.records, vec![b"kept".to_vec()]);
        assert!(read.problems.is_empty());
    }

    #[test]
    fn a_damaged_fragment_drops_the_rest_of_its_block_only() {
        let mut writer = LogWriter::new();
        writer.add(b"first");
        writer.add(b"second");
        while writer.data.len() < BLOCK_SIZE {
            writer.add(&[1u8; 1000]);
        }
        writer.add(b"after");
        let mut data = writer.data.clone();
        data[HEADER_SIZE + 1] ^= 0xff;
        let read = read_records(&data);
        assert_eq!(read.problems.len(), 1, "{:?}", read.problems);
        assert!(read.records.contains(&b"after".to_vec()));
        assert!(!read.records.contains(&b"first".to_vec()));
        assert!(!read.records.contains(&b"second".to_vec()));
    }

    #[test]
    fn batches_round_trip_and_bad_ones_are_refused() {
        let record = batch(41, &[(b"a", Some(b"1")), (b"b", None), (b"c", Some(b""))]);
        let ops = decode_batch(&record).unwrap();
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0], BatchOp { sequence: 41, key: b"a".to_vec(), value: Some(b"1".to_vec()) });
        assert_eq!(ops[1], BatchOp { sequence: 42, key: b"b".to_vec(), value: None });
        assert_eq!(ops[2].sequence, 43);
        let mut wrong_count = record.clone();
        wrong_count[8] = 5;
        assert!(decode_batch(&wrong_count).is_err());
        assert!(decode_batch(&record[..record.len() - 1]).is_err());
        assert!(decode_batch(&[0u8; 5]).is_err());
    }
}
