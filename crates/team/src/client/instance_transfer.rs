//! The instance transfer helpers of `team-api-requests.ts` that the main process imports
//! (`remote-instance-transfer-chunks.ts`): `fullCopyExportBody` and `decodeInstanceTransferExportState`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::js::is_safe_integer;

/// `INSTANCE_TRANSFER_LIMITS.archiveBytes`.
pub const ARCHIVE_BYTES: f64 = 2.0 * 1024.0 * 1024.0 * 1024.0 - 1.0;
/// `INSTANCE_TRANSFER_REMOTE_BYTES`: the largest part.
pub const REMOTE_BYTES: f64 = 100.0 * 1024.0 * 1024.0;
/// The error of a bad answer (`decodeInstanceTransferExportState`).
pub const INVALID_EXPORT: &str = "The host returned an invalid transfer export.";

static SHA256: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{64}$").expect("sha256 pattern"));

/// `fullCopyExportBody(input)`: the request body of the full-copy export. `includeHistory` is true only when given as
/// true; `includeChannelMessages` defaults to it (`??`: only a missing or null value takes the default).
pub fn full_copy_export_body(input: &Map<String, Value>) -> Value {
    let include_history = input.get("includeHistory") == Some(&Value::Bool(true));
    let channel_messages = match input.get("includeChannelMessages") {
        None | Some(Value::Null) => Value::Bool(include_history),
        Some(value) => value.clone(),
    };
    let field = |name: &str| input.get(name).cloned();
    let mut body = Map::new();
    // `JSON.stringify` leaves out a field that is `undefined`.
    for (name, value) in [("agentIds", field("agentIds")), ("includeFiles", field("includeFiles")), ("includeSettings", field("includeSettings"))] {
        if let Some(value) = value {
            body.insert(name.to_string(), value);
        }
    }
    body.insert("includeHistory".into(), Value::Bool(include_history));
    body.insert("includeChannelMessages".into(), channel_messages);
    body.insert("includeServerPreferences".into(), Value::Bool(input.get("includeServerPreferences") == Some(&Value::Bool(true))));
    Value::Object(body)
}

fn safe_integer(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|number| is_safe_integer(*number))
}

fn is_sha256(value: &Value) -> bool {
    value.as_str().is_some_and(|text| SHA256.is_match(text))
}

/// `decodeInstanceTransferExportState(value)`: the export the host began (`exportId`, `size`, `sha256`, `chunkBytes`,
/// `chunks`, `warnings`), or [`INVALID_EXPORT`].
pub fn decode_instance_transfer_export_state(value: &Value) -> Result<Value, &'static str> {
    let record = value.as_object().ok_or(INVALID_EXPORT)?;
    let size = safe_integer(record.get("size")).filter(|size| *size > 0.0 && *size <= ARCHIVE_BYTES);
    let chunk_bytes = safe_integer(record.get("chunkBytes")).filter(|bytes| *bytes > 0.0 && *bytes <= REMOTE_BYTES);
    let (Some(size), Some(chunk_bytes)) = (size, chunk_bytes) else { return Err(INVALID_EXPORT) };
    let chunks = record.get("chunks").and_then(Value::as_array).ok_or(INVALID_EXPORT)?;
    let warnings = record.get("warnings").and_then(Value::as_array).ok_or(INVALID_EXPORT)?;
    let valid = record.get("exportId").is_some_and(Value::is_string)
        && record.get("sha256").is_some_and(is_sha256)
        && chunks.len() as f64 == (size / chunk_bytes).ceil()
        && chunks.iter().all(is_sha256)
        && warnings.iter().all(Value::is_string);
    if !valid {
        return Err(INVALID_EXPORT);
    }
    Ok(json!({
        "exportId": record["exportId"],
        "size": record["size"],
        "sha256": record["sha256"],
        "chunkBytes": record["chunkBytes"],
        "chunks": chunks,
        "warnings": warnings,
    }))
}
