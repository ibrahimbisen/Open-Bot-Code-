//! Chromium's IndexedDB on LevelDB (`content/browser/indexed_db/indexed_db_leveldb_coding.cc`,
//! `indexed_db_backing_store.cc`), read only, for the renderer's `codebot-backdrops` database.
//!
//! Layout of one origin (`IndexedDB/<scheme>_<host>_<port>.indexeddb.leveldb` and the blob folder
//! `.indexeddb.blob`): every key starts with a prefix (database id, object store id, index id). Global metadata
//! (`0,0,0`) maps database names to ids (type 201); database metadata (`db,0,0`) maps object store names to ids
//! (type 200). Records are `db,store,1` + encoded key; their blobs are listed under `db,store,3` + encoded key.
//! A record value is a varint version, then Blink's serialized value (V8 `ValueSerializer` inside a Blink envelope).
//! Blobs are host objects that point into the record's blob list; each blob is a file
//! `<blob folder>/<db id>/<second byte of the blob number, hex>/<blob number, hex>`.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::js_string::JsString;
use crate::leveldb::{self, coding::Cursor, snappy};

/// A decoded value of the subset that the app stores.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(JsString),
    Object(Vec<(JsString, Value)>),
    Array(Vec<Value>),
    /// A blob, by its index in the record's blob list.
    Blob(u64),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        let Value::Object(fields) = self else { return None };
        let key = JsString::from_str_units(key);
        fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::String(s) => Some(s.to_string_lossy()),
            _ => None,
        }
    }
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobInfo {
    pub is_file: bool,
    pub blob_number: u64,
    pub mime_type: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub key: Vec<u8>,
    pub value: Value,
    pub blobs: Vec<BlobInfo>,
}

#[derive(Debug, Default)]
pub struct StoreRead {
    pub database_id: Option<u64>,
    pub records: Vec<Record>,
    pub problems: Vec<String>,
}

/// One backdrop of the renderer (`src/renderer/src/custom-backdrops.ts`).
#[derive(Debug, Clone, PartialEq)]
pub struct BackdropRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub mime_type: String,
    pub created_at: f64,
    pub blob_path: PathBuf,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct BackdropRead {
    pub backdrops: Vec<BackdropRecord>,
    pub problems: Vec<String>,
}

pub const BACKDROP_DATABASE: &str = "codebot-backdrops";
pub const BACKDROP_STORE: &str = "backdrops";

/// Reads the backdrops of `origin` (missing database: none).
pub fn read_backdrops(user_data: &Path, origin: &str) -> Result<BackdropRead, String> {
    let folder = crate::paths::indexeddb_folder(origin).ok_or("bad origin")?;
    let db_dir = user_data.join("IndexedDB").join(&folder);
    if !db_dir.is_dir() {
        return Ok(BackdropRead::default());
    }
    let blob_dir = user_data.join("IndexedDB").join(folder.replace(".indexeddb.leveldb", ".indexeddb.blob"));
    let read = read_store(&db_dir, origin, BACKDROP_DATABASE, BACKDROP_STORE)?;
    let mut out = BackdropRead { problems: read.problems, ..BackdropRead::default() };
    let Some(database_id) = read.database_id else { return Ok(out) };
    for record in read.records {
        let text = |name: &str| record.value.get(name).and_then(Value::as_text);
        let (Some(id), Some(name), Some(kind), Some(mime_type), Some(created_at), Some(Value::Blob(index))) = (
            text("id"),
            text("name"),
            text("kind"),
            text("mimeType"),
            record.value.get("createdAt").and_then(Value::as_number),
            record.value.get("blob"),
        ) else {
            out.problems.push(format!("a backdrop record of another shape was skipped ({} bytes of key)", record.key.len()));
            continue;
        };
        let Some(blob) = usize::try_from(*index).ok().and_then(|i| record.blobs.get(i)) else {
            out.problems.push(format!("backdrop {id:?}: its blob is not in the blob list"));
            continue;
        };
        let blob_path = blob_file(&blob_dir, database_id, blob.blob_number);
        let size = match (blob.size, std::fs::metadata(&blob_path)) {
            (Some(size), _) => size,
            (None, Ok(meta)) => meta.len(),
            (None, Err(error)) => {
                out.problems.push(format!("backdrop {id:?}: {error}"));
                continue;
            }
        };
        out.backdrops.push(BackdropRecord { id, name, kind, mime_type, created_at, blob_path, size });
    }
    out.backdrops.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
    Ok(out)
}

/// `<blob folder>/<db id hex>/<(n >> 8) & 0xff, 2 hex digits>/<n hex>`.
pub fn blob_file(blob_dir: &Path, database_id: u64, blob_number: u64) -> PathBuf {
    blob_dir.join(format!("{database_id:x}")).join(format!("{:02x}", (blob_number >> 8) & 0xff)).join(format!("{blob_number:x}"))
}

/// Reads all records of one object store.
pub fn read_store(dir: &Path, origin: &str, database: &str, store: &str) -> Result<StoreRead, String> {
    let snapshot = leveldb::read_db(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut out = StoreRead { problems: snapshot.problems, ..StoreRead::default() };
    let mut database_name_key = encode_prefix(0, 0, 0);
    database_name_key.push(201);
    database_name_key.extend(encode_string_with_length(&JsString::from_str_units(origin)));
    database_name_key.extend(encode_string_with_length(&JsString::from_str_units(database)));
    let database_id = match snapshot.entries.get(&database_name_key) {
        Some(value) => Cursor::new(value).varint64().ok_or("bad database id")?,
        None => {
            match find_database_by_name(&snapshot.entries, database) {
                Some(id) => id,
                None => return Ok(out),
            }
        }
    };
    out.database_id = Some(database_id);
    let mut store_name_key = encode_prefix(database_id, 0, 0);
    store_name_key.push(200);
    store_name_key.extend(encode_string_with_length(&JsString::from_str_units(store)));
    let Some(store_id) = snapshot.entries.get(&store_name_key).and_then(|v| Cursor::new(v).varint64()) else {
        out.problems.push(format!("database {database:?} has no object store {store:?}"));
        return Ok(out);
    };
    let data_prefix = encode_prefix(database_id, store_id, 1);
    let blob_prefix = encode_prefix(database_id, store_id, 3);
    let mut blob_lists: BTreeMap<Vec<u8>, Vec<BlobInfo>> = BTreeMap::new();
    for (key, value) in snapshot.entries.range(blob_prefix.clone()..) {
        let Some(user_key) = key.strip_prefix(blob_prefix.as_slice()) else { break };
        match decode_blob_infos(value) {
            Ok(list) => {
                blob_lists.insert(user_key.to_vec(), list);
            }
            Err(problem) => out.problems.push(format!("blob list: {problem}")),
        }
    }
    for (key, value) in snapshot.entries.range(data_prefix.clone()..) {
        let Some(user_key) = key.strip_prefix(data_prefix.as_slice()) else { break };
        let blobs = blob_lists.get(user_key).cloned().unwrap_or_default();
        match decode_record_value(value, &blobs) {
            Ok(value) => out.records.push(Record { key: user_key.to_vec(), value, blobs }),
            Err(problem) => out.problems.push(format!("record skipped: {problem}")),
        }
    }
    Ok(out)
}

fn find_database_by_name(entries: &BTreeMap<Vec<u8>, Vec<u8>>, database: &str) -> Option<u64> {
    let mut prefix = encode_prefix(0, 0, 0);
    prefix.push(201);
    let wanted = encode_string_with_length(&JsString::from_str_units(database));
    entries.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).find_map(|(key, value)| {
        let mut cursor = Cursor::new(&key[prefix.len()..]);
        let origin_len = cursor.varint64()? as usize;
        cursor.bytes(origin_len.checked_mul(2)?)?;
        (cursor.rest() == wanted.as_slice()).then(|| Cursor::new(value).varint64()).flatten()
    })
}

/// `KeyPrefix::Encode`: one byte of id widths, then the ids (little endian, shortest form).
pub fn encode_prefix(database_id: u64, store_id: u64, index_id: u64) -> Vec<u8> {
    let width = |n: u64| (8 - (n.leading_zeros() / 8) as usize).max(1);
    let (d, s, i) = (width(database_id), width(store_id), width(index_id));
    let mut out = vec![(((d - 1) << 5) | ((s - 1) << 2) | (i - 1)) as u8];
    out.extend_from_slice(&database_id.to_le_bytes()[..d]);
    out.extend_from_slice(&store_id.to_le_bytes()[..s]);
    out.extend_from_slice(&index_id.to_le_bytes()[..i]);
    out
}

/// `EncodeStringWithLength`: varint count of UTF-16 units, then the units big endian.
pub fn encode_string_with_length(text: &JsString) -> Vec<u8> {
    let mut out = Vec::new();
    leveldb::coding::put_varint64(&mut out, text.len() as u64);
    for unit in &text.0 {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    out
}

fn decode_string_with_length(cursor: &mut Cursor<'_>) -> Option<JsString> {
    let len = cursor.varint64()? as usize;
    let bytes = cursor.bytes(len.checked_mul(2)?)?;
    Some(JsString(bytes.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect()))
}

/// The blob list of a record (`DecodeBlobInfos`): per blob a bool (is a file), the blob number, the type, then the
/// size (a blob) or the file name and its time (a file).
pub fn decode_blob_infos(bytes: &[u8]) -> Result<Vec<BlobInfo>, String> {
    let mut cursor = Cursor::new(bytes);
    let mut out = Vec::new();
    while !cursor.is_empty() {
        let is_file = cursor.u8().ok_or("truncated blob list")? != 0;
        let blob_number = cursor.varint64().ok_or("truncated blob list")?;
        let mime_type = decode_string_with_length(&mut cursor).ok_or("truncated blob type")?.to_string_lossy();
        let size = if is_file {
            decode_string_with_length(&mut cursor).ok_or("truncated file name")?;
            cursor.varint64().ok_or("truncated file time")?;
            None
        } else {
            Some(cursor.varint64().ok_or("truncated blob size")?)
        };
        out.push(BlobInfo { is_file, blob_number, mime_type, size });
    }
    Ok(out)
}

const WRAPPER_VERSION_TAG: u8 = 0xff;
const WRAPPER_REQUIRES_PROCESSING: u8 = 0x11;
const WRAPPER_REPLACE_WITH_BLOB: u8 = 0x01;
const WRAPPER_COMPRESSED_SNAPPY: u8 = 0x02;

/// A record value: varint version, then the serialized value (maybe compressed, or moved into a blob when large).
fn decode_record_value(bytes: &[u8], blobs: &[BlobInfo]) -> Result<Value, String> {
    let mut cursor = Cursor::new(bytes);
    cursor.varint64().ok_or("record without version")?;
    let data = cursor.rest();
    if data.len() >= 3 && data[0] == WRAPPER_VERSION_TAG && data[1] == WRAPPER_REQUIRES_PROCESSING {
        match data[2] {
            WRAPPER_COMPRESSED_SNAPPY => {
                let raw = snappy::decompress(&data[3..]).map_err(|e| e.to_string())?;
                return decode_serialized(&raw);
            }
            WRAPPER_REPLACE_WITH_BLOB => {
                let _ = blobs;
                return Err("a value stored as a blob (larger than the wrap limit) is not read".to_owned());
            }
            _ => {}
        }
    }
    decode_serialized(data)
}

const BLINK_VERSION_TAG: u8 = 0xff;
const BLINK_TRAILER_OFFSET_TAG: u8 = 0xfe;

/// Blink's envelope (`SerializedScriptValue`): version tag and version, an optional trailer offset (12 bytes), then
/// the V8 stream (its own version tag and version).
pub fn decode_serialized(bytes: &[u8]) -> Result<Value, String> {
    let mut cursor = Cursor::new(bytes);
    if bytes.first() == Some(&BLINK_VERSION_TAG) {
        cursor.u8();
        cursor.varint32().ok_or("bad Blink version")?;
        if cursor.rest().first() == Some(&BLINK_TRAILER_OFFSET_TAG) {
            cursor.u8();
            cursor.bytes(12).ok_or("bad trailer offset")?;
        }
    }
    if cursor.rest().first() == Some(&0xff) {
        cursor.u8();
        cursor.varint32().ok_or("bad V8 version")?;
    }
    let mut decoder = V8Decoder { cursor, objects: Vec::new() };
    decoder.value(0)
}

struct V8Decoder<'a> {
    cursor: Cursor<'a>,
    objects: Vec<Value>,
}

const MAX_DEPTH: usize = 64;

impl V8Decoder<'_> {
    fn tag(&mut self) -> Result<u8, String> {
        loop {
            let tag = self.cursor.u8().ok_or("value ends early")?;
            if tag != 0 {
                return Ok(tag);
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("value nested too deep".to_owned());
        }
        let tag = self.tag()?;
        self.value_for(tag, depth)
    }

    fn value_for(&mut self, tag: u8, depth: usize) -> Result<Value, String> {
        let c = &mut self.cursor;
        Ok(match tag {
            b'_' => Value::Undefined,
            b'0' => Value::Null,
            b'T' => Value::Bool(true),
            b'F' => Value::Bool(false),
            b'I' => {
                let raw = c.varint32().ok_or("bad int")?;
                Value::Number(f64::from(((raw >> 1) as i32) ^ -((raw & 1) as i32)))
            }
            b'U' => Value::Number(f64::from(c.varint32().ok_or("bad uint")?)),
            b'N' | b'D' => Value::Number(f64::from_le_bytes(c.bytes(8).ok_or("bad double")?.try_into().map_err(|_| "bad double")?)),
            b'"' => {
                let len = c.varint32().ok_or("bad string")? as usize;
                Value::String(JsString::from_latin1(c.bytes(len).ok_or("bad string")?))
            }
            b'c' => {
                let len = c.varint32().ok_or("bad string")? as usize;
                let bytes = c.bytes(len).ok_or("bad string")?;
                Value::String(JsString(bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect()))
            }
            b'S' => {
                let len = c.varint32().ok_or("bad string")? as usize;
                Value::String(JsString::from_str_units(&String::from_utf8_lossy(c.bytes(len).ok_or("bad string")?)))
            }
            b'o' => {
                let slot = self.objects.len();
                self.objects.push(Value::Object(Vec::new()));
                let mut fields = Vec::new();
                loop {
                    let tag = self.tag()?;
                    if tag == b'{' {
                        self.cursor.varint32().ok_or("bad object end")?;
                        break;
                    }
                    let key = match self.value_for(tag, depth + 1)? {
                        Value::String(s) => s,
                        Value::Number(n) => JsString::from_str_units(&format_js_number(n)),
                        _ => return Err("object key of another kind".to_owned()),
                    };
                    let value = self.value(depth + 1)?;
                    fields.push((key, value));
                }
                let object = Value::Object(fields);
                self.objects[slot] = object.clone();
                object
            }
            b'A' => {
                let len = c.varint32().ok_or("bad array")? as usize;
                let slot = self.objects.len();
                self.objects.push(Value::Array(Vec::new()));
                let mut items = Vec::with_capacity(len.min(1024));
                for _ in 0..len {
                    let tag = self.tag()?;
                    items.push(if tag == b'-' { Value::Undefined } else { self.value_for(tag, depth + 1)? });
                }
                loop {
                    let tag = self.tag()?;
                    if tag == b'$' {
                        self.cursor.varint32().ok_or("bad array end")?;
                        self.cursor.varint32().ok_or("bad array end")?;
                        break;
                    }
                    self.value_for(tag, depth + 1)?;
                    self.value(depth + 1)?;
                }
                let array = Value::Array(items);
                self.objects[slot] = array.clone();
                array
            }
            b'^' => {
                let id = c.varint32().ok_or("bad reference")? as usize;
                self.objects.get(id).cloned().ok_or("reference to an unknown object")?
            }
            b'\\' => self.host_object()?,
            other => return Err(format!("unsupported value tag {other:#04x}")),
        })
    }

    /// Blink host objects: only `i` (a blob by index, `kBlobIndexTag`) is used by the app.
    fn host_object(&mut self) -> Result<Value, String> {
        let tag = self.cursor.u8().ok_or("host object ends early")?;
        match tag {
            b'i' => {
                let index = self.cursor.varint64().ok_or("bad blob index")?;
                let value = Value::Blob(index);
                self.objects.push(value.clone());
                Ok(value)
            }
            other => Err(format!("unsupported host object tag {other:#04x}")),
        }
    }
}

fn format_js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 { format!("{}", n as i64) } else { format!("{n}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_use_the_shortest_widths() {
        assert_eq!(encode_prefix(0, 0, 0), vec![0, 0, 0, 0]);
        assert_eq!(encode_prefix(1, 1, 1), vec![0, 1, 1, 1]);
        assert_eq!(encode_prefix(300, 2, 3), vec![0b0010_0000, 0x2c, 0x01, 2, 3]);
    }

    #[test]
    fn decodes_an_object_with_strings_numbers_and_a_blob() {
        let mut bytes = vec![0xff, 0x15, 0xff, 0x0f, b'o'];
        for (key, value) in [("id", "a"), ("name", "N")] {
            bytes.push(b'"');
            bytes.push(key.len() as u8);
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(b'"');
            bytes.push(value.len() as u8);
            bytes.extend_from_slice(value.as_bytes());
        }
        bytes.extend_from_slice(&[b'"', 4]);
        bytes.extend_from_slice(b"blob");
        bytes.extend_from_slice(&[b'\\', b'i', 0]);
        bytes.extend_from_slice(&[b'"', 9]);
        bytes.extend_from_slice(b"createdAt");
        bytes.push(b'N');
        bytes.extend_from_slice(&1_700_000_000_001f64.to_le_bytes());
        bytes.extend_from_slice(&[0, b'c', 4, 0x3c, 0x04, 0x01, 0xd8]);
        bytes.extend_from_slice(&[b'I', 5, b'{', 5]);
        let value = decode_serialized(&bytes).unwrap();
        assert_eq!(value.get("id").and_then(Value::as_text).as_deref(), Some("a"));
        assert_eq!(value.get("blob"), Some(&Value::Blob(0)));
        assert_eq!(value.get("createdAt").and_then(Value::as_number), Some(1_700_000_000_001.0));
        assert_eq!(value.get("\u{43c}\u{fffd}"), None);
    }

    #[test]
    fn blob_lists_and_files() {
        let mut bytes = vec![0u8];
        leveldb::coding::put_varint64(&mut bytes, 0x1234);
        bytes.extend(encode_string_with_length(&JsString::from_str_units("image/png")));
        leveldb::coding::put_varint64(&mut bytes, 3000);
        let list = decode_blob_infos(&bytes).unwrap();
        assert_eq!(list, vec![BlobInfo { is_file: false, blob_number: 0x1234, mime_type: "image/png".into(), size: Some(3000) }]);
        assert_eq!(blob_file(Path::new("/b"), 1, 0x1234), Path::new("/b/1/12/1234"));
    }
}
