//! The copy of a transfer file to a joined server (`@codebot/team-client/instance-transfer-copy`): the manifest
//! without the app settings that stay on this computer, and a new zip tail (manifest entry, central directory, end
//! record) that replaces the old manifest and the `library/` entries without reading the other files again.
use serde_json::{Map, Value, json};

pub use crate::manifest::INSTANCE_TRANSFER_MANIFEST;

const MANIFEST_MAX_BYTES: u64 = 64 * 1024 * 1024;
const LIBRARY_PREFIX: &str = "library/";
const END: u32 = 0x0605_4b50;
const END_BYTES: usize = 22;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_LOCATOR_BYTES: usize = 20;
const CENTRAL: u32 = 0x0201_4b50;
const CENTRAL_BYTES: usize = 46;
const LOCAL: u32 = 0x0403_4b50;
const LOCAL_BYTES: usize = 30;
pub const ZIP_TAIL_BYTES: usize = END_BYTES + 0xffff;
const UINT32_MAX: u64 = 0xffff_ffff;
const UTF8_NAME: u16 = 0x800;
const DOS_DATE: u16 = 0x21;

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// `copyManifestBytes`: the manifest for the copy, as `JSON.stringify(value, null, 2)`, or `None` when the bytes
/// are not a JSON object.
pub fn copy_manifest_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Value::Object(manifest) = serde_json::from_str::<Value>(text).ok()? else { return None };
    Some(codebot_services::js::stringify_pretty(&Value::Object(copy_manifest(manifest))).into_bytes())
}

fn keys_of(items: Option<&Value>) -> Vec<&str> {
    items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_object()?.get("key")?.as_str())
        .collect()
}

/// `copyManifest`: the shared skills are left out; the settings keep only the routine flows, the workflows that use
/// a copied agent or channel, and the flow positions.
fn copy_manifest(mut manifest: Map<String, Value>) -> Map<String, Value> {
    manifest.shift_remove("sharedSkills");
    let Some(Value::Object(settings)) = manifest.get("settings") else { return manifest };
    let agent_keys = keys_of(manifest.get("agents"));
    let channel_keys = keys_of(manifest.get("channels"));
    let workflows: Vec<Value> = settings
        .get("workflows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|workflow| uses_copied_items(workflow, &agent_keys, &channel_keys))
        .cloned()
        .collect();
    let mut copied = Map::new();
    for key in ["mcpServers", "customProviders", "customAgents", "sidebarSections"] {
        copied.insert(key.to_owned(), json!([]));
    }
    let flows = settings.get("routineFlows").filter(|flows| flows.is_array()).cloned();
    copied.insert("routineFlows".to_owned(), flows.unwrap_or_else(|| json!([])));
    if !workflows.is_empty() {
        copied.insert("workflows".to_owned(), Value::Array(workflows));
    }
    if let Some(positions) = settings.get("routineFlowPositions").filter(|positions| positions.is_array()) {
        copied.insert("routineFlowPositions".to_owned(), positions.clone());
    }
    manifest.insert("settings".to_owned(), Value::Object(copied));
    manifest
}

fn uses_copied_items(workflow: &Value, agent_keys: &[&str], channel_keys: &[&str]) -> bool {
    let Some(nodes) = workflow.as_object().and_then(|w| w.get("graph")?.as_object()?.get("nodes")?.as_array()) else {
        return false;
    };
    nodes.iter().any(|node| {
        let Some(fields) = node.as_object().and_then(|node| node.get("fields")?.as_object()) else { return false };
        let kind = node.get("kind").and_then(Value::as_str);
        let has = |field: &str, keys: &[&str]| fields.get(field).and_then(Value::as_str).is_some_and(|k| keys.contains(&k));
        (kind == Some("agent") && has("agentId", agent_keys)) || (kind == Some("output") && has("channelId", channel_keys))
    })
}

/// Where the central directory is (`zipDirectory`): `tail` is the end of the file, from `tail_start`. `None` for a
/// zip64 file, a missing end record or a directory that runs past the end record.
pub fn zip_directory(tail: &[u8], tail_start: u64) -> Option<(u64, u64)> {
    if tail.len() < END_BYTES {
        return None;
    }
    let first = tail.len().saturating_sub(ZIP_TAIL_BYTES);
    let mut end = tail.len() - END_BYTES;
    while u32_at(tail, end) != END {
        if end == first {
            return None;
        }
        end -= 1;
    }
    if end >= ZIP64_LOCATOR_BYTES && u32_at(tail, end - ZIP64_LOCATOR_BYTES) == ZIP64_LOCATOR {
        return None;
    }
    let bytes = u64::from(u32_at(tail, end + 12));
    let offset = u64::from(u32_at(tail, end + 16));
    if offset + bytes > tail_start + end as u64 {
        return None;
    }
    Some((offset, bytes))
}

struct CentralRecord<'a> {
    name: String,
    record: &'a [u8],
    method: u16,
    crc: u32,
    compressed_size: u32,
    local_header_offset: u32,
}

fn central_records(directory: &[u8]) -> Option<Vec<CentralRecord<'_>>> {
    let mut records = Vec::new();
    let mut offset = 0;
    while offset < directory.len() {
        if offset + CENTRAL_BYTES > directory.len() || u32_at(directory, offset) != CENTRAL {
            return None;
        }
        let name_bytes = usize::from(u16_at(directory, offset + 28));
        let next = offset
            + CENTRAL_BYTES
            + name_bytes
            + usize::from(u16_at(directory, offset + 30))
            + usize::from(u16_at(directory, offset + 32));
        if next > directory.len() {
            return None;
        }
        let name = &directory[offset + CENTRAL_BYTES..offset + CENTRAL_BYTES + name_bytes];
        records.push(CentralRecord {
            name: String::from_utf8_lossy(name).into_owned(),
            record: &directory[offset..next],
            method: u16_at(directory, offset + 10),
            crc: u32_at(directory, offset + 16),
            compressed_size: u32_at(directory, offset + 20),
            local_header_offset: u32_at(directory, offset + 42),
        });
        offset = next;
    }
    Some(records)
}

/// `copyTail`: the bytes that replace the file from `offset` (the old central directory) on: the new manifest as a
/// stored entry, the kept central records, the manifest's record and the end record.
pub fn copy_tail(directory: &[u8], offset: u64, manifest: &[u8]) -> Option<Vec<u8>> {
    let records = central_records(directory)?;
    let kept: Vec<&CentralRecord> = records
        .iter()
        .filter(|record| {
            record.name != INSTANCE_TRANSFER_MANIFEST && !record.name.to_lowercase().starts_with(LIBRARY_PREFIX)
        })
        .collect();
    let name = INSTANCE_TRANSFER_MANIFEST.as_bytes();
    let crc = crc32(manifest);
    // `setUint32` keeps the low 32 bits.
    let size = manifest.len() as u32;
    let mut local = vec![0u8; LOCAL_BYTES + name.len()];
    put_u32(&mut local, 0, LOCAL);
    put_u16(&mut local, 4, 20);
    put_u16(&mut local, 6, UTF8_NAME);
    put_u16(&mut local, 12, DOS_DATE);
    put_u32(&mut local, 14, crc);
    put_u32(&mut local, 18, size);
    put_u32(&mut local, 22, size);
    put_u16(&mut local, 26, name.len() as u16);
    local[LOCAL_BYTES..].copy_from_slice(name);
    let mut central = vec![0u8; CENTRAL_BYTES + name.len()];
    put_u32(&mut central, 0, CENTRAL);
    put_u16(&mut central, 4, 20);
    put_u16(&mut central, 6, 20);
    put_u16(&mut central, 8, UTF8_NAME);
    put_u16(&mut central, 14, DOS_DATE);
    put_u32(&mut central, 16, crc);
    put_u32(&mut central, 20, size);
    put_u32(&mut central, 24, size);
    put_u16(&mut central, 28, name.len() as u16);
    put_u32(&mut central, 42, offset as u32);
    central[CENTRAL_BYTES..].copy_from_slice(name);
    let directory_offset = offset + local.len() as u64 + manifest.len() as u64;
    let directory_bytes = kept.iter().map(|record| record.record.len() as u64).sum::<u64>() + central.len() as u64;
    if directory_offset + directory_bytes > UINT32_MAX {
        return None;
    }
    let count = (kept.len() + 1).min(0xffff) as u16;
    let mut end = vec![0u8; END_BYTES];
    put_u32(&mut end, 0, END);
    put_u16(&mut end, 8, count);
    put_u16(&mut end, 10, count);
    put_u32(&mut end, 12, directory_bytes as u32);
    put_u32(&mut end, 16, directory_offset as u32);
    let mut out = Vec::with_capacity((directory_offset - offset + directory_bytes) as usize + END_BYTES);
    out.extend_from_slice(&local);
    out.extend_from_slice(manifest);
    for record in &kept {
        out.extend_from_slice(record.record);
    }
    out.extend_from_slice(&central);
    out.extend_from_slice(&end);
    Some(out)
}

/// `TransferFileReader`: the size of the file and its bytes at an offset (fewer bytes at the end of the file).
pub trait TransferFileReader {
    fn size(&self) -> u64;
    fn read(&self, offset: u64, length: usize) -> Vec<u8>;
}

/// `copyTransfer`: where the copy's tail starts and its bytes, or `None` when the file is not a transfer file whose
/// manifest is stored, whole and under 64 MB.
pub fn copy_transfer(file: &dyn TransferFileReader) -> Option<(u64, Vec<u8>)> {
    let read = |offset: u64, length: usize| Some(file.read(offset, length)).filter(|bytes| bytes.len() == length);
    let size = file.size();
    let tail_start = size.saturating_sub(ZIP_TAIL_BYTES as u64);
    let end = read(tail_start, (size - tail_start) as usize)?;
    let (offset, bytes) = zip_directory(&end, tail_start)?;
    let directory = read(offset, usize::try_from(bytes).ok()?)?;
    let records = central_records(&directory)?;
    let entry = records.iter().find(|record| record.name == INSTANCE_TRANSFER_MANIFEST)?;
    let header = read(u64::from(entry.local_header_offset), LOCAL_BYTES)?;
    if u32_at(&header, 0) != LOCAL {
        return None;
    }
    let start = u64::from(entry.local_header_offset)
        + LOCAL_BYTES as u64
        + u64::from(u16_at(&header, 26))
        + u64::from(u16_at(&header, 28));
    let compressed = u64::from(entry.compressed_size);
    if compressed > MANIFEST_MAX_BYTES || start + compressed > offset {
        return None;
    }
    let stored = read(start, compressed as usize)?;
    if entry.method != 0 || crc32(&stored) != entry.crc {
        return None;
    }
    let manifest = copy_manifest_bytes(&stored)?;
    let tail = copy_tail(&directory, offset, &manifest)?;
    Some((offset, tail))
}

/// CRC-32 (IEEE) of the zip entries.
pub fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (index, slot) in table.iter_mut().enumerate() {
            let mut value = index as u32;
            for _ in 0..8 {
                value = if value & 1 == 1 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
            }
            *slot = value;
        }
        table
    });
    !bytes.iter().fold(u32::MAX, |crc, byte| table[((crc ^ u32::from(*byte)) & 0xff) as usize] ^ (crc >> 8))
}
