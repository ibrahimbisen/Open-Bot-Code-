//! The profiles of a Hermes Agent home folder (`src/main/hermes-import-reader.ts`): persona, memories, skills, MCP
//! servers (their values left out), cron jobs as routines, and what is not imported (secrets, history, gateways).
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::agent_text::source_text;
use crate::error::{ChannelError, Outcome};
use crate::js::{iso_string, js_slice_to, js_trim, number_value};
use crate::node_file::io_error;

const PROFILE_MARKERS: &[&str] = &["config.yaml", ".env", "SOUL.md", "profile.yaml", "auth.json", "state.db"];
const MEMORY_DELIMITER: &str = "\n§\n";
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_SKILLS: usize = 200;
const MAX_JOBS: usize = 200;
const EXPORT_SKILL_NAME: &str = "codebot-export";
const LOCAL_DELIVERY: &[&str] = &["", "local", "origin"];
const AGENT_NAME: usize = 80;
const MCP_SERVER_NAME: usize = 80;

/// `HERMES_IMPORT_LIMITS`.
pub mod limits {
    pub const PROFILES: usize = 64;
    pub const ITEMS: usize = 96;
    pub const NAMES: usize = 64;
    pub const NAME: usize = 128;
    pub const PATH: usize = 1_024;
    pub const MODEL: usize = 200;
}

static SKILL_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:scripts|bin)/|\.(?:sh|bash|zsh|fish|py|js|mjs|cjs|ts|rb|pl|php|ps1|bat|cmd|exe|go|rs|lua|jar)$")
        .expect("skill code pattern")
});
static PROFILE_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,63}$").expect("key pattern"));
static SECRET_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)token|secret|password|passwd|api[-_]?key|apikey|auth|credential|private[-_]?key|access[-_]?key")
        .expect("secret pattern")
});
static FRONTMATTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^---\s*\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)").expect("frontmatter pattern"));

/// `HermesSkill`.
#[derive(Clone, Debug)]
pub struct Skill {
    pub slug: String,
    pub name: String,
    pub directory: PathBuf,
    pub scripts: bool,
}

/// `HermesRoutine`.
#[derive(Clone, Debug)]
pub struct Routine {
    pub name: String,
    pub instruction: String,
    pub active: bool,
    pub source: Value,
}

/// `HermesProfileData`.
#[derive(Clone, Debug)]
pub struct Profile {
    pub key: String,
    pub directory: PathBuf,
    pub name: String,
    pub model: Option<String>,
    pub soul: Option<String>,
    pub soul_default: bool,
    pub memories: Vec<String>,
    pub skills: Vec<Skill>,
    /// The skipped skills: name and reason (`unsafeFile`, `invalidSkill`, `duplicateSkill`).
    pub skipped_skills: Vec<(String, &'static str)>,
    pub built_in_skills: usize,
    pub mcp_servers: Vec<Value>,
    pub routines: Vec<Routine>,
    /// The skipped cron jobs: name and reason (`routineSchedule`, `routineScript`).
    pub skipped_routines: Vec<(String, &'static str)>,
    pub terminal_backend: Option<String>,
    pub gateways: Vec<String>,
    pub secret_names: Vec<String>,
    pub has_history: bool,
}

/// `isHermesProfileKey(value)`.
pub fn is_profile_key(value: &str) -> bool {
    PROFILE_KEY.is_match(value)
}

fn home() -> PathBuf {
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_default()
}

/// `hermesRoot()`: `HERMES_HOME` (a leading `~` is the home folder), else `%LOCALAPPDATA%\hermes` on Windows, else
/// `~/.hermes`.
pub fn hermes_root() -> PathBuf {
    let home = home();
    let configured = std::env::var("HERMES_HOME").ok().map(|value| js_trim(&value).to_owned()).unwrap_or_default();
    if !configured.is_empty() {
        let path = match configured.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
            _ => PathBuf::from(&configured),
        };
        return profile_root(&path);
    }
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())
    {
        return PathBuf::from(local).join("hermes");
    }
    home.join(".hermes")
}

/// `profileRoot(directory)`: the home folder of a profile folder (`<home>/profiles/<name>`).
pub fn profile_root(directory: &Path) -> PathBuf {
    let parent = directory.parent();
    if parent.and_then(Path::file_name).is_some_and(|name| name == "profiles") {
        return parent.and_then(Path::parent).map_or_else(|| directory.to_owned(), Path::to_path_buf);
    }
    directory.to_owned()
}

/// `displayPath(path)`: `~` for the home folder.
pub fn display_path(path: &Path) -> String {
    let (home, text) = (home().to_string_lossy().into_owned(), path.to_string_lossy().into_owned());
    let separator = std::path::MAIN_SEPARATOR;
    if !home.is_empty() && (text == home || text.starts_with(&format!("{home}{separator}"))) {
        return format!("~{}", &text[home.len()..]);
    }
    text
}

fn is_directory(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|info| info.is_dir())
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `readdir(path)` in JavaScript's sort order.
fn read_names(path: &Path) -> Outcome<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .map_err(|error| io_error(&error, "scandir", Some(path), None))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(names)
}

/// `readText(path)`: the first 256 KiB of a file as text; none when the path is not a file.
fn read_text(path: &Path) -> Outcome<Option<String>> {
    if !std::fs::symlink_metadata(path).is_ok_and(|info| info.is_file()) {
        return Ok(None);
    }
    let bytes = std::fs::read(path).map_err(|error| io_error(&error, "open", Some(path), None))?;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_TEXT_BYTES)]).into_owned();
    Ok(Some(text.strip_prefix('\u{FEFF}').map_or(text.clone(), str::to_owned)))
}

/// A YAML value as `yaml`'s `parse` gives it to JavaScript (keys as strings, in JavaScript's key order).
fn yaml_json(value: &serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Yaml;
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(flag) => Value::Bool(*flag),
        Yaml::Number(number) => number.as_f64().map_or(Value::Null, number_value),
        Yaml::String(text) => Value::String(text.clone()),
        Yaml::Sequence(items) => Value::Array(items.iter().map(yaml_json).collect()),
        Yaml::Mapping(mapping) => {
            let mut entries: Vec<(String, Value)> = Vec::new();
            for (key, item) in mapping {
                let key = match key {
                    Yaml::String(text) => text.clone(),
                    Yaml::Number(number) => number.to_string(),
                    Yaml::Bool(flag) => flag.to_string(),
                    Yaml::Null => String::new(),
                    _ => continue,
                };
                entries.push((key, yaml_json(item)));
            }
            Value::Object(codebot_services::js::object_order(entries).into_iter().collect())
        }
        Yaml::Tagged(tagged) => yaml_json(&tagged.value),
    }
}

fn parse_yaml(text: &str) -> Option<Value> {
    serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text).ok().map(|value| yaml_json(&value))
}

/// `profileName(key)`.
fn profile_name(key: &str) -> String {
    if key == "default" {
        return "Hermes".to_owned();
    }
    let spaced = Regex::new(r"[-_]+").expect("separator pattern").replace_all(key, " ").into_owned();
    let words = js_trim(&spaced);
    let mut chars = words.chars();
    let name = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    };
    js_slice_to(&name, AGENT_NAME).to_owned()
}

/// `modelLabel(value)`.
fn model_label(value: Option<&Value>) -> Option<String> {
    let label = match value {
        Some(Value::String(text)) => js_slice_to(js_trim(text), limits::MODEL).to_owned(),
        Some(Value::Object(model)) => {
            let text = |key: &str| model.get(key).and_then(Value::as_str);
            let name = text("default").or_else(|| text("model")).unwrap_or_default();
            let provider = text("provider").filter(|provider| *provider != "auto").unwrap_or_default();
            let joined = [provider, name].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · ");
            js_slice_to(&joined, limits::MODEL).to_owned()
        }
        _ => return None,
    };
    (!label.is_empty()).then_some(label)
}

/// `persona(text)`: the SOUL.md text without comments; none when it is only a heading.
fn persona(text: &str) -> Option<String> {
    let comments = Regex::new(r"<!--[\s\S]*?-->").expect("comment pattern");
    let content = js_trim(&comments.replace_all(text, "")).to_owned();
    let heading = content.starts_with('#') && !content.contains('\n');
    (!content.is_empty() && !heading).then_some(content)
}

/// `memoryEntries(text)`.
fn memory_entries(text: Option<&str>) -> Vec<String> {
    let Some(text) = text.filter(|text| !text.is_empty()) else { return Vec::new() };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text).replace("\r\n", "\n");
    text.split(MEMORY_DELIMITER).map(|entry| js_trim(entry).to_owned()).filter(|entry| !entry.is_empty()).collect()
}

/// `envNames(text)`.
fn env_names(text: Option<&str>) -> Vec<String> {
    let Some(text) = text.filter(|text| !text.is_empty()) else { return Vec::new() };
    let pattern = Regex::new(r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=").expect("env pattern");
    let mut names: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(name) = pattern.captures(line).and_then(|captures| captures.get(1)) {
            let name = name.as_str().to_owned();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.truncate(limits::NAMES);
    names
}

/// `terminalBackend(value)`.
fn terminal_backend(value: Option<&Value>) -> Option<String> {
    let backend = js_trim(value?.as_object()?.get("backend")?.as_str()?);
    (!backend.is_empty() && backend != "local").then(|| js_slice_to(backend, limits::NAME).to_owned())
}

/// `createRedaction()`: `args` and `origin` of `instance-transfer-service.ts`.
fn redact_url(value: &str) -> String {
    if value.is_empty() {
        return value.to_owned();
    }
    let Ok(mut parsed) = url::Url::parse(value) else { return value.to_owned() };
    let has = |part: Option<&str>| part.is_some_and(|text| !text.is_empty());
    if parsed.username().is_empty() && parsed.password().is_none() && !has(parsed.query()) && !has(parsed.fragment()) {
        return value.to_owned();
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.to_string()
}

fn redact_args(args: &[String]) -> Vec<String> {
    let separator = |text: &str| text.find(['=', ':']);
    args.iter()
        .enumerate()
        .map(|(index, arg)| {
            if let Some(at) = separator(arg).filter(|at| *at > 0)
                && SECRET_NAME.is_match(&arg[..at])
            {
                return arg[..=at].to_owned();
            }
            let flag = index.checked_sub(1).map(|before| args[before].as_str());
            if !arg.starts_with('-')
                && flag.is_some_and(|flag| flag.starts_with('-') && separator(flag).is_none() && SECRET_NAME.is_match(flag))
            {
                return String::new();
            }
            match arg.find('=').filter(|at| *at > 0) {
                Some(at) => format!("{}{}", &arg[..=at], redact_url(&arg[at + 1..])),
                None => redact_url(arg),
            }
        })
        .collect()
}

fn redact_origin(value: &str) -> String {
    if value.is_empty() {
        return value.to_owned();
    }
    let Ok(parsed) = url::Url::parse(value) else { return value.to_owned() };
    let origin = parsed.origin().ascii_serialization();
    if format!("{origin}/") == parsed.as_str() || origin == parsed.as_str() {
        return value.to_owned();
    }
    origin
}

/// `mcpServers(value)`: the MCP servers of the config, off and without their values.
fn mcp_servers(value: Option<&Value>) -> Vec<Value> {
    let Some(Value::Object(entries)) = value else { return Vec::new() };
    let keys = |record: Option<&Value>| -> Vec<Value> {
        record
            .and_then(Value::as_object)
            .map(|record| record.keys().map(|key| json!({ "key": key, "value": "" })).collect())
            .unwrap_or_default()
    };
    let mut servers = Vec::new();
    for (raw_name, entry) in entries {
        let Some(entry) = entry.as_object() else { continue };
        let name = js_slice_to(js_trim(raw_name), MCP_SERVER_NAME).to_owned();
        let mut server = json!({
            "id": "", "name": name, "transport": "stdio", "enabled": false, "command": "", "args": [], "env": [],
            "envPassthrough": [], "workingDirectory": "", "url": "", "headers": [],
        });
        if let Some(command) = entry.get("command").and_then(Value::as_str) {
            let args: Vec<String> = entry
                .get("args")
                .and_then(Value::as_array)
                .map(|args| args.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            server["command"] = json!(command);
            server["args"] = json!(redact_args(&args));
            server["env"] = Value::Array(keys(entry.get("env")));
            server["workingDirectory"] = json!(entry.get("cwd").and_then(Value::as_str).unwrap_or_default());
        } else if let Some(address) = entry.get("url").and_then(Value::as_str) {
            server["transport"] = json!("http");
            server["url"] = json!(redact_origin(address));
            server["headers"] = Value::Array(keys(entry.get("headers")));
        } else {
            continue;
        }
        servers.push(server);
    }
    servers.truncate(limits::NAMES);
    servers
}

/// `hasSkillCode(paths)`.
pub fn has_skill_code<'p>(paths: impl IntoIterator<Item = &'p str>) -> bool {
    paths.into_iter().any(|path| SKILL_CODE.is_match(path))
}

/// `readSkillPackage(directory)`: the files of a skill folder and its name and slug.
fn read_skill_package(directory: &Path) -> Result<(super::archive::SkillFiles, String, String), String> {
    let bytes = codebot_services::skill_source::archive_directory(directory).map_err(|error| error.message)?;
    let archive = codebot_catalog::skills::read_skill_archive(&bytes).map_err(|error| error.message)?;
    let info = codebot_catalog::skills::inspect_archive(&bytes).map_err(|error| error.message)?;
    Ok((archive.files.into_iter().collect(), info.slug, info.name))
}

/// `readSkillFiles(directory)`.
pub fn read_skill_files(directory: &Path) -> Outcome<Vec<(String, Vec<u8>)>> {
    read_skill_package(directory).map(|(files, _, _)| files).map_err(ChannelError::plain)
}

/// `frontmatterName(text)`.
fn frontmatter_name(text: &str) -> Option<String> {
    let frontmatter = FRONTMATTER.captures(text)?.get(1).map_or("", |part| part.as_str()).to_owned();
    let metadata = parse_yaml(&frontmatter)?;
    metadata.as_object()?.get("name")?.as_str().map(|name| js_trim(name).to_owned())
}

/// `skillFolders(folder)`: the folders with a `SKILL.md`, one level of grouping folders deep.
fn skill_folders(folder: &Path) -> Outcome<Vec<PathBuf>> {
    let mut found = Vec::new();
    for name in read_names(folder)? {
        if name.starts_with('.') {
            continue;
        }
        let directory = folder.join(&name);
        if !is_directory(&directory) {
            continue;
        }
        if exists(&directory.join("SKILL.md")) {
            found.push(directory);
            continue;
        }
        for child in read_names(&directory)? {
            let nested = directory.join(&child);
            if !child.starts_with('.') && is_directory(&nested) && exists(&nested.join("SKILL.md")) {
                found.push(nested);
            }
        }
    }
    Ok(found)
}

struct Skills {
    skills: Vec<Skill>,
    skipped: Vec<(String, &'static str)>,
    built_in: usize,
}

/// `readSkills(folder)`.
fn read_skills(folder: &Path) -> Outcome<Skills> {
    let mut read = Skills { skills: Vec::new(), skipped: Vec::new(), built_in: 0 };
    if !is_directory(folder) {
        return Ok(read);
    }
    let bundled: Vec<String> = read_text(&folder.join(".bundled_manifest"))?
        .unwrap_or_default()
        .split('\n')
        .map(|line| js_trim(line.strip_suffix('\r').unwrap_or(line).split(':').next().unwrap_or_default()).to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    let unsafe_prefix = source_text("error.skill.unsafeFile", &[("name", "")]);
    for directory in skill_folders(folder)?.into_iter().take(MAX_SKILLS) {
        let text = read_text(&directory.join("SKILL.md"))?.unwrap_or_default();
        let base = directory.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let name = frontmatter_name(&text).unwrap_or(base);
        if name == EXPORT_SKILL_NAME {
            continue;
        }
        if bundled.contains(&name) {
            read.built_in += 1;
            continue;
        }
        let shown = js_slice_to(&name, limits::NAME).to_owned();
        let (files, slug, skill_name) = match read_skill_package(&directory) {
            Ok(package) => package,
            Err(message) => {
                let reason = if message.starts_with(&unsafe_prefix) { "unsafeFile" } else { "invalidSkill" };
                read.skipped.push((shown, reason));
                continue;
            }
        };
        if read.skills.iter().any(|skill| skill.slug == slug) {
            read.skipped.push((shown, "duplicateSkill"));
            continue;
        }
        let scripts = has_skill_code(files.iter().map(|(path, _)| path.as_str()));
        read.skills.push(Skill { slug, name: skill_name, directory, scripts });
    }
    Ok(read)
}

/// JavaScript truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

/// `routineSchedule(value, timezone, now)`: a Hermes schedule as a routine schedule.
pub fn routine_schedule(value: &Value, timezone: &str, now_ms: i64) -> Option<Value> {
    let schedule = value.as_object()?;
    let kind = schedule.get("kind").and_then(Value::as_str);
    match kind {
        Some("cron") => {
            let expression = js_trim(schedule.get("expr")?.as_str()?);
            (expression.split(crate::js::is_js_space).filter(|part| !part.is_empty()).count() == 5
                && !expression.is_empty())
            .then(|| json!({ "kind": "custom", "expression": expression }))
        }
        Some("interval") => {
            let minutes = schedule.get("minutes")?.as_f64()?;
            if minutes.fract() != 0.0 || minutes < 3.0 {
                return None;
            }
            let (amount, unit) = if minutes % 1440.0 == 0.0 {
                (minutes / 1440.0, "days")
            } else if minutes % 60.0 == 0.0 {
                (minutes / 60.0, "hours")
            } else {
                (minutes, "minutes")
            };
            Some(json!({ "kind": "interval", "amount": number_value(amount), "unit": unit, "anchorAt": iso_string(now_ms) }))
        }
        Some("once") => {
            let at = crate::js::date_parse(schedule.get("run_at")?.as_str()?)?;
            if at <= now_ms {
                return None;
            }
            let zone = codebot_workflows::zone::Zone::resolve(timezone).unwrap_or_else(codebot_workflows::zone::Zone::utc);
            let local = iso_string(zone.local_ms(at))?;
            Some(json!({ "kind": "once", "date": &local[..10], "time": &local[11..16] }))
        }
        _ => None,
    }
}

struct Jobs {
    routines: Vec<Routine>,
    skipped: Vec<(String, &'static str)>,
    gateways: Vec<String>,
}

/// `readJobs(path, timezone)`: the cron jobs (`cron/jobs.json`).
fn read_jobs(path: &Path, timezone: &str, now_ms: i64) -> Outcome<Jobs> {
    let mut jobs = Jobs { routines: Vec::new(), skipped: Vec::new(), gateways: Vec::new() };
    let text = read_text(path)?;
    let parsed = text.filter(|text| !text.is_empty()).and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let list = match &parsed {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(record)) => record.get("jobs").and_then(Value::as_array).cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    for job in list.iter().take(MAX_JOBS) {
        let Some(record) = job.as_object() else { continue };
        let prompt = record.get("prompt").and_then(Value::as_str).map(js_trim).unwrap_or_default().to_owned();
        let given = record.get("name").and_then(Value::as_str).map(js_trim).filter(|name| !name.is_empty());
        let name = js_slice_to(given.unwrap_or_else(|| prompt.split('\n').next().unwrap_or_default()), AGENT_NAME).to_owned();
        if name.is_empty() {
            continue;
        }
        if let Some(deliver) = record.get("deliver").and_then(Value::as_str) {
            for target in deliver.split(',') {
                let platform = js_trim(target.split(':').next().unwrap_or_default()).to_lowercase();
                if !LOCAL_DELIVERY.contains(&platform.as_str()) && !jobs.gateways.contains(&platform) {
                    jobs.gateways.push(platform);
                }
            }
        }
        if truthy(record.get("script")) || record.get("no_agent") == Some(&Value::Bool(true)) {
            jobs.skipped.push((name, "routineScript"));
            continue;
        }
        let schedule = record.get("schedule").cloned().unwrap_or(Value::Null);
        if prompt.is_empty() || routine_schedule(&schedule, timezone, now_ms).is_none() {
            jobs.skipped.push((name, "routineSchedule"));
            continue;
        }
        jobs.routines.push(Routine {
            name,
            instruction: js_slice_to(&prompt, 100_000).to_owned(),
            active: record.get("enabled") != Some(&Value::Bool(false))
                && record.get("state").and_then(Value::as_str) != Some("paused"),
            source: schedule,
        });
    }
    jobs.gateways.truncate(limits::NAMES);
    Ok(jobs)
}

/// `readConfig(path)`: `model`, `mcp_servers` and `terminal` of `config.yaml`.
fn read_config(path: &Path) -> Outcome<Map<String, Value>> {
    let text = read_text(path)?;
    let value = text.filter(|text| !text.is_empty()).and_then(|text| parse_yaml(&text));
    Ok(match value {
        Some(Value::Object(config)) => config,
        _ => Map::new(),
    })
}

fn is_profile(directory: &Path) -> bool {
    PROFILE_MARKERS.iter().any(|marker| exists(&directory.join(marker)))
}

/// `readProfile(key, directory, timezone)`.
fn read_profile(key: &str, directory: &Path, timezone: &str, now_ms: i64) -> Outcome<Profile> {
    let config = read_config(&directory.join("config.yaml"))?;
    let soul_text = read_text(&directory.join("SOUL.md"))?;
    let soul = soul_text.as_deref().and_then(persona);
    let jobs = read_jobs(&directory.join("cron").join("jobs.json"), timezone, now_ms)?;
    let skills = read_skills(&directory.join("skills"))?;
    let mut memories: Vec<String> = Vec::new();
    for file in ["MEMORY.md", "USER.md"] {
        for entry in memory_entries(read_text(&directory.join("memories").join(file))?.as_deref()) {
            if !memories.contains(&entry) {
                memories.push(entry);
            }
        }
    }
    let mut secret_names = env_names(read_text(&directory.join(".env"))?.as_deref());
    if exists(&directory.join("auth.json")) {
        secret_names.push("auth.json".to_owned());
    }
    Ok(Profile {
        key: key.to_owned(),
        directory: directory.to_owned(),
        name: profile_name(key),
        model: model_label(config.get("model")),
        soul_default: soul_text.is_some() && soul.is_none(),
        soul,
        memories,
        skills: skills.skills,
        skipped_skills: skills.skipped,
        built_in_skills: skills.built_in,
        mcp_servers: mcp_servers(config.get("mcp_servers")),
        routines: jobs.routines,
        skipped_routines: jobs.skipped,
        terminal_backend: terminal_backend(config.get("terminal")),
        gateways: jobs.gateways,
        secret_names,
        has_history: exists(&directory.join("state.db")),
    })
}

/// `readHermesProfiles(root, timezone)`: the default profile and those of `profiles/`; none when there is none.
pub fn read_profiles(root: &Path, timezone: &str, now_ms: i64) -> Outcome<Option<Vec<Profile>>> {
    if !is_directory(root) {
        return Ok(None);
    }
    let mut folders: Vec<(String, PathBuf)> = Vec::new();
    if is_profile(root) {
        folders.push(("default".to_owned(), root.to_owned()));
    }
    let profiles_folder = root.join("profiles");
    if is_directory(&profiles_folder) {
        for name in read_names(&profiles_folder)? {
            let directory = profiles_folder.join(&name);
            if name == "default" || !is_profile_key(&name) {
                continue;
            }
            if is_directory(&directory) && is_profile(&directory) {
                folders.push((name, directory));
            }
        }
    }
    if folders.is_empty() {
        return Ok(None);
    }
    let mut profiles = Vec::new();
    for (key, directory) in folders.into_iter().take(limits::PROFILES) {
        profiles.push(read_profile(&key, &directory, timezone, now_ms)?);
    }
    Ok(Some(profiles))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermes_values_follow_the_reader() {
        assert_eq!(profile_name("my-work_bot"), "My work bot");
        assert_eq!(profile_name("default"), "Hermes");
        assert_eq!(model_label(Some(&json!({ "provider": "openrouter", "default": "x/y" }))).unwrap(), "openrouter · x/y");
        assert_eq!(model_label(Some(&json!({ "provider": "auto" }))), None);
        assert_eq!(persona("<!-- c -->\n# Title"), None);
        assert_eq!(persona("# Title\nBody").unwrap(), "# Title\nBody");
        assert_eq!(memory_entries(Some("a\r\n§\r\nb\n§\n a ")), ["a", "b", "a"]);
        assert_eq!(env_names(Some("export A=1\nB = 2\n# C=3\nA=4")), ["A", "B"]);
        assert_eq!(
            redact_args(&[
                "--token".into(),
                "abc".into(),
                "API_KEY=x".into(),
                "https://u:p@h.test/a#f".into(),
                "https://u:p@h.test/a?q=1".into()
            ]),
            ["--token", "", "API_KEY=", "https://h.test/a", "https://u:p@h.test/a?q=1"]
        );
        assert_eq!(redact_origin("https://h.test/sse"), "https://h.test");
        assert_eq!(redact_origin("https://h.test/"), "https://h.test/");
        assert_eq!(routine_schedule(&json!({ "kind": "interval", "minutes": 120 }), "UTC", 0).unwrap()["unit"], "hours");
        assert_eq!(routine_schedule(&json!({ "kind": "interval", "minutes": 2 }), "UTC", 0), None);
        assert_eq!(
            routine_schedule(&json!({ "kind": "cron", "expr": " 0 9 * * 1 " }), "UTC", 0).unwrap(),
            json!({ "kind": "custom", "expression": "0 9 * * 1" })
        );
        let once = routine_schedule(&json!({ "kind": "once", "run_at": "2030-01-02T03:04:00Z" }), "Asia/Tokyo", 0);
        assert_eq!(once.unwrap(), json!({ "kind": "once", "date": "2030-01-02", "time": "12:04" }));
        assert!(has_skill_code(["scripts/run.txt"]));
        assert!(has_skill_code(["a/B.PY"]));
        assert!(!has_skill_code(["SKILL.md"]));
    }

    #[test]
    fn profiles_are_read_from_a_home_folder() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        std::fs::write(root.join("SOUL.md"), "Be kind.").unwrap();
        std::fs::write(root.join(".env"), "OPENAI_API_KEY=x\n").unwrap();
        std::fs::write(root.join("config.yaml"), "model: gpt\nmcp_servers:\n  web:\n    url: https://h.test/mcp\n").unwrap();
        std::fs::create_dir_all(root.join("profiles/work/cron")).unwrap();
        std::fs::write(root.join("profiles/work/state.db"), "").unwrap();
        std::fs::write(
            root.join("profiles/work/cron/jobs.json"),
            r#"{"jobs":[{"name":"Daily","prompt":"Report","schedule":{"kind":"interval","minutes":1440},"deliver":"telegram:1"},{"prompt":"x","script":"a.sh"}]}"#,
        )
        .unwrap();
        let profiles = read_profiles(root, "UTC", 0).unwrap().unwrap();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].soul.as_deref(), Some("Be kind."));
        assert_eq!(profiles[0].secret_names, ["OPENAI_API_KEY"]);
        assert_eq!(profiles[0].mcp_servers[0]["url"], "https://h.test");
        assert_eq!(profiles[1].name, "Work");
        assert_eq!(profiles[1].routines[0].name, "Daily");
        assert_eq!(profiles[1].skipped_routines, [("x".to_owned(), "routineScript")]);
        assert_eq!(profiles[1].gateways, ["telegram"]);
        assert!(profiles[1].has_history);
    }
}
