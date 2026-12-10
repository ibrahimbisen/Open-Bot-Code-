//! `host-admin:update-identity`: `parseHostIdentity` (src/main/ipc/server-inputs.ts), `parseAvatarImage`
//! (avatar-inputs.ts), `serverAppearanceOrNull` (team-protocol/host-appearance-v1.ts), `wireIdentity` and
//! `withLocalHostSummary` (team-handlers.ts).
//!
//! The logo bytes are a `Uint8Array` in Electron. Through Tauri `invoke` a `Uint8Array` arrives as an object with
//! index keys (`{"0":137,...}`); a number array and `{"$bytes": base64}` are accepted too. The parsed input gives the
//! bytes to the host as `{"$bytes": base64}`.
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::fail::{Failure, Outcome};
use crate::texts;
use crate::values::{js_length, record};

/// `INPUT_LIMITS.serverName`, `INPUT_LIMITS.serverNameMin`, `AVATAR_IMAGE_LIMITS.storedBytes`.
const SERVER_NAME_MAX: usize = 32;
const SERVER_NAME_MIN: usize = 6;
const AVATAR_STORED_BYTES: usize = 512 * 1024;
/// `AVATAR_MIME_TYPES`.
pub const AVATAR_MIME_TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];
/// `SERVER_APPEARANCE_SHAPES`.
pub const SERVER_APPEARANCE_SHAPES: [&str; 10] =
    ["squircle", "cercle", "galet", "capsule", "carre", "losange", "triangle", "pentagone", "hexagone", "nuage"];

/// A parsed `UpdateHostIdentityInput`: each field is `None` when the input did not have it (`undefined`).
#[derive(Debug, Clone, PartialEq)]
pub struct IdentityInput {
    pub server_name: Option<String>,
    /// `Some(None)`: remove the logo.
    pub logo: Option<Option<Logo>>,
    /// `Some(Value::Null)`: no appearance.
    pub appearance: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Logo {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// The white space of `String.prototype.trim`.
pub fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// `requireString(value, field, maxLength)` (src/main/ipc/validation.ts).
pub fn require_string(value: Option<&Value>, field: &str, max_length: usize) -> Outcome<String> {
    match value {
        Some(Value::String(text)) if !text.trim_matches(js_space).is_empty() => {
            if js_length(text) > max_length {
                Err(Failure::invalid(format!("{field} is too long.")))
            } else {
                Ok(text.clone())
            }
        }
        _ => Err(Failure::invalid(format!("{field} is required."))),
    }
}

/// The bytes of a `Uint8Array` that came through `invoke` (see the module notes).
pub fn byte_array(value: &Value) -> Option<Vec<u8>> {
    let byte = |item: &Value| item.as_u64().filter(|n| *n <= 255).map(|n| n as u8);
    match value {
        Value::Array(items) => items.iter().map(byte).collect(),
        Value::Object(fields) => {
            if let Some(Value::String(encoded)) = fields.get("$bytes") {
                return (fields.len() == 1).then(|| STANDARD.decode(encoded).ok()).flatten();
            }
            let mut bytes = vec![0; fields.len()];
            for (key, item) in fields {
                let index: usize = key.parse().ok().filter(|i: &usize| i.to_string() == *key)?;
                *bytes.get_mut(index)? = byte(item)?;
            }
            Some(bytes)
        }
        _ => None,
    }
}

/// `isValidAvatarImage(mimeType, bytes)`.
pub fn valid_avatar_image(mime_type: &str, bytes: &[u8]) -> bool {
    if !AVATAR_MIME_TYPES.contains(&mime_type) || bytes.is_empty() || bytes.len() > AVATAR_STORED_BYTES {
        return false;
    }
    let has = |expected: &[u8], offset: usize| bytes.get(offset..offset + expected.len()) == Some(expected);
    match mime_type {
        "image/png" => has(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0),
        "image/jpeg" => has(&[0xff, 0xd8, 0xff], 0),
        _ => has(&[0x52, 0x49, 0x46, 0x46], 0) && has(&[0x57, 0x45, 0x42, 0x50], 8),
    }
}

/// `parseAvatarImage`.
fn parse_avatar_image(value: &Value) -> Outcome<Option<Logo>> {
    if value.is_null() {
        return Ok(None);
    }
    let invalid = || Failure::invalid(texts::LOGO_INVALID);
    let fields = record(value).ok_or_else(invalid)?;
    let mime_type = fields.get("mimeType").and_then(Value::as_str).filter(|m| AVATAR_MIME_TYPES.contains(m));
    let mime_type = mime_type.ok_or_else(invalid)?;
    let bytes = fields.get("bytes").and_then(byte_array).ok_or_else(invalid)?;
    if !valid_avatar_image(mime_type, &bytes) {
        return Err(invalid());
    }
    Ok(Some(Logo { mime_type: mime_type.to_owned(), bytes }))
}

/// `serverAppearanceOrNull`.
pub fn server_appearance(value: &Value) -> Option<Value> {
    let fields = record(value)?;
    let shape = fields.get("shape").and_then(Value::as_str).filter(|s| SERVER_APPEARANCE_SHAPES.contains(s))?;
    let color = match fields.get("color") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(color))
            if color.len() == 7
                && color.starts_with('#')
                && color[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            Value::String(color.clone())
        }
        _ => return None,
    };
    Some(json!({ "shape": shape, "color": color }))
}

/// `parseHostIdentity`.
pub fn parse_host_identity(value: Option<&Value>) -> Outcome<IdentityInput> {
    let fields = value.and_then(record).ok_or_else(|| Failure::invalid("Host identity is required."))?;
    let (name, logo, appearance) = (fields.get("serverName"), fields.get("logo"), fields.get("appearance"));
    if name.is_none() && logo.is_none() && appearance.is_none() {
        return Err(Failure::invalid("A host identity change is required."));
    }
    let server_name = match name {
        None => None,
        Some(name) => {
            let name = require_string(Some(name), "serverName", SERVER_NAME_MAX)?;
            if js_length(name.trim_matches(js_space)) < SERVER_NAME_MIN {
                return Err(Failure::invalid(format!(
                    "Server name must contain at least {SERVER_NAME_MIN} characters."
                )));
            }
            Some(name)
        }
    };
    let logo = logo.map(parse_avatar_image).transpose()?;
    let appearance = match appearance {
        None => None,
        Some(Value::Null) => Some(Value::Null),
        Some(value) => Some(server_appearance(value).ok_or_else(|| Failure::invalid("Invalid server appearance."))?),
    };
    Ok(IdentityInput { server_name, logo, appearance })
}

impl IdentityInput {
    /// The input as the host takes it: `{ serverName?, logo?: { mimeType, bytes: {"$bytes"} } | null, appearance? }`.
    pub fn to_host(&self) -> Value {
        let mut input = Map::new();
        if let Some(name) = &self.server_name {
            input.insert("serverName".into(), Value::String(name.clone()));
        }
        if let Some(logo) = &self.logo {
            let logo = logo.as_ref().map_or(Value::Null, |logo| {
                json!({ "mimeType": logo.mime_type, "bytes": { "$bytes": STANDARD.encode(&logo.bytes) } })
            });
            input.insert("logo".into(), logo);
        }
        if let Some(appearance) = &self.appearance {
            input.insert("appearance".into(), appearance.clone());
        }
        Value::Object(input)
    }

    /// `wireIdentity(identity)`: the name and the logo (base64 data) of the identity route.
    pub fn wire(&self) -> Value {
        let mut wire = Map::new();
        if let Some(name) = &self.server_name {
            wire.insert("serverName".into(), Value::String(name.clone()));
        }
        if let Some(logo) = &self.logo {
            let logo = logo.as_ref().map_or(Value::Null, |logo| {
                json!({ "mimeType": logo.mime_type, "data": STANDARD.encode(&logo.bytes) })
            });
            wire.insert("logo".into(), logo);
        }
        Value::Object(wire)
    }

    pub fn changes_identity(&self) -> bool {
        self.server_name.is_some() || self.logo.is_some()
    }
}

/// `withLocalHostSummary(servers, status)`: the local server of the list with the host's name, logo, appearance, API
/// address, remote desktop, state and role.
pub fn with_local_host_summary(servers: Vec<Value>, status: &Value) -> Vec<Value> {
    servers
        .into_iter()
        .map(|mut server| {
            if server.get("id").and_then(Value::as_str) != Some(crate::LOCAL_SERVER_ID) {
                return server;
            }
            let Some(fields) = server.as_object_mut() else { return server };
            let mut set = |name: &str, value: Option<Value>| match value {
                Some(value) => {
                    fields.insert(name.into(), value);
                }
                None => {
                    fields.insert(name.into(), Value::Null);
                    fields.shift_remove(name);
                }
            };
            let name = status.get("serverName").filter(|name| !name.is_null()).cloned();
            set("name", Some(name.unwrap_or_else(|| Value::String("Local".into()))));
            set("logoUrl", status.get("logoUrl").cloned());
            set("appearance", status.get("appearance").cloned());
            set("apiUrl", status.get("apiUrl").cloned());
            set("remoteDesktopAvailable", status.get("remoteDesktopReady").cloned());
            let error = status.get("phase").and_then(Value::as_str) == Some("error");
            set("state", Some(Value::String(if error { "error" } else { "online" }.into())));
            let configured = status.get("configured").is_some_and(|c| !matches!(c, Value::Null | Value::Bool(false)));
            set("role", Some(if configured { Value::String("owner".into()) } else { Value::Null }));
            server
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

    #[test]
    fn identity_inputs_are_checked_as_electron_checks_them() {
        assert_eq!(parse_host_identity(None).unwrap_err().message, "Host identity is required.");
        assert_eq!(parse_host_identity(Some(&json!({}))).unwrap_err().message, "A host identity change is required.");
        assert_eq!(
            parse_host_identity(Some(&json!({ "serverName": "  abc  " }))).unwrap_err().message,
            "Server name must contain at least 6 characters."
        );
        assert_eq!(parse_host_identity(Some(&json!({ "serverName": " " }))).unwrap_err().message, "serverName is required.");
        assert_eq!(
            parse_host_identity(Some(&json!({ "serverName": "x".repeat(33) }))).unwrap_err().message,
            "serverName is too long."
        );
        let indexed: Map<String, Value> = PNG.iter().enumerate().map(|(i, b)| (i.to_string(), json!(b))).collect();
        let input = parse_host_identity(Some(&json!({ "logo": { "mimeType": "image/png", "bytes": indexed } }))).unwrap();
        assert_eq!(input.logo, Some(Some(Logo { mime_type: "image/png".into(), bytes: PNG.to_vec() })));
        assert_eq!(input.wire(), json!({ "logo": { "mimeType": "image/png", "data": "iVBORw0KGgo=" } }));
        assert_eq!(
            parse_host_identity(Some(&json!({ "logo": { "mimeType": "image/png", "bytes": [1, 2] } }))).unwrap_err().message,
            texts::LOGO_INVALID
        );
        assert_eq!(
            parse_host_identity(Some(&json!({ "appearance": { "shape": "cercle", "color": "#ABCDEF" } }))).unwrap_err().message,
            "Invalid server appearance."
        );
        let appearance = parse_host_identity(Some(&json!({ "appearance": { "color": "#abcdef", "shape": "cercle" } })));
        assert_eq!(appearance.unwrap().appearance, Some(json!({ "shape": "cercle", "color": "#abcdef" })));
    }

    #[test]
    fn the_local_server_gets_the_host_summary() {
        let servers = vec![
            json!({ "id": "remote", "name": "R" }),
            json!({ "id": "local", "name": "Local", "logoUrl": "old", "state": "offline", "role": null, "x": 1 }),
        ];
        let status = json!({ "serverName": null, "apiUrl": "http://a", "phase": "running", "configured": true, "remoteDesktopReady": false, "appearance": null });
        let summary = with_local_host_summary(servers, &status);
        assert_eq!(summary[0], json!({ "id": "remote", "name": "R" }));
        assert_eq!(
            summary[1].to_string(),
            r#"{"id":"local","name":"Local","state":"online","role":"owner","x":1,"appearance":null,"apiUrl":"http://a","remoteDesktopAvailable":false}"#
        );
    }
}
