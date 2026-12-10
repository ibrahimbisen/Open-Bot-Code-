//! The pictures of the channels: `ChannelImages` (`src/backend/channel-images.ts`) and `ChannelService.setImage`.
//! A picture is `<channel images root>/<sha256 of the channel id>/<version>.<extension>`, named in the channel by
//! `codebot-avatar://channel/<id>?v=<version>&type=<mime>`.
use super::commands::{publish, serialize};
use super::store::store;
use super::writes::ChannelChange;
use crate::contracts as c;
use crate::error::{AgentError, AgentResult};
use crate::host::AgentHost;
use crate::lifecycle::inputs::AvatarImage;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `ChannelImageFile`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelImageFile {
    pub path: PathBuf,
    pub mime_type: String,
    pub version: String,
}

/// `#directory(channelId)`.
fn directory(root: &Path, channel_id: &str) -> PathBuf {
    let digest: String = Sha256::digest(channel_id.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    root.join(digest)
}

/// `resolve(channel)`: the file of the channel's picture, when its `imageUrl` names one of this channel.
pub fn resolve(root: &Path, channel: &Value) -> Option<ChannelImageFile> {
    let url = channel["imageUrl"].as_str().filter(|url| !url.is_empty())?;
    let channel_id = channel["id"].as_str().unwrap_or_default();
    let (version, mime_type) = parse_channel_image_url(url, channel_id)?;
    let path = directory(root, channel_id).join(format!("{version}.{}", c::avatar_file_extension(&mime_type)));
    Some(ChannelImageFile { path, mime_type, version })
}

/// `write(channelId, image)`: the picture in a new version file; `(path, url)`.
pub fn write(root: &Path, channel_id: &str, image: &AvatarImage) -> AgentResult<(PathBuf, String)> {
    if !c::is_valid_avatar_image(&image.mime_type, &image.bytes) {
        return Err(AgentError::text("error.team.logoInvalid"));
    }
    let version = crate::files::random_uuid();
    let folder = directory(root, channel_id);
    let path = folder.join(format!("{version}.{}", c::avatar_file_extension(&image.mime_type)));
    crate::files::make_private_folder(&folder).map_err(crate::files::io_failure)?;
    crate::files::write_file_atomically(&path, &image.bytes, false).map_err(crate::files::io_failure)?;
    Ok((path, channel_image_url(channel_id, &version, &image.mime_type)))
}

/// `remove(path)`: failures are ignored.
pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// `removeAll(channelId)`: failures are ignored.
pub fn remove_all(root: &Path, channel_id: &str) {
    let _ = std::fs::remove_dir_all(directory(root, channel_id));
}

/// `setImage(channelId, image)`: the new picture (or none) of the channel; the old file goes after the change is
/// stored, the new one when it could not be. Then `publish`.
pub async fn set_image(host: &Arc<AgentHost>, channel_id: &str, image: Option<AvatarImage>) -> AgentResult<Value> {
    let channel_id = channel_id.to_string();
    serialize(host, &channel_id.clone(), move |host| async move {
        let root = host.store()?.channel_images_root().to_path_buf();
        let channels = store(&host);
        let channel = channels.channel(&channel_id)?;
        let previous = resolve(&root, &channel);
        let written = image.as_ref().map(|image| write(&root, &channel_id, image)).transpose()?;
        let mut changed = channel.clone();
        changed["imageUrl"] = written.as_ref().map_or(Value::Null, |(_, url)| json!(url));
        let result = channels.update(&changed, ChannelChange::default(), None).inspect_err(|_| {
            if let Some((path, _)) = &written {
                remove(path);
            }
        })?;
        if let Some(previous) = previous {
            remove(&previous.path);
        }
        publish(&host, &channel_id)?;
        Ok(result)
    })
    .await
}

// ---------- the picture URL ----------

/// `channelImageUrl(channelId, version, mimeType)` (`URLSearchParams` writes `/` as `%2F`).
pub fn channel_image_url(channel_id: &str, version: &str, mime_type: &str) -> String {
    format!("codebot-avatar://channel/{}?v={}&type={}", encode_component(channel_id), form_encode(version), form_encode(mime_type))
}

/// `encodeURIComponent`.
fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The `application/x-www-form-urlencoded` byte rules of `URLSearchParams`.
fn form_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"*-._".contains(&byte) {
            out.push(byte as char);
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (hex(index + 1), hex(index + 2))
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

/// `decodeURIComponent`: None for a malformed escape or bytes that are not UTF-8 (the `URIError`, caught).
fn decode_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if !bytes.get(index + 1..index + 3).is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)) {
                return None;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    String::from_utf8(percent_decode(text)).ok()
}

/// The first value of `name` in a query (`URLSearchParams.get`).
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').filter(|pair| !pair.is_empty()).find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let decode = |part: &str| String::from_utf8_lossy(&percent_decode(&part.replace('+', " "))).into_owned();
        (decode(key) == name).then(|| decode(value))
    })
}

/// `parseChannelImageUrl(value, expectedChannelId)`: the version and type of a picture URL of this channel (the
/// WHATWG URL rules for the `codebot-avatar:` scheme, as `parseAgentAvatarUrl` of the agents); None for any other
/// value.
pub fn parse_channel_image_url(value: &str, expected_channel_id: &str) -> Option<(String, String)> {
    let trimmed: String =
        value.trim_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let colon = trimmed.find(':')?;
    if !trimmed[..colon].eq_ignore_ascii_case("codebot-avatar") {
        return None;
    }
    let rest = trimmed[colon + 1..].strip_prefix("//")?;
    let rest = rest.split('#').next().unwrap_or_default();
    let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
    let host_end = before_query.find('/').unwrap_or(before_query.len());
    let authority = &before_query[..host_end];
    let path = &before_query[host_end..];
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |(h, _)| h);
    if host != "channel" {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/').skip(1) {
        match segment.to_ascii_lowercase().as_str() {
            "." | "%2e" => {}
            ".." | ".%2e" | "%2e." | "%2e%2e" => {
                segments.pop();
            }
            _ => segments.push(segment),
        }
    }
    let first = segments.into_iter().find(|segment| !segment.is_empty()).unwrap_or_default();
    let channel_id = decode_component(first)?;
    let version = query_value(query, "v").unwrap_or_default();
    let mime_type = query_value(query, "type").unwrap_or_default();
    if channel_id != expected_channel_id || !c::is_uuid_v4(&version) || !c::is_avatar_mime_type(&mime_type) {
        return None;
    }
    Some((version, mime_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_url_names_its_channel_version_and_type() {
        let version = "0b9f4b8e-5c1a-4d2e-9f3a-1b2c3d4e5f60";
        let url = channel_image_url("c 1/x", version, "image/png");
        assert_eq!(url, format!("codebot-avatar://channel/c%201%2Fx?v={version}&type=image%2Fpng"));
        assert_eq!(parse_channel_image_url(&url, "c 1/x"), Some((version.to_string(), "image/png".to_string())));
        assert_eq!(parse_channel_image_url(&url, "c1"), None);
        let agent = url.replace("//channel/", "//agent/");
        assert_eq!(parse_channel_image_url(&agent, "c 1/x"), None);
        assert_eq!(parse_channel_image_url("codebot-avatar://channel/c1?v=nope&type=image%2Fpng", "c1"), None);
    }

    #[test]
    fn a_channel_picture_folder_is_the_sha256_of_its_id() {
        let folder = directory(Path::new("/r"), "c1");
        assert_eq!(folder, Path::new("/r").join("d0f631ca1ddba8db3bcfcb9e057cdc98d0379f1bee00e75a545147a27dadd982"));
    }
}
