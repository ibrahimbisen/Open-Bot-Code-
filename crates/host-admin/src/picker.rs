//! The picker part of `ModelVisibility` (src/main/model-visibility.ts): the release catalog of OpenCode
//! (`ModelReleaseCatalog`, `<cache>/opencode/models.json`), the models that each picker shows by default, and the
//! `listing` of each model (`new`, `older`, `kept`). `agent:list-models` and the team API (`listings`, `kept`) use it
//! with the hidden models of [`crate::models::ModelVisibility`].
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use base64::Engine;
use serde_json::{Map, Value};

use crate::HostAdmin;
use crate::handlers::blocking;
use crate::models::ModelVisibility;
use crate::values::js_order;

/// `SHORT_LIST`.
const SHORT_LIST: usize = 12;
/// `NEWEST_FAMILIES`.
const NEWEST_FAMILIES: usize = 12;
/// `NEWEST_FAMILIES_PER_SERVICE`.
const NEWEST_FAMILIES_PER_SERVICE: usize = 4;
/// `DAY_MS`.
const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
/// `FAMILY_AGE_LIMIT_MS`.
const FAMILY_AGE_LIMIT_MS: f64 = 120.0 * DAY_MS;
/// `NEW_MODEL_MS`.
const NEW_MODEL_MS: f64 = 7.0 * DAY_MS;
/// `RECOMMENDED_MODELS` (`opencode`: `OPENCODE_RECOMMENDED_FREE_MODELS`).
const OPENCODE_RECOMMENDED_FREE_MODELS: [&str; 3] = ["opencode/beam-free", "opencode/big-pickle", "opencode/glm-5.3-flash-free"];
/// `DEFAULT_CUSTOM_PROVIDER_HARNESS`.
const DEFAULT_CUSTOM_PROVIDER_HARNESS: &str = "opencode";
/// `CUSTOM_PROVIDER_LIMITS`.
const CONTEXT_WINDOW: (f64, f64) = (1_024.0, 100_000_000.0);
const MAX_OUTPUT: (f64, f64) = (256.0, 1_000_000.0);
/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `ModelRelease`.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub date: String,
    pub family: String,
    pub agent_ready: bool,
}

/// `ModelLimits`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub context_window: f64,
    pub max_output: Option<f64>,
}

/// `Releases`: the parsed catalog.
#[derive(Debug, Default)]
pub struct Releases {
    models: HashMap<String, Release>,
    names: HashMap<String, Release>,
    services: HashSet<String>,
    limits: HashMap<String, Limits>,
    name_limits: HashMap<String, Vec<Limits>>,
}

impl Releases {
    fn release(&self, key: &str) -> Option<&Release> {
        self.models.get(key)
    }

    fn release_by_name(&self, name: &str) -> Option<&Release> {
        self.names.get(name)
    }

    fn knows_service(&self, service: &str) -> bool {
        self.services.contains(service)
    }

    /// `catalogLimits(modelId)`: the limits of the exact `service/model`, else the most common limits of the name.
    pub fn limits(&self, model_id: &str) -> Option<Limits> {
        let lower = model_id.to_lowercase();
        let parts: Vec<&str> = lower.split('/').collect();
        if parts.len() > 1
            && let Some(exact) = self.limits.get(&parts[parts.len() - 2..].join("/"))
        {
            return Some(*exact);
        }
        let listed = self.name_limits.get(&model_name(model_id))?;
        let context_window = most_common(listed.iter().map(|limits| limits.context_window))?;
        let max_output = most_common(
            listed.iter().filter(|limits| limits.context_window == context_window).filter_map(|limits| limits.max_output),
        );
        Some(Limits { context_window, max_output })
    }
}

fn most_common(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut counts: Vec<(f64, usize)> = Vec::new();
    for value in values {
        match counts.iter_mut().find(|(known, _)| *known == value) {
            Some(entry) => entry.1 += 1,
            None => counts.push((value, 1)),
        }
    }
    counts.sort_by(|(left, left_count), (right, right_count)| right_count.cmp(left_count).then(left.total_cmp(right)));
    counts.first().map(|(value, _)| *value)
}

/// `modelName(id)`: the part after the last `/`, lower case, dots as dashes.
fn model_name(id: &str) -> String {
    let last = id.rfind('/').map_or(id, |slash| &id[slash + 1..]);
    last.to_lowercase().replace('.', "-")
}

fn safe_integer_in(value: Option<&Value>, (min, max): (f64, f64)) -> Option<f64> {
    let number = value?.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER && number >= min && number <= max).then_some(number)
}

/// `listedLimits(limit)`.
fn listed_limits(limit: Option<&Value>) -> Option<Limits> {
    let limit = limit?.as_object()?;
    let context_window = safe_integer_in(limit.get("context"), CONTEXT_WINDOW)?;
    let max_output = safe_integer_in(limit.get("output"), MAX_OUTPUT).filter(|output| *output < context_window);
    Some(Limits { context_window, max_output })
}

/// `writesText(modalities)`.
fn writes_text(modalities: Option<&Value>) -> bool {
    match modalities.and_then(Value::as_object).and_then(|modalities| modalities.get("output")).and_then(Value::as_array) {
        Some(output) => output.iter().any(|kind| kind == "text"),
        None => true,
    }
}

/// `parseReleases(value)`: the catalog file of OpenCode (models.dev).
pub fn parse_releases(value: &Value) -> Releases {
    let mut releases = Releases::default();
    let value = js_order(value.clone());
    let Some(services) = value.as_object() else { return releases };
    for (service, entry) in services {
        let Some(models) = entry.as_object().and_then(|entry| entry.get("models")).and_then(Value::as_object) else {
            continue;
        };
        releases.services.insert(service.clone());
        for (model, details) in models {
            let Some(details) = details.as_object() else { continue };
            if let Some(limits) = listed_limits(details.get("limit")) {
                releases.limits.insert(format!("{service}/{model}").to_lowercase(), limits);
                releases.name_limits.entry(model_name(model)).or_default().push(limits);
            }
            let Some(date) = details.get("release_date").and_then(Value::as_str) else { continue };
            let release = Release {
                date: date.to_owned(),
                family: details.get("family").and_then(Value::as_str).unwrap_or_default().to_owned(),
                agent_ready: details.get("status").is_none_or(|status| status != "deprecated")
                    && details.get("tool_call") != Some(&Value::Bool(false))
                    && writes_text(details.get("modalities")),
            };
            releases.models.insert(format!("{service}/{model}"), release.clone());
            let name = model_name(model);
            let merged = match releases.names.get(&name) {
                Some(known) => Release {
                    date: if js_less(&known.date, &release.date) { known.date.clone() } else { release.date.clone() },
                    family: if known.family.is_empty() { release.family.clone() } else { known.family.clone() },
                    agent_ready: known.agent_ready || release.agent_ready,
                },
                None => release,
            };
            releases.names.insert(name, merged);
        }
    }
    releases
}

/// `left < right` of two JS strings (UTF-16 code units).
fn js_less(left: &str, right: &str) -> bool {
    left.encode_utf16().lt(right.encode_utf16())
}

/// `ModelReleaseCatalog`: the newest of the catalog files of OpenCode, read again when it changes.
pub struct ReleaseCatalog {
    paths: Vec<PathBuf>,
    loaded: Mutex<Option<(PathBuf, SystemTime, Arc<Releases>)>>,
}

impl ReleaseCatalog {
    /// `new ModelReleaseCatalog(env, home)`: `<XDG_CACHE_HOME or ~/.cache>/opencode/models.json`, then the same file
    /// in the confined cache of OpenCode (`OPENCODE_CONFINED_ENV.XDG_CACHE_HOME`).
    pub fn new(xdg_cache_home: Option<&str>, home: &Path, confined_cache: Option<PathBuf>) -> Self {
        let cache = xdg_cache_home.map(str::trim).filter(|cache| !cache.is_empty()).map_or_else(|| home.join(".cache"), PathBuf::from);
        let mut paths = vec![cache.join("opencode").join("models.json")];
        paths.extend(confined_cache.map(|confined| confined.join("opencode").join("models.json")));
        Self { paths, loaded: Mutex::new(None) }
    }

    /// The catalog of this process: `process.env.XDG_CACHE_HOME`, the home folder, and the confined cache
    /// `<tmpdir>/codebot-confined-cache` of process-confinement.ts.
    pub fn of_process() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_default();
        let cache = std::env::var("XDG_CACHE_HOME").ok();
        Self::new(cache.as_deref(), &home, Some(std::env::temp_dir().join("codebot-confined-cache")))
    }

    /// `lookup()` (blocking): a file that cannot be read or parsed gives an empty catalog.
    pub fn lookup(&self) -> Arc<Releases> {
        let mut files: Vec<(PathBuf, SystemTime)> = self
            .paths
            .iter()
            .filter_map(|path| std::fs::metadata(path).and_then(|info| info.modified()).ok().map(|modified| (path.clone(), modified)))
            .collect();
        files.sort_by_key(|file| std::cmp::Reverse(file.1));
        let Some((path, modified)) = files.into_iter().next() else { return Arc::new(Releases::default()) };
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, at, releases)) = loaded.as_ref()
            && *known == path
            && *at == modified
        {
            return Arc::clone(releases);
        }
        let releases = Arc::new(
            std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .map(|value| parse_releases(&value))
                .unwrap_or_default(),
        );
        *loaded = Some((path, modified, Arc::clone(&releases)));
        releases
    }
}

/// `CatalogMatch`.
#[derive(Debug, Clone)]
struct CatalogMatch {
    service: String,
    base: String,
    release: Option<Release>,
}

/// `matchCatalog(modelId, lookup)`.
fn match_catalog(model_id: &str, lookup: &Releases) -> CatalogMatch {
    let key = match model_id.find(',') {
        Some(comma) if comma > 0 => &model_id[..comma],
        _ => model_id,
    }
    .replacen(':', "/", 1);
    let slash = key.find('/').filter(|slash| *slash > 0);
    let service = slash.map_or("", |slash| &key[..slash]).to_owned();
    if !lookup.knows_service(&service) {
        let release = lookup.release_by_name(&model_name(&key)).cloned();
        return CatalogMatch { service, base: key, release };
    }
    if let Some(exact) = lookup.release(&key) {
        return CatalogMatch { service, release: Some(exact.clone()), base: key };
    }
    // `key.indexOf("/")` is -1 without a slash, and 0 counts as no service: `variant > slash`.
    let first = key.find('/').map_or(-1, |slash| slash as i64);
    let base = match key.rfind('/') {
        Some(variant) if variant as i64 > first => key[..variant].to_owned(),
        _ => key.clone(),
    };
    let release = lookup.release(&base).cloned();
    CatalogMatch { service, base, release }
}

/// A model of a name shape: its version and its release.
type Sibling = (Vec<u32>, Option<Release>);
/// The newest model of each family of a service (a JS `Map`: family, then base and date).
type Families = Vec<(String, (String, String))>;

struct ModelMatch {
    id: String,
    found: CatalogMatch,
}

fn ascii_digits(segment: &str, lengths: std::ops::RangeInclusive<usize>) -> bool {
    lengths.contains(&segment.len()) && segment.bytes().all(|byte| byte.is_ascii_digit())
}

/// `name.replace(/-\d{8}(?=-|$)/gu, "")`: every later dash part of exactly 8 digits goes.
fn without_dates(name: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for (index, segment) in name.split('-').enumerate() {
        if index == 0 || !ascii_digits(segment, 8..=8) {
            kept.push(segment);
        }
    }
    kept.join("-")
}

/// `versionedName(match)`: the shape of the name around its first version (`/(?<=^|-)\d{1,3}(?:-\d{1,3})*(?=-|$)/u`).
fn versioned_name(found: &CatalogMatch) -> Option<(String, Vec<u32>)> {
    let name = without_dates(&model_name(&found.base));
    let segments: Vec<&str> = name.split('-').collect();
    let first = segments.iter().position(|segment| ascii_digits(segment, 1..=3))?;
    let count = segments[first..].iter().take_while(|segment| ascii_digits(segment, 1..=3)).count();
    let version: Vec<u32> = segments[first..first + count].iter().filter_map(|segment| segment.parse().ok()).collect();
    let start: usize = segments[..first].iter().map(|segment| segment.len() + 1).sum();
    let length = segments[first..first + count].join("-").len();
    let shape = format!("{}/{}#{}", found.service, &name[..start], &name[start + length..]);
    Some((shape, version))
}

/// `compareVersions(left, right)`.
fn compare_versions(left: &[u32], right: &[u32]) -> i64 {
    for index in 0..left.len().max(right.len()) {
        let difference = i64::from(left.get(index).copied().unwrap_or(0)) - i64::from(right.get(index).copied().unwrap_or(0));
        if difference != 0 {
            return difference;
        }
    }
    0
}

/// `Date.parse(text)` for the date forms of the catalog (the date-time format of ECMAScript); `None` is `NaN`.
pub fn date_parse(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (date, time) = match text.find(['T', 't', ' ']) {
        Some(split) => (&text[..split], Some(&text[split + 1..])),
        None => (text, None),
    };
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() > 3 || parts[0].len() != 4 || parts.iter().skip(1).any(|part| part.len() != 2) {
        return None;
    }
    if parts.iter().any(|part| !part.bytes().all(|byte| byte.is_ascii_digit())) {
        return None;
    }
    let year: i16 = parts[0].parse().ok()?;
    let month: i8 = parts.get(1).map_or(Some(1), |part| part.parse().ok())?;
    let day: i8 = parts.get(2).map_or(Some(1), |part| part.parse().ok())?;
    let date = jiff::civil::Date::new(year, month, day).ok()?;
    let Some(time) = time else {
        return Some(date.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_millisecond() as f64);
    };
    let (clock, zone) = match time.find(['Z', 'z', '+', '-']) {
        Some(split) => (&time[..split], Some(&time[split..])),
        None => (time, None),
    };
    let clock: jiff::civil::Time = clock.parse().ok()?;
    let local = date.to_datetime(clock);
    let zoned = match zone {
        None => local.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?,
        Some(zone) if zone.eq_ignore_ascii_case("z") => local.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?,
        Some(zone) => {
            // `+HH:mm` or `-HH:mm`.
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (hours, minutes) = zone[1..].split_once(':')?;
            if hours.len() != 2 || minutes.len() != 2 {
                return None;
            }
            let (hours, minutes): (u8, u8) = (hours.parse().ok()?, minutes.parse().ok()?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let seconds = sign * (i32::from(hours) * 3600 + i32::from(minutes) * 60);
            local.to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(seconds).ok()?)).ok()?
        }
    };
    Some(zoned.timestamp().as_millisecond() as f64)
}

/// `new Date(ms).toISOString().slice(0, 10)`.
fn iso_day(milliseconds: f64) -> Option<String> {
    let timestamp = jiff::Timestamp::from_millisecond(milliseconds as i64).ok()?;
    Some(timestamp.to_zoned_datetime(jiff::tz::TimeZone::UTC).date().to_string())
}

/// `withNewerVersions(matches)`: a model that the catalog does not know but whose version is newer than every known
/// model of the same name shape gets the release of the newest one (a day after its family's newest release when it is
/// the newest of its shape).
fn with_newer_versions(matches: Vec<ModelMatch>) -> Vec<ModelMatch> {
    let named: Vec<Option<(String, Vec<u32>)>> = matches.iter().map(|entry| versioned_name(&entry.found)).collect();
    let mut shapes: HashMap<String, Vec<Sibling>> = HashMap::new();
    let mut families: HashMap<String, Vec<Release>> = HashMap::new();
    for (entry, name) in matches.iter().zip(&named) {
        if let Some(release) = entry.found.release.as_ref().filter(|release| !release.family.is_empty()) {
            families.entry(format!("{}/{}", entry.found.service, release.family)).or_default().push(release.clone());
        }
        if let Some((shape, version)) = name {
            shapes.entry(shape.clone()).or_default().push((version.clone(), entry.found.release.clone()));
        }
    }
    matches
        .into_iter()
        .zip(named)
        .map(|(entry, name)| {
            let Some((shape, version)) = name else { return entry };
            if entry.found.release.is_some() {
                return entry;
            }
            let siblings = shapes.get(&shape).map_or(&[][..], Vec::as_slice);
            let mut previous: Option<(&[u32], &Release)> = None;
            for (sibling, release) in siblings {
                let Some(release) = release else { continue };
                if compare_versions(&version, sibling) <= 0 {
                    return entry;
                }
                if previous.is_none_or(|(known, _)| compare_versions(sibling, known) > 0) {
                    previous = Some((sibling, release));
                }
            }
            let Some((_, previous)) = previous else { return entry };
            let family: Vec<Release> = if previous.family.is_empty() {
                vec![previous.clone()]
            } else {
                families
                    .get(&format!("{}/{}", entry.found.service, previous.family))
                    .cloned()
                    .unwrap_or_else(|| vec![previous.clone()])
            };
            let newest = siblings.iter().all(|(sibling, release)| release.is_some() || compare_versions(&version, sibling) >= 0);
            let latest = family.iter().skip(1).fold(&family[0], |left, right| if js_less(&left.date, &right.date) { right } else { left });
            let Some(latest) = date_parse(&latest.date) else { return entry };
            let date = if newest {
                match iso_day(latest + DAY_MS) {
                    Some(date) => date,
                    None => return entry,
                }
            } else {
                previous.date.clone()
            };
            let release = Release {
                family: previous.family.clone(),
                agent_ready: family.iter().any(|member| member.agent_ready),
                date,
            };
            ModelMatch { id: entry.id, found: CatalogMatch { release: Some(release), ..entry.found } }
        })
        .collect()
}

fn family_key(found: &CatalogMatch, release: &Release) -> String {
    format!("{}/{}", found.service, release.family)
}

/// `newestOfEachFamily(matches)`.
fn newest_of_each_family(matches: &[ModelMatch]) -> Vec<String> {
    let mut newest: HashMap<String, String> = HashMap::new();
    for entry in matches {
        let Some(release) = entry.found.release.as_ref().filter(|release| !release.family.is_empty()) else { continue };
        let family = family_key(&entry.found, release);
        match newest.get(&family) {
            Some(date) if !js_less(date, &release.date) => {}
            _ => {
                newest.insert(family, release.date.clone());
            }
        }
    }
    matches
        .iter()
        .filter(|entry| match entry.found.release.as_ref().filter(|release| !release.family.is_empty()) {
            None => true,
            Some(release) => newest.get(&family_key(&entry.found, release)) == Some(&release.date),
        })
        .map(|entry| entry.id.clone())
        .collect()
}

/// `defaultShownModelIds(models, lookup)`.
fn default_shown_model_ids(ids: &[String], lookup: &Releases) -> Vec<String> {
    let matches = with_newer_versions(
        ids.iter().map(|id| ModelMatch { id: id.clone(), found: match_catalog(id, lookup) }).collect(),
    );
    if ids.len() <= SHORT_LIST {
        return newest_of_each_family(&matches);
    }
    let catalogued: HashSet<&str> =
        matches.iter().filter(|entry| entry.found.release.is_some()).map(|entry| entry.found.service.as_str()).collect();
    // `Map`s in insertion order.
    let mut services: Vec<(String, Families)> = Vec::new();
    for entry in &matches {
        let Some(release) = entry.found.release.as_ref().filter(|release| release.agent_ready) else { continue };
        let position = match services.iter().position(|(service, _)| *service == entry.found.service) {
            Some(position) => position,
            None => {
                services.push((entry.found.service.clone(), Vec::new()));
                services.len() - 1
            }
        };
        let families = &mut services[position].1;
        let family = if release.family.is_empty() { entry.found.base.clone() } else { release.family.clone() };
        let chosen = (entry.found.base.clone(), release.date.clone());
        match families.iter_mut().find(|(name, _)| *name == family) {
            Some((_, current)) => {
                if js_less(&current.1, &release.date) {
                    *current = chosen;
                }
            }
            None => families.push((family, chosen)),
        }
    }
    let per_service = NEWEST_FAMILIES_PER_SERVICE.max(NEWEST_FAMILIES / services.len().max(1));
    let mut chosen: HashSet<String> = HashSet::new();
    for (_, families) in &services {
        let mut newest: Vec<&(String, String)> = families.iter().map(|(_, entry)| entry).collect();
        newest.sort_by(|left, right| right.1.cmp(&left.1));
        let cutoff = newest.first().and_then(|entry| date_parse(&entry.1)).map(|date| date - FAMILY_AGE_LIMIT_MS);
        for (base, date) in newest.into_iter().take(per_service) {
            let old = matches!((date_parse(date), cutoff), (Some(date), Some(cutoff)) if date < cutoff);
            if !old {
                chosen.insert(base.clone());
            }
        }
    }
    matches
        .iter()
        .filter(|entry| match entry.found.release {
            Some(_) => chosen.contains(&entry.found.base),
            None => !catalogued.contains(entry.found.service.as_str()),
        })
        .map(|entry| entry.id.clone())
        .collect()
}

/// `isAgentModel`.
fn is_agent_model(value: &str) -> bool {
    let length = value.encode_utf16().count();
    (1..=160).contains(&length)
        && value.starts_with(|first: char| first.is_ascii_alphanumeric())
        && value.chars().all(|letter| letter.is_ascii_alphanumeric() || "._:/[],=-".contains(letter))
}

/// `composedCustomModelId(providerId, modelId)`.
fn composed_custom_model_id(provider_id: &str, model_id: &str) -> String {
    let plain = format!("{provider_id}/{model_id}");
    let escapable = |letter: char| letter.is_ascii_alphanumeric() || "._:/[],!#$%&()*+;<>?@^{|}~=-".contains(letter);
    if is_agent_model(&plain) || !model_id.chars().all(escapable) {
        return plain;
    }
    let escaped: String = model_id
        .chars()
        .map(|letter| if "!#$%&()*+;<>?@^{|}~=".contains(letter) { format!("={:X}", letter as u32) } else { letter.to_string() })
        .collect();
    format!("{provider_id}/{escaped}")
}

/// `encodedModelId(prefix, value)`.
fn encoded_model_id(prefix: &str, value: &str) -> String {
    let plain = format!("{prefix}{value}");
    if is_agent_model(&plain) && !value.starts_with("b64:") {
        return plain;
    }
    format!("{prefix}b64:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.as_bytes()))
}

/// `savedCustomModelId(endpointId, harness, modelId)`.
fn saved_custom_model_id(endpoint_id: &str, harness: Option<&str>, model_id: &str) -> String {
    if harness.unwrap_or(DEFAULT_CUSTOM_PROVIDER_HARNESS) == "pi" {
        encoded_model_id(&format!("{endpoint_id}/"), model_id)
    } else {
        composed_custom_model_id(endpoint_id, model_id)
    }
}

type ModelKey = (String, String);

/// `savedEndpointModels(endpoints)`: the models of the saved custom providers (`CustomProviderSummary`).
fn saved_endpoint_models(endpoints: &[Value]) -> HashSet<ModelKey> {
    let mut keys = HashSet::new();
    for endpoint in endpoints {
        let Some(id) = endpoint.get("id").and_then(Value::as_str) else { continue };
        let harness = endpoint.get("harness").and_then(Value::as_str);
        for model in endpoint.get("models").and_then(Value::as_array).into_iter().flatten() {
            let Some(model) = model.get("id").and_then(Value::as_str) else { continue };
            keys.insert((harness.unwrap_or(DEFAULT_CUSTOM_PROVIDER_HARNESS).to_owned(), saved_custom_model_id(id, harness, model)));
        }
    }
    keys
}

fn choice_key(choice: &Value) -> Option<ModelKey> {
    if choice.is_null() || choice == &Value::Bool(false) {
        return None;
    }
    let text = |field: &str| match choice.get(field) {
        Some(Value::String(text)) => text.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => "undefined".to_owned(),
    };
    Some((text("provider"), text("model")))
}

/// `modelsInUse(agents)`: the model of each agent, its usage limit return, its pending runtime and its backup models.
fn models_in_use(agents: &[Value]) -> HashSet<ModelKey> {
    let mut keys = HashSet::new();
    for agent in agents {
        keys.extend(choice_key(agent));
        for field in ["usageLimitReturn", "pendingRuntime"] {
            keys.extend(agent.get(field).and_then(choice_key));
        }
        let backups = agent.get("backupModels").and_then(|backups| backups.get("order")).and_then(Value::as_array);
        keys.extend(backups.into_iter().flatten().filter_map(choice_key));
    }
    keys
}

/// `ProviderPicker`.
struct ProviderPicker {
    by_default: HashSet<String>,
    hidden: Vec<String>,
    released: HashMap<String, String>,
}

fn with_listing(model: &Value, listing: Option<&str>) -> Value {
    let mut model = model.as_object().cloned().unwrap_or_else(Map::new);
    match listing {
        Some(listing) => {
            model.insert("listing".into(), Value::from(listing));
        }
        None => {
            model.shift_remove("listing");
        }
    }
    Value::Object(model)
}

/// What the picker needs besides the models: the agents (`listAgents()`), the saved custom providers
/// (`customEndpoints()`) and the time.
pub struct PickerInputs<'a> {
    pub agents: &'a [Value],
    pub custom_endpoints: &'a [Value],
    pub now_ms: f64,
}

/// The time now in milliseconds (`Clock.currentTimeMillis`).
pub fn now_ms() -> f64 {
    jiff::Timestamp::now().as_millisecond() as f64
}

impl ModelVisibility {
    fn provider_picker(&self, provider: &str, ids: &[String], lookup: &Releases, saved: &HashSet<ModelKey>) -> ProviderPicker {
        let mut by_default: HashSet<String> = default_shown_model_ids(ids, lookup).into_iter().collect();
        let recommended: &[&str] = if provider == "opencode" { &OPENCODE_RECOMMENDED_FREE_MODELS } else { &[] };
        for id in ids {
            if recommended.contains(&id.to_lowercase().as_str()) || saved.contains(&(provider.to_owned(), id.clone())) {
                by_default.insert(id.clone());
            }
        }
        let released = ids
            .iter()
            .filter_map(|id| match_catalog(id, lookup).release.map(|release| (id.clone(), release.date)))
            .collect();
        // A file that cannot be read is no hidden models here, as `#hidden` of a failed `load()`.
        let hidden = self.hidden_in(provider).ok().flatten().unwrap_or_default();
        ProviderPicker { by_default, hidden, released }
    }

    /// `picker(models)` (blocking): the models of the pickers, without the hidden ones that no agent uses, with their
    /// `listing`.
    pub fn picker(&self, models: &[Value], catalog: &ReleaseCatalog, inputs: &PickerInputs<'_>) -> Vec<Value> {
        let field = |model: &Value, name: &str| model.get(name).and_then(Value::as_str).unwrap_or("undefined").to_owned();
        let mut providers: Vec<(String, Vec<String>)> = Vec::new();
        for model in models {
            let (provider, id) = (field(model, "provider"), field(model, "id"));
            match providers.iter_mut().find(|(known, _)| *known == provider) {
                Some((_, ids)) => ids.push(id),
                None => providers.push((provider, vec![id])),
            }
        }
        let lookup = catalog.lookup();
        let saved = saved_endpoint_models(inputs.custom_endpoints);
        let pickers: HashMap<String, ProviderPicker> = providers
            .iter()
            .map(|(provider, ids)| (provider.clone(), self.provider_picker(provider, ids, &lookup, &saved)))
            .collect();
        let in_use = models_in_use(inputs.agents);
        models
            .iter()
            .flat_map(|model| {
                let (provider, id) = (field(model, "provider"), field(model, "id"));
                let Some(picker) = pickers.get(&provider) else { return vec![model.clone()] };
                let used = in_use.contains(&(provider.clone(), id.clone()));
                if picker.hidden.contains(&id) {
                    return if used { vec![with_listing(model, Some("kept"))] } else { Vec::new() };
                }
                if model.get("listing") == Some(&Value::from("older")) || !picker.by_default.contains(&id) {
                    return vec![with_listing(model, if used { None } else { Some("older") })];
                }
                let released = picker.released.get(&id).and_then(|date| date_parse(date));
                match released {
                    Some(released) if inputs.now_ms - released < NEW_MODEL_MS => vec![with_listing(model, Some("new"))],
                    _ => vec![model.clone()],
                }
            })
            .collect()
    }

    /// `listings()`: `{ provider, id, listing }` of the models that the picker lists as new or older.
    pub fn listings(&self, models: &[Value], catalog: &ReleaseCatalog, inputs: &PickerInputs<'_>) -> Vec<Value> {
        self.picker(models, catalog, inputs)
            .into_iter()
            .filter_map(|model| {
                let listing = model.get("listing").filter(|listing| !listing.is_null() && *listing != "kept")?.clone();
                Some(serde_json::json!({ "provider": model.get("provider"), "id": model.get("id"), "listing": listing }))
            })
            .collect()
    }

    /// `kept()`: `{ provider, id }` of the hidden models that agents still use.
    pub fn kept(&self, models: &[Value], catalog: &ReleaseCatalog, inputs: &PickerInputs<'_>) -> Vec<Value> {
        self.picker(models, catalog, inputs)
            .into_iter()
            .filter(|model| model.get("listing") == Some(&Value::from("kept")))
            .map(|model| serde_json::json!({ "provider": model.get("provider"), "id": model.get("id") }))
            .collect()
    }
}

impl HostAdmin {
    /// The agents and the saved custom providers, then `run` on a blocking thread with the catalog.
    async fn with_picker<T: Default + Send + 'static>(
        &self,
        run: impl FnOnce(&ModelVisibility, &ReleaseCatalog, &PickerInputs<'_>) -> T + Send + 'static,
    ) -> T {
        let agents = self.services().agents().list_agents().await.unwrap_or_default();
        let endpoints = self.custom_endpoints();
        let (models, catalog) = (Arc::clone(self.models()), Arc::clone(self.release_catalog()));
        blocking(move || {
            let custom_endpoints = endpoints.list();
            let inputs = PickerInputs { agents: &agents, custom_endpoints: &custom_endpoints, now_ms: now_ms() };
            Ok(run(&models, &catalog, &inputs))
        })
        .await
        .unwrap_or_default()
    }

    /// `modelVisibility.picker(models)` with the agents of the agent service and the saved custom providers.
    pub async fn model_picker(&self, models: Vec<Value>) -> Vec<Value> {
        let fallback = models.clone();
        let picked = self.with_picker(move |visibility, catalog, inputs| Some(visibility.picker(&models, catalog, inputs))).await;
        picked.unwrap_or(fallback)
    }

    /// `modelVisibility.listings()` (team API `model-visibility` route): over `service.listModels()`.
    pub async fn model_listings(&self) -> Vec<Value> {
        let models = self.services().agents().list_models().await.unwrap_or_default();
        self.with_picker(move |visibility, catalog, inputs| visibility.listings(&models, catalog, inputs)).await
    }

    /// `modelVisibility.kept()` (team API `model-visibility` route): over `service.listModels()`.
    pub async fn kept_models(&self) -> Vec<Value> {
        let models = self.services().agents().list_models().await.unwrap_or_default();
        self.with_picker(move |visibility, catalog, inputs| visibility.kept(&models, catalog, inputs)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog(value: &Value) -> Releases {
        parse_releases(value)
    }

    #[test]
    fn names_versions_and_dates() {
        assert_eq!(model_name("anthropic/Claude.Opus-4.5"), "claude-opus-4-5");
        assert_eq!(without_dates("claude-sonnet-4-20250514"), "claude-sonnet-4");
        assert_eq!(without_dates("20250514-x-20250514-12345678"), "20250514-x");
        let found = CatalogMatch { service: "anthropic".into(), base: "anthropic/claude-opus-4-1-20250805".into(), release: None };
        assert_eq!(versioned_name(&found), Some(("anthropic/claude-opus-#".into(), vec![4, 1])));
        let found = CatalogMatch { service: "openai".into(), base: "openai/gpt-5.1-codex".into(), release: None };
        assert_eq!(versioned_name(&found), Some(("openai/gpt-#-codex".into(), vec![5, 1])));
        let found = CatalogMatch { service: "".into(), base: "o1234".into(), release: None };
        assert_eq!(versioned_name(&found), None);
        assert_eq!(compare_versions(&[4, 1], &[4]), 1);
        assert_eq!(compare_versions(&[4], &[4, 0]), 0);
        assert_eq!(date_parse("2025-05-22"), Some(1_747_872_000_000.0));
        assert_eq!(date_parse("2024-10"), Some(1_727_740_800_000.0));
        assert_eq!(date_parse("2025-05-22T10:00:00Z"), Some(1_747_908_000_000.0));
        assert_eq!(date_parse("2025-05-22T10:00:00+02:00"), Some(1_747_900_800_000.0));
        assert_eq!(date_parse("soon"), None);
        assert_eq!(date_parse("2025-02-30"), None);
        assert_eq!(iso_day(1_747_872_000_000.0 + DAY_MS).as_deref(), Some("2025-05-23"));
    }

    #[test]
    fn custom_model_ids() {
        assert_eq!(saved_custom_model_id("my-llm", None, "qwen3:8b"), "my-llm/qwen3:8b");
        assert_eq!(saved_custom_model_id("my-llm", Some("opencode"), "a@b"), "my-llm/a=40b");
        assert_eq!(saved_custom_model_id("my-llm", Some("opencode"), "a b"), "my-llm/a b");
        assert_eq!(saved_custom_model_id("my-llm", Some("pi"), "qwen"), "my-llm/qwen");
        assert_eq!(saved_custom_model_id("my-llm", Some("pi"), "a b"), "my-llm/b64:YSBi");
        assert_eq!(saved_custom_model_id("my-llm", Some("pi"), "b64:x"), "my-llm/b64:YjY0Ong");
    }

    #[test]
    fn catalog_entries_and_limits() {
        let releases = catalog(&json!({
            "anthropic": { "models": {
                "claude-opus-4-1": { "release_date": "2025-08-05", "family": "claude-opus", "limit": { "context": 200000, "output": 32000 } },
                "claude-old": { "release_date": "2024-01-01", "status": "deprecated" },
                "image-1": { "release_date": "2025-01-01", "modalities": { "output": ["image"] } },
            } },
            "bedrock": { "models": { "claude-opus-4.1": { "release_date": "2025-08-01", "limit": { "context": 200000, "output": 300000 } } } },
            "broken": 5,
        }));
        assert!(releases.knows_service("anthropic") && releases.knows_service("bedrock") && !releases.knows_service("broken"));
        assert!(!releases.release("anthropic/claude-old").unwrap().agent_ready);
        assert!(!releases.release("anthropic/image-1").unwrap().agent_ready);
        let merged = releases.release_by_name("claude-opus-4-1").unwrap();
        assert_eq!((merged.date.as_str(), merged.family.as_str(), merged.agent_ready), ("2025-08-01", "claude-opus", true));
        assert_eq!(releases.limits("x/anthropic/claude-opus-4-1"), Some(Limits { context_window: 200000.0, max_output: Some(32000.0) }));
        assert_eq!(releases.limits("claude-opus-4.1"), Some(Limits { context_window: 200000.0, max_output: Some(32000.0) }));
    }

    #[test]
    fn matching_models_to_the_catalog() {
        let releases = catalog(&json!({
            "openai": { "models": { "gpt-5": { "release_date": "2025-08-07", "family": "gpt" } } },
        }));
        let found = match_catalog("openai/gpt-5/high", &releases);
        assert_eq!((found.service.as_str(), found.base.as_str()), ("openai", "openai/gpt-5"));
        assert_eq!(found.release.unwrap().date, "2025-08-07");
        let found = match_catalog("openai:gpt-5,fast", &releases);
        assert_eq!(found.base, "openai/gpt-5");
        let found = match_catalog("gpt-5", &releases);
        assert_eq!((found.service.as_str(), found.release.unwrap().date.as_str()), ("", "2025-08-07"));
        let found = match_catalog("other/gpt-5", &releases);
        assert_eq!((found.base.as_str(), found.release.is_some()), ("other/gpt-5", true));
    }

    #[test]
    fn newer_versions_get_the_release_of_the_newest_known_one() {
        let releases = catalog(&json!({
            "anthropic": { "models": {
                "claude-opus-4-1": { "release_date": "2025-08-05", "family": "claude-opus" },
                "claude-opus-4": { "release_date": "2025-05-22", "family": "claude-opus" },
            } },
        }));
        let ids: Vec<String> =
            ["anthropic/claude-opus-4", "anthropic/claude-opus-4-1", "anthropic/claude-opus-4-5"].map(String::from).to_vec();
        let matches = with_newer_versions(ids.iter().map(|id| ModelMatch { id: id.clone(), found: match_catalog(id, &releases) }).collect());
        let newer = matches[2].found.release.as_ref().unwrap();
        assert_eq!((newer.date.as_str(), newer.family.as_str(), newer.agent_ready), ("2025-08-06", "claude-opus", true));
        assert_eq!(default_shown_model_ids(&ids, &releases), vec!["anthropic/claude-opus-4-5".to_owned()]);
    }

    #[test]
    fn models_in_use_and_saved_endpoints() {
        let agents = [json!({
            "provider": "claude", "model": "opus",
            "usageLimitReturn": { "provider": "codex", "model": "gpt-5" },
            "pendingRuntime": null,
            "backupModels": { "order": [{ "provider": "opencode", "model": "x" }] },
        })];
        let keys = models_in_use(&agents);
        assert_eq!(keys.len(), 3);
        assert!(keys.contains(&("codex".to_owned(), "gpt-5".to_owned())));
        let saved = saved_endpoint_models(&[json!({ "id": "mine", "harness": "pi", "models": [{ "id": "q" }] })]);
        assert!(saved.contains(&("pi".to_owned(), "mine/q".to_owned())));
    }
}
