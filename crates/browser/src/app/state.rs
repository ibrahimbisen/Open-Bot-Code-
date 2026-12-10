//! The saved tabs (`codebot-browser-state-v1.json` in the app data folder), as `readBrowserState` and
//! `#persistState` of the TS app keep them (`src/backend/browser-state.ts`, `versioned-json-store.ts`): version 2,
//! version 1 read, a newer version kept (the app then writes `<file>.v2`), a damaged file set aside as
//! `<file>.corrupt-<ms>`. The text is JSON with the TS key order and a line end.
use super::text::{BROWSER_URL_LIMIT, IDENTIFIER_LIMIT, is_persistable_browser_url, js_len, persistent_browser_url};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const BROWSER_STATE_FILE: &str = "codebot-browser-state-v1.json";
const CURRENT_VERSION: u64 = 2;
const SHARED_THREAD_LIMIT: usize = 64;
const MAX_PHYSICAL_VIEWPORT_PIXELS: f64 = 8_388_608.0;

#[derive(Debug, Clone, PartialEq)]
pub struct StoredTab {
    pub id: String,
    pub url: String,
    pub owner_thread_id: Option<String>,
    pub owner_agent_id: Option<String>,
    /// The checked environment (`BrowserEnvironment`), in the TS key order.
    pub environment: Value,
    pub agent_session: Option<String>,
    pub profile: Option<String>,
    pub shared_thread_ids: Vec<String>,
    pub user_opened: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredState {
    pub active_tab_id: Option<String>,
    pub tabs: Vec<StoredTab>,
}

/// `defaultBrowserEnvironment`.
pub fn default_environment() -> Value {
    json!({"viewport": {"mode": "fill", "width": 1200, "height": 800, "deviceScaleFactor": 1, "preset": null}, "colorScheme": "system", "reducedMotion": false})
}

fn is_hex32(value: &str) -> bool {
    value.len() == 32 && value.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// `browserEnvironment`: the environment when every field is valid.
fn browser_environment(value: &Value) -> Option<Value> {
    let viewport = value.get("viewport")?.as_object()?;
    value.as_object()?;
    let mode = viewport.get("mode")?.as_str()?;
    if mode != "fill" && mode != "custom" {
        return None;
    }
    let (min_w, min_h) = if mode == "fill" { (1.0, 1.0) } else { (320.0, 240.0) };
    let width = viewport.get("width")?.as_f64()?;
    let height = viewport.get("height")?.as_f64()?;
    let scale = viewport.get("deviceScaleFactor")?.as_f64()?;
    if !(min_w..=16_384.0).contains(&width) || !(min_h..=16_384.0).contains(&height) || !(0.5..=4.0).contains(&scale) {
        return None;
    }
    if width * height * scale * scale > MAX_PHYSICAL_VIEWPORT_PIXELS {
        return None;
    }
    let preset = viewport.get("preset")?;
    if !(preset.is_null() || matches!(preset.as_str(), Some("desktop" | "tablet" | "mobile"))) {
        return None;
    }
    let scheme = value.get("colorScheme")?.as_str()?;
    if !matches!(scheme, "light" | "dark" | "system") {
        return None;
    }
    let reduced = value.get("reducedMotion")?.as_bool()?;
    Some(json!({"viewport": {"mode": mode, "width": viewport["width"], "height": viewport["height"], "deviceScaleFactor": viewport["deviceScaleFactor"], "preset": preset}, "colorScheme": scheme, "reducedMotion": reduced}))
}

fn bounded_id(value: &Value) -> Option<Option<String>> {
    match value {
        Value::Null => Some(None),
        Value::String(s) if js_len(s) <= IDENTIFIER_LIMIT => Some(Some(s.clone())),
        _ => None,
    }
}

/// `storedBrowserTab` plus the steps of `browserStateFromFile` (address made persistent, environment of version 2).
fn stored_tab(value: &Value, version: u64) -> Option<StoredTab> {
    let record = value.as_object()?;
    let id = record.get("id")?.as_str().filter(|id| !id.is_empty() && js_len(id) <= IDENTIFIER_LIMIT)?;
    let url = record.get("url")?.as_str().filter(|u| js_len(u) <= BROWSER_URL_LIMIT)?;
    let owner_thread_id = bounded_id(record.get("ownerThreadId")?)?;
    let agent_value = match record.get("ownerAgentId") {
        None => record.get("ownerBotId").cloned().unwrap_or(Value::Null),
        Some(v) => v.clone(),
    };
    let owner_agent_id = bounded_id(&agent_value)?;
    if !is_persistable_browser_url(url) {
        return None;
    }
    let agent_session = match record.get("agentSession") {
        None => None,
        Some(v) => Some(v.as_str().filter(|s| is_hex32(s))?.to_string()),
    };
    let profile = match record.get("profile") {
        None => None,
        Some(v) => Some(v.as_str().filter(|s| is_hex32(s))?.to_string()),
    };
    let environment = if version == 2 { record.get("environment").and_then(browser_environment) } else { None };
    let mut shared: Vec<String> = vec![];
    if let Some(list) = record.get("sharedThreadIds").and_then(Value::as_array) {
        for id in list.iter().filter_map(Value::as_str).filter(|id| !id.is_empty() && js_len(id) <= IDENTIFIER_LIMIT) {
            if !shared.iter().any(|s| s == id) {
                shared.push(id.to_string());
            }
        }
        shared.truncate(SHARED_THREAD_LIMIT);
    }
    Some(StoredTab {
        id: id.to_string(),
        url: persistent_browser_url(url, false),
        owner_thread_id,
        owner_agent_id,
        environment: environment.unwrap_or_else(default_environment),
        agent_session,
        profile,
        shared_thread_ids: shared,
        user_opened: record.get("userOpened") == Some(&json!(true)),
    })
}

fn state_from_file(file: &Value, version: u64) -> StoredState {
    let mut tabs: Vec<StoredTab> = vec![];
    if let Some(list) = file.get("tabs").and_then(Value::as_array) {
        for tab in list.iter().filter_map(|t| stored_tab(t, version)) {
            if !tabs.iter().any(|t| t.id == tab.id) {
                tabs.push(tab);
            }
        }
    }
    StoredState { active_tab_id: file.get("activeTabId").and_then(Value::as_str).map(String::from), tabs }
}

enum One {
    Missing,
    Unreadable,
    Kept,
    Loaded(StoredState),
    Damaged,
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn read_one(path: &Path) -> One {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return One::Missing,
        Err(_) => return One::Unreadable,
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let empty = text.replace('\0', "").trim().is_empty();
    let parsed: Option<Value> = if empty { None } else { serde_json::from_str(text).ok() };
    let file = parsed.filter(Value::is_object);
    let version = file.as_ref().and_then(|f| f.get("version")).and_then(Value::as_f64);
    if version.is_some_and(|v| v > CURRENT_VERSION as f64) {
        return One::Kept;
    }
    if let (Some(file), Some(v)) = (&file, version)
        && (v == 1.0 || v == 2.0)
    {
        return One::Loaded(state_from_file(file, v as u64));
    }
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".corrupt-{}", now_ms()));
    let _ = std::fs::rename(path, PathBuf::from(aside));
    One::Damaged
}

/// `readBrowserState`: the saved state and the path to write next.
pub fn read_state(path: &Path) -> (StoredState, PathBuf) {
    match read_one(path) {
        One::Loaded(state) => (state, path.to_path_buf()),
        One::Missing | One::Damaged => (StoredState::default(), path.to_path_buf()),
        One::Kept | One::Unreadable => {
            let mut fallback = path.as_os_str().to_owned();
            fallback.push(format!(".v{CURRENT_VERSION}"));
            let fallback = PathBuf::from(fallback);
            let state = match read_one(&fallback) {
                One::Loaded(state) => state,
                _ => StoredState::default(),
            };
            (state, fallback)
        }
    }
}

fn text(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

fn environment_text(environment: &Value) -> String {
    let v = &environment["viewport"];
    format!(
        "{{\"viewport\":{{\"mode\":{},\"width\":{},\"height\":{},\"deviceScaleFactor\":{},\"preset\":{}}},\"colorScheme\":{},\"reducedMotion\":{}}}",
        text(&v["mode"]),
        text(&v["width"]),
        text(&v["height"]),
        text(&v["deviceScaleFactor"]),
        text(&v["preset"]),
        text(&environment["colorScheme"]),
        text(&environment["reducedMotion"])
    )
}

/// The file text of `#persistState` (`JSON.stringify` order, then a line end).
pub fn state_text(state: &StoredState) -> String {
    let tabs: Vec<String> = state
        .tabs
        .iter()
        .map(|t| {
            let mut out = format!(
                "{{\"id\":{},\"url\":{},\"ownerThreadId\":{},\"ownerAgentId\":{},\"environment\":{}",
                text(&t.id),
                text(&t.url),
                text(&t.owner_thread_id),
                text(&t.owner_agent_id),
                environment_text(&t.environment)
            );
            if let Some(session) = &t.agent_session {
                out.push_str(&format!(",\"agentSession\":{}", text(session)));
            }
            if let Some(profile) = &t.profile {
                out.push_str(&format!(",\"profile\":{}", text(profile)));
            }
            if !t.shared_thread_ids.is_empty() {
                out.push_str(&format!(",\"sharedThreadIds\":{}", text(&t.shared_thread_ids)));
            }
            if t.user_opened {
                out.push_str(",\"userOpened\":true");
            }
            out.push('}');
            out
        })
        .collect();
    format!("{{\"version\":2,\"activeTabId\":{},\"tabs\":[{}]}}\n", text(&state.active_tab_id), tabs.join(","))
}

/// `writeJsonFileAtomically`: a temporary file next to the target (mode 0600), flushed, renamed over the target.
pub fn write_state(path: &Path, state: &StoredState) -> std::io::Result<()> {
    use std::io::Write;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", super::text::random_uuid()));
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(state_text(state).as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_version_one_and_two_and_drops_bad_tabs() {
        let dir = tempdir();
        let path = dir.join(BROWSER_STATE_FILE);
        std::fs::write(&path, r#"{"version":1,"activeTabId":"a","tabs":[{"id":"a","url":"https://a.com","ownerThreadId":null,"ownerBotId":"bot"},{"id":"b","url":"file:///x","ownerThreadId":null},{"id":"a","url":"https://dup.com","ownerThreadId":null},{"id":"c","url":"https://c.com"}]}"#).unwrap();
        let (state, write) = read_state(&path);
        assert_eq!(write, path);
        assert_eq!(state.active_tab_id.as_deref(), Some("a"));
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].owner_agent_id.as_deref(), Some("bot"));
        assert_eq!(state.tabs[0].url, "https://a.com/");
        assert_eq!(state.tabs[0].environment, default_environment());
    }

    #[test]
    fn a_newer_file_is_kept_and_a_damaged_one_set_aside() {
        let dir = tempdir();
        let path = dir.join(BROWSER_STATE_FILE);
        std::fs::write(&path, r#"{"version":3,"tabs":[]}"#).unwrap();
        let (_, write) = read_state(&path);
        assert_eq!(write, dir.join(format!("{BROWSER_STATE_FILE}.v2")));
        assert!(path.exists());
        std::fs::write(&path, "{not json").unwrap();
        let (state, write) = read_state(&path);
        assert_eq!((state, write), (StoredState::default(), path.clone()));
        assert!(!path.exists());
        assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains(".corrupt-")));
    }

    #[test]
    fn writes_the_typescript_text() {
        let dir = tempdir();
        let path = dir.join(BROWSER_STATE_FILE);
        let state = StoredState {
            active_tab_id: Some("a".into()),
            tabs: vec![StoredTab {
                id: "a".into(),
                url: "https://a.com/".into(),
                owner_thread_id: None,
                owner_agent_id: Some("x".into()),
                environment: default_environment(),
                agent_session: None,
                profile: None,
                shared_thread_ids: vec!["t".into()],
                user_opened: true,
            }],
        };
        write_state(&path, &state).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"version\":2,\"activeTabId\":\"a\",\"tabs\":[{\"id\":\"a\",\"url\":\"https://a.com/\",\"ownerThreadId\":null,\"ownerAgentId\":\"x\",\"environment\":{\"viewport\":{\"mode\":\"fill\",\"width\":1200,\"height\":800,\"deviceScaleFactor\":1,\"preset\":null},\"colorScheme\":\"system\",\"reducedMotion\":false},\"sharedThreadIds\":[\"t\"],\"userOpened\":true}]}\n"
        );
        assert_eq!(read_state(&path).0, state);
    }

    fn tempdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("codebot-browser-state-{}", super::super::text::random_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
