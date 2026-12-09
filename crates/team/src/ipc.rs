//! Validators of the IPC contract files that the version adapters call on current shapes:
//! `ipc-agents.ts` (`isAgentSummary`), `ipc-sidebar-layout.ts`, `ipc-agent-profile.ts`, `ipc-agent-analytics.ts`,
//! `ipc-host-analytics.ts`, `ipc-browser-secret.ts`, `ipc-agent-status.ts` (usage windows), `queue-edit-v1.ts`.
//! Every function mirrors the TypeScript one line by line; `Value::Null` and absent keys are different (`undefined`).

use serde_json::{Map, Value};

use crate::error::ProtocolError;
use crate::js::{as_number, is_safe_integer, utf16_len};
use crate::jsdate;
use crate::tz::is_valid_time_zone;
use crate::wire::js_space;

pub(crate) type Obj = Map<String, Value>;
pub(crate) type Res<T = Value> = Result<T, ProtocolError>;

pub(crate) fn err<T>(message: &str) -> Res<T> {
    Err(ProtocolError::new(message))
}

pub(crate) fn rec(value: Option<&Value>) -> Option<&Obj> {
    value.and_then(Value::as_object)
}

pub(crate) fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

pub(crate) fn bounded(value: Option<&Value>, maximum: usize) -> bool {
    string(value).is_some_and(|s| utf16_len(s) <= maximum)
}

pub(crate) fn ident(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 128)
}

pub(crate) fn flag(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(_)))
}

pub(crate) fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(as_number)
}

pub(crate) fn is_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

pub(crate) fn one_of(values: &[&str], value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| values.contains(&s))
}

/// `value.trim().length > 0`.
pub(crate) fn has_text(value: &str) -> bool {
    value.chars().any(|c| !js_space(c))
}

pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(js_space)
}

fn list(value: Option<&Value>) -> Option<&Vec<Value>> {
    value.and_then(Value::as_array)
}

// ---- agent summary -------------------------------------------------------------------------------------------------

pub const AGENT_PROVIDERS: &[&str] = &[
    "codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi",
    "devin", "copilot", "mistral",
];

pub(crate) fn is_agent_provider(value: Option<&Value>) -> bool {
    one_of(AGENT_PROVIDERS, value)
}

/// `isProviderAccountId`: `/^(?:default|a[0-9a-f]{16})$/u`.
pub(crate) fn is_provider_account_id(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| s == "default" || (s.len() == 17 && s.starts_with('a') && s[1..].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))))
}

/// `isAgentModel`.
pub(crate) fn is_agent_model(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| {
        let b = s.as_bytes();
        !b.is_empty()
            && utf16_len(s) <= 160
            && b[0].is_ascii_alphanumeric()
            && b.iter().all(|c| c.is_ascii_alphanumeric() || b"._:/[],=-".contains(c))
    })
}

pub(crate) const REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

pub(crate) fn is_reasoning_effort(value: Option<&Value>) -> bool {
    one_of(REASONING_EFFORTS, value)
}

/// `isAvatarSeed`: `/^[a-z0-9:-]{1,128}$/`.
pub(crate) fn is_avatar_seed(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| !s.is_empty() && s.len() <= 128 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b':' || c == b'-'))
}

pub(crate) const AVATAR_HUES: [f64; 10] = [0.0, 30.0, 55.0, 100.0, 150.0, 185.0, 215.0, 245.0, 280.0, 320.0];

pub(crate) fn is_avatar_hue(value: Option<&Value>) -> bool {
    num(value).is_some_and(|n| AVATAR_HUES.contains(&n))
}

/// `isAvatarColor`: `/^#[0-9a-f]{6}$/`.
pub(crate) fn is_avatar_color(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}

fn nonempty(value: Option<&Value>, maximum: usize) -> bool {
    bounded(value, maximum) && string(value).is_some_and(|s| !s.is_empty())
}

/// `isAgentSessionSettingOverrides`.
fn is_session_overrides(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    map.len() <= 32
        && map.iter().all(|(identity, values)| {
            let Some(values) = values.as_object() else { return false };
            nonempty(Some(&Value::String(identity.clone())), 160)
                && values.len() <= 64
                && values.iter().all(|(key, entry)| nonempty(Some(&Value::String(key.clone())), 256) && (entry.is_boolean() || bounded(Some(entry), 4096)))
        })
}

fn is_session_resets(value: Option<&Value>) -> bool {
    list(value).is_some_and(|items| items.len() <= 32 && items.iter().all(|i| nonempty(Some(i), 160)))
}

fn is_folders(value: Option<&Value>) -> bool {
    list(value).is_some_and(|items| items.len() <= 32 && items.iter().all(|i| bounded(Some(i), 4096) && string(Some(i)).is_some_and(|s| !s.is_empty())))
}

pub(crate) fn is_model_choice(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    is_agent_provider(map.get("provider")) && is_agent_model(map.get("model")) && (map.get("providerAccountId").is_none() || is_provider_account_id(map.get("providerAccountId")))
}

pub(crate) fn is_agent_pending_runtime(value: Option<&Value>) -> bool {
    rec(value).is_some_and(|map| is_model_choice(value) && is_reasoning_effort(map.get("reasoningEffort")))
}

fn is_usage_limit_return(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    is_model_choice(value)
        && is_reasoning_effort(map.get("reasoningEffort"))
        && (map.get("cause").is_none() || matches!(map.get("cause"), Some(Value::String(_))))
        && (map.get("fastMode").is_none() || flag(map.get("fastMode")))
        && (map.get("ultrafast").is_none() || flag(map.get("ultrafast")))
}

fn is_backup_models(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    flag(map.get("automatic")) && list(map.get("order")).is_some_and(|order| order.len() <= 8 && order.iter().all(|c| is_model_choice(Some(c))))
}

fn is_marketplace_source(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    ident(map.get("listingId"))
        && ident(map.get("versionId"))
        && num(map.get("version")).is_some_and(is_integer)
        && list(map.get("skillIds")).is_some_and(|items| items.len() <= 100 && items.iter().all(|i| ident(Some(i))))
        && list(map.get("routineIds")).is_some_and(|items| items.len() <= 64 && items.iter().all(|i| ident(Some(i))))
}

pub(crate) fn is_hidden_at(value: Option<&Value>) -> bool {
    bounded(value, 64) && string(value).is_some_and(|s| !s.is_empty() && jsdate::parse(s).is_some())
}

fn is_browser_profile_id(value: Option<&Value>) -> bool {
    string(value).is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
}

/// `isAgentSummary`.
pub fn is_agent_summary(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    is_agent_provider(map.get("provider")) && has_agent_summary_fields(map)
}

/// `isClientAgentSummary`: the provider may be a foreign provider id.
pub(crate) fn is_client_agent_summary(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    is_agent_provider_ref(map.get("provider")) && has_agent_summary_fields(map)
}

/// `isAgentProviderRef`: a known provider or a foreign id (`/^[a-z][a-z0-9-]{0,63}$/u`).
pub(crate) fn is_agent_provider_ref(value: Option<&Value>) -> bool {
    is_agent_provider(value)
        || string(value).is_some_and(|s| {
            let b = s.as_bytes();
            !b.is_empty() && b.len() <= 64 && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        })
}

fn has_agent_summary_fields(map: &Obj) -> bool {
    let absent = |key: &str| map.get(key).is_none();
    let get = |key: &str| map.get(key);
    ident(get("id"))
        && bounded(get("name"), 80)
        && bounded(get("title"), 120)
        && bounded(get("description"), 2_000)
        && flag(get("notifications"))
        && is_agent_model(get("model"))
        && is_reasoning_effort(get("reasoningEffort"))
        && (absent("sessionSettingOverrides") || is_session_overrides(get("sessionSettingOverrides")))
        && (absent("sessionSettingResets") || is_session_resets(get("sessionSettingResets")))
        && (absent("access") || one_of(&["full", "workspace"], get("access")))
        && (absent("additionalFolders") || is_folders(get("additionalFolders")))
        && (absent("excludedFolders") || is_folders(get("excludedFolders")))
        && (absent("computerUse") || flag(get("computerUse")))
        && (absent("memory") || flag(get("memory")))
        && (absent("allowAutomation") || flag(get("allowAutomation")))
        && (absent("allowNewChat") || flag(get("allowNewChat")))
        && (absent("quickAcknowledgement") || flag(get("quickAcknowledgement")))
        && (absent("ownBrowserSession") || flag(get("ownBrowserSession")))
        && (absent("browserProfileId") || is_browser_profile_id(get("browserProfileId")))
        && (absent("fastMode") || flag(get("fastMode")))
        && (absent("ultrafast") || flag(get("ultrafast")))
        && (absent("busyMessageMode") || one_of(&["queue", "steer"], get("busyMessageMode")))
        && (absent("taskLimit") || num(get("taskLimit")).is_some_and(|n| is_integer(n) && (1.0..=4.0).contains(&n)))
        && (absent("providerAccountId") || is_provider_account_id(get("providerAccountId")))
        && (absent("backupModels") || is_backup_models(get("backupModels")))
        && (absent("usageLimitReturn") || is_usage_limit_return(get("usageLimitReturn")))
        && (absent("pendingRuntime") || is_agent_pending_runtime(get("pendingRuntime")))
        && (absent("pinnedAccountId") || is_provider_account_id(get("pinnedAccountId")))
        && (absent("hiddenAt") || is_hidden_at(get("hiddenAt")))
        && (absent("projectId") || ident(get("projectId")))
        && (matches!(get("threadId"), Some(Value::Null)) || ident(get("threadId")))
        && bounded(get("workspacePath"), 4096)
        && bounded(get("preview"), 100_000)
        && (matches!(get("updatedAt"), Some(Value::Null)) || bounded(get("updatedAt"), 160))
        && is_avatar_seed(get("avatarSeed"))
        && (matches!(get("avatarHue"), Some(Value::Null)) || is_avatar_hue(get("avatarHue")))
        && (absent("avatarColor") || matches!(get("avatarColor"), Some(Value::Null)) || is_avatar_color(get("avatarColor")))
        && (absent("chatColor") || is_avatar_color(get("chatColor")))
        && (matches!(get("avatarUrl"), Some(Value::Null)) || bounded(get("avatarUrl"), 2_048))
        && (absent("marketplaceSource") || is_marketplace_source(get("marketplaceSource")))
}

// ---- sidebar layout ------------------------------------------------------------------------------------------------

/// `isSidebarLayoutSnapshot`.
pub fn is_sidebar_layout_snapshot(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    if !num(map.get("revision")).is_some_and(|n| is_integer(n) && n >= 0.0) {
        return false;
    }
    let (Some(sections), Some(order), Some(assignments), Some(agent_order)) =
        (list(map.get("sections")), list(map.get("order")), rec(map.get("agentAssignments")), list(map.get("agentOrder")))
    else {
        return false;
    };
    let mut section_ids: Vec<&str> = Vec::new();
    for section in sections {
        let Some(section) = section.as_object() else { return false };
        let (Some(id), Some(_)) = (string(section.get("id")), string(section.get("name"))) else { return false };
        if section.get("parentId").is_some() && string(section.get("parentId")).is_none() {
            return false;
        }
        if section_ids.contains(&id) {
            return false;
        }
        section_ids.push(id);
    }
    let mut expected: Vec<&str> = vec!["people", "unassigned"];
    for id in &section_ids {
        if !expected.contains(id) {
            expected.push(id);
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    let complete = order.len() == expected.len()
        && order.iter().all(|id| string(Some(id)).is_some_and(|id| expected.contains(&id)))
        && order.iter().all(|id| {
            let id = id.as_str().unwrap_or("");
            let fresh = !seen.contains(&id);
            seen.push(id);
            fresh
        });
    let mut seen_agents: Vec<&str> = Vec::new();
    complete
        && assignments.values().all(Value::is_string)
        && agent_order.iter().all(Value::is_string)
        && agent_order.iter().all(|id| {
            let id = id.as_str().unwrap_or("");
            let fresh = !seen_agents.contains(&id);
            seen_agents.push(id);
            fresh
        })
}

// ---- agent profile -------------------------------------------------------------------------------------------------

fn is_bounded_profile_draft(value: Option<&Value>) -> bool {
    let Some(map) = rec(value) else { return false };
    bounded(map.get("name"), 80)
        && bounded(map.get("title"), 120)
        && bounded(map.get("description"), 2_000)
        && is_avatar_seed(map.get("avatarSeed"))
        && (matches!(map.get("avatarHue"), Some(Value::Null)) || is_avatar_hue(map.get("avatarHue")))
        && (matches!(map.get("sectionId"), Some(Value::Null)) || ident(map.get("sectionId")))
}

fn is_agent_profile_draft(value: Option<&Value>) -> bool {
    is_bounded_profile_draft(value)
        && rec(value).is_some_and(|map| string(map.get("name")).is_some_and(has_text) && string(map.get("description")).is_some_and(has_text))
}

/// `isUuidV4`: `/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/iu`.
pub(crate) fn is_uuid_v4(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            14 => *c == b'4',
            19 => matches!(c.to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b'),
            _ => c.is_ascii_hexdigit(),
        })
}

fn set(map: &mut Obj, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        map.insert(key.into(), value.clone());
    }
}

/// `parseGenerateAgentProfile` (result as JSON, undefined keys dropped like `JSON.stringify`).
pub fn parse_generate_agent_profile(value: &Value) -> Res {
    let fail = || err("Provide a valid profile prompt and draft.");
    let Some(map) = value.as_object() else { return fail() };
    if !bounded(map.get("prompt"), 100_000) || !string(map.get("prompt")).is_some_and(has_text) {
        return fail();
    }
    if map.get("agentId").is_some() && !ident(map.get("agentId")) {
        return fail();
    }
    if map.get("draft").is_some() && !is_bounded_profile_draft(map.get("draft")) {
        return fail();
    }
    let mut out = Obj::new();
    out.insert("prompt".into(), Value::String(js_trim(string(map.get("prompt")).unwrap_or("")).to_string()));
    set(&mut out, "agentId", map.get("agentId"));
    set(&mut out, "draft", map.get("draft"));
    Ok(Value::Object(out))
}

/// `decodeAgentProfileDraft`.
pub fn decode_agent_profile_draft(value: &Value) -> Res {
    let Some(map) = value.as_object().filter(|_| is_agent_profile_draft(Some(value))) else {
        return err("The generated profile is invalid. Try revising your prompt.");
    };
    let trimmed = |key: &str| Value::String(js_trim(string(map.get(key)).unwrap_or("")).to_string());
    let mut out = Obj::new();
    out.insert("name".into(), trimmed("name"));
    out.insert("title".into(), trimmed("title"));
    out.insert("description".into(), trimmed("description"));
    out.insert("avatarSeed".into(), map["avatarSeed"].clone());
    out.insert("avatarHue".into(), map["avatarHue"].clone());
    out.insert("sectionId".into(), map["sectionId"].clone());
    Ok(Value::Object(out))
}

/// `parseSaveAgentProfile`.
pub fn parse_save_agent_profile(value: &Value) -> Res {
    let fail = || err("Provide a valid reviewed profile and initial message.");
    let Some(map) = value.as_object() else { return fail() };
    let uuid = bounded(map.get("operationId"), 36) && string(map.get("operationId")).is_some_and(is_uuid_v4);
    let has_initial_text = string(map.get("initialMessage")).is_some_and(has_text);
    if !uuid
        || !is_agent_profile_draft(map.get("draft"))
        || (map.get("agentId").is_some() && !ident(map.get("agentId")))
        || (map.get("initialMessage").is_some() && !bounded(map.get("initialMessage"), 100_000))
        || (map.get("agentId").is_none() && !has_initial_text)
    {
        return fail();
    }
    let mut out = Obj::new();
    out.insert("operationId".into(), map["operationId"].clone());
    out.insert("draft".into(), decode_agent_profile_draft(&map["draft"])?);
    set(&mut out, "agentId", map.get("agentId"));
    set(&mut out, "initialMessage", map.get("initialMessage"));
    Ok(Value::Object(out))
}

/// `decodeSaveAgentProfileResult`.
pub fn decode_save_agent_profile_result(value: &Value) -> Res {
    let ok = value.as_object().is_some_and(|map| is_agent_summary(map.get("agent")) && is_sidebar_layout_snapshot(map.get("layout")));
    if !ok {
        return err("Invalid saved agent profile.");
    }
    let map = value.as_object().expect("checked");
    let mut out = Obj::new();
    out.insert("agent".into(), map["agent"].clone());
    out.insert("layout".into(), map["layout"].clone());
    Ok(Value::Object(out))
}

// ---- browser secret ------------------------------------------------------------------------------------------------

/// `isRequestId`.
pub(crate) fn is_request_id(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Number(_))) || ident(value)
}

/// `parseBrowserSecretResponse`.
pub fn parse_browser_secret_response(value: &Value) -> Res {
    let fail = || err("Invalid secure authentication response.");
    let Some(map) = value.as_object() else { return fail() };
    if !is_request_id(map.get("requestId")) || !ident(map.get("agentId")) {
        return fail();
    }
    let mut out = Obj::new();
    out.insert("requestId".into(), map["requestId"].clone());
    out.insert("agentId".into(), map["agentId"].clone());
    match string(map.get("decision")) {
        Some(decision @ ("cancel" | "takeover")) => {
            out.insert("decision".into(), Value::String(decision.into()));
            Ok(Value::Object(out))
        }
        Some("submit") if string(map.get("secret")).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 4096) => {
            out.insert("decision".into(), Value::String("submit".into()));
            out.insert("secret".into(), map["secret"].clone());
            Ok(Value::Object(out))
        }
        _ => fail(),
    }
}

// ---- analytics -----------------------------------------------------------------------------------------------------

fn analytics_number(value: Option<&Value>) -> Res<f64> {
    match num(value) {
        Some(n) if n.is_finite() && n >= 0.0 => Ok(n),
        _ => err("Invalid analytics number."),
    }
}

fn nullable_number(value: Option<&Value>) -> Res<Value> {
    if matches!(value, Some(Value::Null)) {
        return Ok(Value::Null);
    }
    analytics_number(value)?;
    Ok(value.cloned().unwrap_or(Value::Null))
}

fn token(value: Option<&Value>) -> Res<Value> {
    let parsed = nullable_number(value)?;
    if let Some(n) = parsed.as_f64()
        && !is_safe_integer(n)
    {
        return err("Invalid analytics token count.");
    }
    Ok(parsed)
}

/// `dateValue`.
fn date_value(value: Option<&Value>) -> Res<String> {
    let invalid = || err("Invalid analytics date.");
    let Some(text) = string(value) else { return invalid() };
    let b = text.as_bytes();
    let shape = b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if !shape {
        return invalid();
    }
    let Some(ms) = jsdate::parse(text).filter(|ms| ms.is_finite()) else { return invalid() };
    if iso_date(ms) != text {
        return invalid();
    }
    Ok(text.to_string())
}

/// `new Date(ms).toISOString().slice(0, 10)` for the years 0000 to 9999.
fn iso_date(ms: f64) -> String {
    let days = (ms / 86_400_000.0).floor() as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `parseAnalyticsRange`: start, end and time zone in this order.
fn parse_analytics_range(value: &Value) -> Res<(String, String, String)> {
    let Some(map) = value.as_object() else { return err("Invalid analytics request.") };
    let Some(zone) = string(map.get("timeZone")).filter(|z| utf16_len(z) <= 100) else { return err("Invalid analytics request.") };
    let start = date_value(map.get("startDate"))?;
    let end = date_value(map.get("endDate"))?;
    let span = |text: &str| jsdate::parse(text).unwrap_or(f64::NAN);
    if start > end || span(&end) - span(&start) > 366.0 * 86_400_000.0 {
        return err("Choose an analytics range of at most 367 days.");
    }
    if !is_valid_time_zone(zone) {
        return err("Invalid analytics time zone.");
    }
    Ok((start, end, zone.to_string()))
}

fn timestamp(value: Option<&Value>) -> Res<Value> {
    match string(value) {
        Some(text) if jsdate::parse(text).is_some_and(f64::is_finite) => Ok(Value::String(text.into())),
        _ => err("Invalid analytics timestamp."),
    }
}

fn put(map: &mut Obj, key: &str, value: Value) {
    map.insert(key.into(), value);
}

fn usage_tokens(map: &Obj, out: &mut Obj) -> Res<()> {
    for key in ["uncachedInput", "cachedInput", "cacheCreation", "output"] {
        put(out, key, token(map.get(key))?);
    }
    Ok(())
}

/// `totals`.
fn totals(value: Option<&Value>) -> Res<Obj> {
    let Some(map) = rec(value) else { return err("Invalid analytics totals.") };
    let mut out = Obj::new();
    usage_tokens(map, &mut out)?;
    analytics_number(map.get("processedTokens"))?;
    put(&mut out, "processedTokens", map["processedTokens"].clone());
    put(&mut out, "estimatedCostUsd", nullable_number(map.get("estimatedCostUsd"))?);
    for key in ["sessions", "userMessages", "assistantMessages", "turns", "missingUsageTurns", "unpricedRecords", "incompleteRecords"] {
        analytics_number(map.get(key))?;
        put(&mut out, key, map[key].clone());
    }
    Ok(out)
}

fn merged(mut base: Obj, extra: Obj) -> Obj {
    for (key, value) in extra {
        base.insert(key, value);
    }
    base
}

/// `decodeAnalyticsReport`: the range first, then the rest.
fn decode_analytics_report(value: &Value) -> Res<Obj> {
    let (start, end, zone) = parse_analytics_range(value)?;
    let map = value.as_object();
    let (Some(daily), Some(models)) = (list(map.and_then(|m| m.get("daily"))), list(map.and_then(|m| m.get("models")))) else {
        return err("Invalid agent analytics.");
    };
    let map = map.expect("checked");
    let mut out = Obj::new();
    put(&mut out, "startDate", Value::String(start));
    put(&mut out, "endDate", Value::String(end));
    put(&mut out, "timeZone", Value::String(zone));
    put(&mut out, "collectionStartedAt", timestamp(map.get("collectionStartedAt"))?);
    put(&mut out, "updatedAt", if matches!(map.get("updatedAt"), Some(Value::Null)) { Value::Null } else { timestamp(map.get("updatedAt"))? });
    put(&mut out, "totals", Value::Object(totals(map.get("totals"))?));
    let mut days = Vec::new();
    for day in daily {
        if !day.is_object() {
            return err("Invalid daily analytics.");
        }
        let mut row = totals(Some(day))?;
        put(&mut row, "date", Value::String(date_value(day.get("date"))?));
        days.push(Value::Object(row));
    }
    put(&mut out, "daily", Value::Array(days));
    let mut rows = Vec::new();
    for model in models {
        let shape = model.is_object()
            && string(model.get("provider")).is_some()
            && string(model.get("model")).is_some()
            && bounded(model.get("model"), 256)
            && bounded(model.get("provider"), 100);
        if !shape || analytics_number(model.get("share"))? > 1.0 {
            return err("Invalid model analytics.");
        }
        let mut row = totals(Some(model))?;
        put(&mut row, "provider", model["provider"].clone());
        put(&mut row, "model", model["model"].clone());
        put(&mut row, "share", model["share"].clone());
        rows.push(Value::Object(row));
    }
    put(&mut out, "models", Value::Array(rows));
    Ok(out)
}

/// `decodeAgentAnalytics`.
pub fn decode_agent_analytics(value: &Value) -> Res {
    let report = decode_analytics_report(value)?;
    let map = value.as_object().expect("the report decoder checked");
    if !string(map.get("agentId")).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 256) {
        return err("Invalid analytics request.");
    }
    let mut input = Obj::new();
    for key in ["startDate", "endDate", "timeZone"] {
        put(&mut input, key, report[key].clone());
    }
    put(&mut input, "agentId", map["agentId"].clone());
    Ok(Value::Object(merged(report, input)))
}

fn analytics_agents(value: Option<&Value>) -> Res {
    let Some(rows) = list(value) else { return err("Invalid agent analytics rows.") };
    let mut out = Vec::new();
    for agent in rows {
        if !agent.is_object() || !string(agent.get("agentId")).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 256) {
            return err("Invalid agent analytics row.");
        }
        if analytics_number(agent.get("share"))? > 1.0 {
            return err("Invalid agent analytics row.");
        }
        let mut row = totals(Some(agent))?;
        put(&mut row, "agentId", agent["agentId"].clone());
        put(&mut row, "share", agent["share"].clone());
        out.push(Value::Object(row));
    }
    Ok(Value::Array(out))
}

fn analytics_provider_days(value: Option<&Value>) -> Res {
    let Some(rows) = list(value) else { return err("Invalid provider analytics rows.") };
    let mut out = Vec::new();
    for cell in rows {
        if !cell.is_object() || !string(cell.get("provider")).is_some() || !bounded(cell.get("provider"), 100) {
            return err("Invalid provider analytics row.");
        }
        let mut row = Obj::new();
        put(&mut row, "date", Value::String(date_value(cell.get("date"))?));
        put(&mut row, "provider", cell["provider"].clone());
        analytics_number(cell.get("processedTokens"))?;
        put(&mut row, "processedTokens", cell["processedTokens"].clone());
        if cell.get("cachedInput").is_some() {
            put(&mut row, "cachedInput", token(cell.get("cachedInput"))?);
        }
        put(&mut row, "estimatedCostUsd", nullable_number(cell.get("estimatedCostUsd"))?);
        out.push(Value::Object(row));
    }
    Ok(Value::Array(out))
}

fn analytics_skills(value: Option<&Value>) -> Res {
    let Some(rows) = list(value) else { return err("Invalid skill analytics rows.") };
    let count = |v: Option<&Value>| num(v).is_some_and(|n| is_safe_integer(n) && n >= 0.0);
    let mut out = Vec::new();
    for row in rows {
        let ok = row.is_object()
            && string(row.get("skill")).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 128)
            && count(row.get("loads"))
            && count(row.get("tokens"))
            && count(row.get("agents"))
            && (matches!(row.get("estimatedCostUsd"), Some(Value::Null)) || num(row.get("estimatedCostUsd")).is_some_and(|n| n >= 0.0))
            && num(row.get("share")).is_some_and(|n| (0.0..=1.0).contains(&n));
        if !ok {
            return err("Invalid skill analytics row.");
        }
        let mut copy = Obj::new();
        for key in ["skill", "loads", "tokens", "estimatedCostUsd", "agents", "share"] {
            put(&mut copy, key, row[key].clone());
        }
        out.push(Value::Object(copy));
    }
    Ok(Value::Array(out))
}

/// `decodeHostAnalytics`.
pub fn decode_host_analytics(value: &Value) -> Res {
    let Some(map) = value.as_object() else { return err("Invalid analytics request.") };
    let report = decode_analytics_report(value)?;
    // parseHostAnalyticsInput: the range, then the optional agent filter.
    let mut input = Obj::new();
    for key in ["startDate", "endDate", "timeZone"] {
        put(&mut input, key, report[key].clone());
    }
    if map.get("agentId").is_some() {
        if !string(map.get("agentId")).is_some_and(|s| !s.is_empty() && utf16_len(s) <= 256) {
            return err("Invalid analytics agent filter.");
        }
        put(&mut input, "agentId", map["agentId"].clone());
    }
    let mut out = merged(report, input);
    put(&mut out, "agents", analytics_agents(map.get("agents"))?);
    put(&mut out, "providerDaily", analytics_provider_days(map.get("providerDaily"))?);
    if map.get("skills").is_some() {
        put(&mut out, "skills", analytics_skills(map.get("skills"))?);
    }
    Ok(Value::Object(out))
}
