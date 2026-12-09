//! `saveBrowserScreenshot(workspacePath, args, result)` (`browser-screenshot-file.ts`): a `screenshot` call with
//! `save: true` also writes the image to `<workspace>/browser-screenshots/screenshot-<ISO time>-<8 hex>.png|jpg` and puts
//! a note before the content items. The folder is made with mode 0700 and the file with 0600, never over an existing
//! file (`wx`).
use super::js::Js;
use super::schema::parse_browser_tool_args;
use serde_json::{Map, Value, json};
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

pub const NOT_SAVED: &str = "The image was not saved as a file.";
pub const NOT_WRITTEN: &str =
    "The image was not saved as a file: the workspace folder cannot be written.";

/// `withNote(result, text)`: the note comes first.
fn with_note(result: Value, text: &str) -> Value {
    let mut result = match result {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let mut items = vec![json!({ "type": "inputText", "text": text })];
    if let Some(Value::Array(rest)) = result.remove("contentItems") {
        items.extend(rest);
    }
    result.insert("contentItems".into(), Value::Array(items));
    Value::Object(result)
}

/// `savesFile(args)`: the call parses as a screenshot with `save: true`.
fn saves_file(args: &Js) -> bool {
    parse_browser_tool_args("screenshot", args)
        .ok()
        .and_then(|parsed| {
            parsed
                .as_obj()
                .map(|a| matches!(a.at("save"), Js::Bool(true)))
        })
        .unwrap_or(false)
}

/// JS truthiness of a JSON value (`result.success`).
pub(crate) fn json_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `/^data:image\/(png|jpeg);base64,(.+)$/su`: the extension and the data.
fn data_url(url: &str) -> Option<(&'static str, &str)> {
    let (extension, data) = match url.strip_prefix("data:image/png;base64,") {
        Some(data) => ("png", data),
        None => ("jpg", url.strip_prefix("data:image/jpeg;base64,")?),
    };
    (!data.is_empty()).then_some((extension, data))
}

/// `Buffer.from(text, "base64")` of Node: both alphabets, other characters skipped, `=` ends the data, and a group of
/// four that ends early keeps its whole bytes. Node reads each UTF-16 unit by its low byte.
pub fn node_base64_decode(text: &str) -> Vec<u8> {
    fn value(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 3);
    let mut group = [0u8; 4];
    let mut filled = 0;
    for unit in text.encode_utf16() {
        let c = unit as u8;
        let Some(v) = value(c) else {
            if c == b'=' {
                break;
            }
            continue;
        };
        group[filled] = v;
        filled += 1;
        if filled == 4 {
            out.push(group[0] << 2 | group[1] >> 4);
            out.push(group[1] << 4 | group[2] >> 2);
            out.push(group[2] << 6 | group[3]);
            filled = 0;
        }
    }
    if filled >= 2 {
        out.push(group[0] << 2 | group[1] >> 4);
    }
    if filled >= 3 {
        out.push(group[1] << 4 | group[2] >> 2);
    }
    out
}

/// `path.join(a, b)` of Node: POSIX segments are normalized (`.`, `..`, repeated `/`). Elsewhere the platform join.
fn join(base: &str, name: &str) -> String {
    if cfg!(windows) {
        return std::path::Path::new(base)
            .join(name)
            .to_string_lossy()
            .into_owned();
    }
    let joined = if base.is_empty() {
        name.to_string()
    } else {
        format!("{base}/{name}")
    };
    let absolute = joined.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    let body = parts.join("/");
    match (absolute, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// `new Date().toISOString().replace(/[:.]/g, "-")`.
fn file_time() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}-{:03}Z",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000
    )
}

/// `randomUUID().slice(0, 8)`: eight random hex digits.
fn random_hex8() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    format!("{:08x}", hasher.finish() as u32)
}

fn write_file(
    workspace_path: &dyn Fn() -> Option<String>,
    extension: &str,
    data: &str,
) -> std::io::Result<String> {
    let workspace = workspace_path().ok_or_else(|| std::io::Error::other("unknown agent"))?;
    let folder = join(&workspace, "browser-screenshots");
    let path = join(
        &folder,
        &format!("screenshot-{}-{}.{extension}", file_time(), random_hex8()),
    );
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&folder)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path)?;
    file.write_all(&node_base64_decode(data))?;
    Ok(path)
}

/// `saveBrowserScreenshot(workspacePath, args, result)`. `workspace_path` is `None` when the agent is unknown (the TS
/// `requireKnownAgent` throws inside the save, so the note says that the folder cannot be written).
pub fn save_browser_screenshot(
    workspace_path: &dyn Fn() -> Option<String>,
    args: &Js,
    result: Value,
) -> Value {
    if !json_truthy(result.get("success")) || !saves_file(args) {
        return result;
    }
    let image = result
        .get("contentItems")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("type").and_then(Value::as_str) == Some("inputImage"))
        });
    let matched = image
        .and_then(|item| item.get("imageUrl"))
        .and_then(Value::as_str)
        .and_then(data_url);
    let Some((extension, data)) = matched else {
        return with_note(result, NOT_SAVED);
    };
    match write_file(workspace_path, extension, data) {
        Ok(path) => with_note(
            result,
            &format!(
                "Saved as {path}. To show it to the user, pass this path to codebot.attach_files_to_response."
            ),
        ),
        Err(_) => with_note(result, NOT_WRITTEN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_reads_like_node() {
        assert_eq!(node_base64_decode("aGVsbG8="), b"hello");
        assert_eq!(node_base64_decode("aGVsbG8"), b"hello");
        assert_eq!(node_base64_decode("aGVs\nbG8="), b"hello");
        assert_eq!(node_base64_decode("aGV*sbG8"), b"hello");
        assert_eq!(node_base64_decode("aGVs=bG8"), b"hel");
        assert_eq!(node_base64_decode("_-8"), vec![0xff, 0xef]);
        assert_eq!(node_base64_decode("a"), b"");
    }

    #[test]
    fn joins_like_node_path() {
        if cfg!(windows) {
            return;
        }
        assert_eq!(join("/a/b/", "c"), "/a/b/c");
        assert_eq!(join("/a//b/../c", "d"), "/a/c/d");
        assert_eq!(join("", "c"), "c");
        assert_eq!(join("a/../..", "c"), "../c");
        assert_eq!(join("/..", "c"), "/c");
    }

    #[test]
    fn file_times_have_the_iso_shape() {
        let time = file_time();
        assert_eq!(time.len(), 24, "{time}");
        assert!(
            time.ends_with('Z') && !time.contains(':') && !time.contains('.'),
            "{time}"
        );
        assert_eq!(random_hex8().len(), 8);
    }
}
