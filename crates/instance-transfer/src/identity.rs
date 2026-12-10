//! The server identity in a transfer file (`#exportServerIdentity` and `#importServerIdentity` of
//! `instance-transfer-service.ts`): the name and the logo of the server. Only the owner of a server may import it
//! (the caller checks `is_owner`), and the logo must be a picture inside the `server/` folder of the file.
use std::path::PathBuf;

use codebot_app_catalog::agent_text::source_text;
use codebot_app_catalog::import::archive::{self, Archive};
use codebot_app_catalog::js::{js_len, js_trim};
use serde_json::{Value, json};

use crate::extras::ServerIdentityPort;
use crate::manifest::SERVER_FOLDER;
use crate::zip::ZipEntry;

/// `INPUT_LIMITS.serverName` and `serverNameMin`.
const NAME_MAX: usize = 32;
const NAME_MIN: usize = 6;
/// `AVATAR_IMAGE_LIMITS.storedBytes`.
const LOGO_BYTES: u64 = 512 * 1024;

fn logo_extension(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

/// `#exportServerIdentity(entries)`: the manifest field and the bytes of the logo. A logo that is not a file is left
/// out and the name stays.
pub fn export_server_identity(port: &dyn ServerIdentityPort, entries: &mut Vec<ZipEntry>) -> Option<(Value, u64)> {
    let identity = port.read()?;
    let size = identity.logo.as_ref().and_then(|logo| {
        let info = std::fs::metadata(&logo.path).ok()?;
        info.is_file().then_some(info.len())
    });
    let (Some(logo), Some(size)) = (identity.logo, size) else {
        return Some((json!({ "name": identity.name, "logo": null }), 0));
    };
    let Some(extension) = logo_extension(&logo.mime_type) else {
        return Some((json!({ "name": identity.name, "logo": null }), 0));
    };
    let path = format!("{SERVER_FOLDER}/logo.{extension}");
    let source: PathBuf = logo.path;
    entries.push(ZipEntry { name: path.clone(), read: Box::new(move || std::fs::read(&source)), executable: None });
    Some((json!({ "name": identity.name, "logo": { "path": path, "mimeType": logo.mime_type } }), size))
}

/// `parseAvatarImage({ mimeType, bytes })`: the bytes must be the picture type that is named.
fn parse_logo(mime: &str, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    match archive::avatar_image(Some(bytes)) {
        Some(image) if image.mime_type == mime => Ok(image.bytes),
        _ => Err(source_text("error.team.logoInvalid", &[])),
    }
}

/// `parseHostIdentity({ serverName, logo? })`'s name checks (`requireString`, then the least length).
fn check_name(name: &str) -> Result<(), String> {
    if js_trim(name).is_empty() {
        return Err("serverName is required.".to_owned());
    }
    if js_len(name) > NAME_MAX {
        return Err("serverName is too long.".to_owned());
    }
    if js_len(js_trim(name)) < NAME_MIN {
        return Err(format!("Server name must contain at least {NAME_MIN} characters."));
    }
    Ok(())
}

/// The input of `save`, or the text of the TS error. The logo is read from the file only when its path is inside
/// `server/` and is a safe path.
fn identity_input(archive: &Archive, value: &Value, name: &str) -> Result<Value, String> {
    let mut logo: Option<Value> = None;
    if let Some(source) = value.get("logo").and_then(Value::as_object) {
        let path = source.get("path").and_then(Value::as_str);
        let mime = source.get("mimeType").and_then(Value::as_str);
        if let (Some(path), Some(mime)) = (path, mime) {
            if path.starts_with(&format!("{SERVER_FOLDER}/")) && !codebot_catalog::skills::is_unsafe_archive_path(path) {
                let mut read = archive::read_entries(archive, [path], LOGO_BYTES).map_err(|error| archive::error_text(&error))?;
                if let Some(bytes) = read.remove(path) {
                    let bytes = parse_logo(mime, bytes)?;
                    logo = Some(json!({ "mimeType": mime, "bytes": bytes }));
                }
            }
        }
    }
    check_name(name)?;
    let mut input = json!({ "serverName": name });
    if let Some(logo) = logo {
        input["logo"] = logo;
    }
    Ok(input)
}

/// `#importServerIdentity(archive, value, warnings)`: a refusal is a warning, never a failure.
pub async fn import_server_identity(
    port: &dyn ServerIdentityPort,
    archive: &Archive,
    value: &Value,
    warnings: &mut Vec<String>,
) {
    let Some(name) = value.as_object().and_then(|record| record.get("name")?.as_str()) else { return };
    let result = match identity_input(archive, value, name) {
        Ok(input) => port.save(input).await.map(|_| ()).map_err(|error| error.unwrap_or_else(|| source_text("error.import.transferStepFailed", &[]))),
        Err(error) => Err(error),
    };
    if let Err(reason) = result {
        warnings.push(source_text("error.import.transferSettingSkipped", &[("name", name), ("reason", &reason)]));
    }
}
