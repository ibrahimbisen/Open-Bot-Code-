use crate::{CatalogError, js_len};
use codebot_workflows::schedule::Schedule;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::sync::LazyLock;

pub const AGENT_NAME_MAX: usize = 80;
pub const AGENT_TITLE_MAX: usize = 120;
pub const AGENT_DESCRIPTION_MAX: usize = 2_000;
pub const AGENT_ROUTINES_MAX: usize = 64;
pub const ROUTINE_NAME_MAX: usize = 80;
pub const ROUTINE_INSTRUCTION_MAX: usize = 100_000;
pub const TEMPLATE_SKILLS_MAX: usize = 32;
pub const TEMPLATE_EMBEDDED_SKILLS_MAX: usize = 10;
pub const TEMPLATE_SKILL_MARKDOWN_MAX: usize = 65_536;
pub const TEMPLATE_SKILL_NAME_MAX: usize = 80;
pub const TEMPLATE_SNAPSHOT_BYTES: usize = 1_000_000;
const AVATAR_HUES: [i64; 10] = [0, 30, 55, 100, 150, 185, 215, 245, 280, 320];

static SKILL_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("regex"));
static AVATAR_SEED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9:-]{1,128}$").expect("regex"));

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SnapshotProblem {
    Name,
    Title,
    NoInstructions,
    Instructions,
    Avatar,
    Skills,
    LocalSkills,
    Skill { name: String },
    Routines,
    Routine { name: String },
    TooLarge,
}

pub fn image_mime_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn is_template_skill(skill: &Value) -> bool {
    if !skill.is_object() {
        return false;
    }
    match str_field(skill, "kind") {
        Some("marketplace") => {
            ["skillId", "versionId", "slug", "name"].iter().all(|k| str_field(skill, k).is_some()) && skill.get("version").is_some_and(|v| v.is_number())
        }
        Some("embedded") => {
            let (Some(slug), Some(name), Some(markdown)) = (str_field(skill, "slug"), str_field(skill, "name"), str_field(skill, "markdown")) else { return false };
            SKILL_SLUG.is_match(slug)
                && !crate::skills::js_trim(name).is_empty()
                && js_len(name) <= TEMPLATE_SKILL_NAME_MAX
                && !crate::skills::js_trim(markdown).is_empty()
                && js_len(markdown) <= TEMPLATE_SKILL_MARKDOWN_MAX
        }
        _ => false,
    }
}

pub fn is_released_routine_schedule(value: &Value) -> bool {
    Schedule::from_value(value).is_some_and(|schedule| !matches!(schedule, Schedule::Once { .. }))
}

fn is_template_routine(routine: &Value) -> bool {
    let (Some(name), Some(instruction)) = (str_field(routine, "name"), str_field(routine, "instruction")) else { return false };
    routine.is_object()
        && !crate::skills::js_trim(name).is_empty()
        && js_len(name) <= ROUTINE_NAME_MAX
        && !crate::skills::js_trim(instruction).is_empty()
        && js_len(instruction) <= ROUTINE_INSTRUCTION_MAX
        && routine.get("active").is_some_and(Value::is_boolean)
        && is_released_routine_schedule(routine.get("schedule").unwrap_or(&Value::Null))
}

pub fn snapshot_problem(snapshot: &Value) -> Option<SnapshotProblem> {
    let name = str_field(snapshot, "name").unwrap_or_default();
    let title = str_field(snapshot, "title").unwrap_or_default();
    let description = str_field(snapshot, "description").unwrap_or_default();
    if crate::skills::js_trim(name).is_empty() || js_len(name) > AGENT_NAME_MAX {
        return Some(SnapshotProblem::Name);
    }
    if js_len(title) > AGENT_TITLE_MAX {
        return Some(SnapshotProblem::Title);
    }
    if crate::skills::js_trim(description).is_empty() {
        return Some(SnapshotProblem::NoInstructions);
    }
    if js_len(description) > AGENT_DESCRIPTION_MAX {
        return Some(SnapshotProblem::Instructions);
    }
    let seed_ok = str_field(snapshot, "avatarSeed").is_some_and(|s| AVATAR_SEED.is_match(s));
    let hue = snapshot.get("avatarHue");
    let hue_ok = hue.is_some_and(|h| h.is_null() || is_avatar_hue(h));
    if !seed_ok || !hue_ok {
        return Some(SnapshotProblem::Avatar);
    }
    let empty = Vec::new();
    let skills = snapshot.get("skills").and_then(Value::as_array).unwrap_or(&empty);
    if skills.len() > TEMPLATE_SKILLS_MAX {
        return Some(SnapshotProblem::Skills);
    }
    if skills.iter().filter(|s| str_field(s, "kind") == Some("embedded")).count() > TEMPLATE_EMBEDDED_SKILLS_MAX {
        return Some(SnapshotProblem::LocalSkills);
    }
    if let Some(skill) = skills.iter().find(|s| !is_template_skill(s)) {
        return Some(SnapshotProblem::Skill { name: str_field(skill, "name").unwrap_or_default().to_owned() });
    }
    let routines = snapshot.get("routines").and_then(Value::as_array).unwrap_or(&empty);
    if routines.len() > AGENT_ROUTINES_MAX {
        return Some(SnapshotProblem::Routines);
    }
    if let Some(routine) = routines.iter().find(|r| !is_template_routine(r)) {
        return Some(SnapshotProblem::Routine { name: str_field(routine, "name").unwrap_or_default().to_owned() });
    }
    if snapshot_bytes(snapshot) > TEMPLATE_SNAPSHOT_BYTES {
        return Some(SnapshotProblem::TooLarge);
    }
    None
}

fn is_avatar_hue(value: &Value) -> bool {
    value.is_i64() && value.as_i64().is_some_and(|n| AVATAR_HUES.contains(&n))
}

fn snapshot_bytes(snapshot: &Value) -> usize {
    serde_json::to_string(snapshot).map_or(usize::MAX, |text| text.len())
}

pub fn is_template_snapshot(value: &Value) -> bool {
    let text = |key| str_field(value, key);
    let (Some(name), Some(title), Some(description)) = (text("name"), text("title"), text("description")) else { return false };
    let (Some(skills), Some(routines)) = (value.get("skills").and_then(Value::as_array), value.get("routines").and_then(Value::as_array)) else {
        return false;
    };
    let hue = value.get("avatarHue");
    value.is_object()
        && !crate::skills::js_trim(name).is_empty()
        && js_len(name) <= AGENT_NAME_MAX
        && js_len(title) <= AGENT_TITLE_MAX
        && !crate::skills::js_trim(description).is_empty()
        && js_len(description) <= AGENT_DESCRIPTION_MAX
        && text("avatarSeed").is_some_and(|seed| AVATAR_SEED.is_match(seed))
        && hue.is_some_and(|h| h.is_null() || is_avatar_hue(h))
        && skills.len() <= TEMPLATE_SKILLS_MAX
        && skills.iter().all(is_template_skill)
        && skills.iter().filter(|s| str_field(s, "kind") == Some("embedded")).count() <= TEMPLATE_EMBEDDED_SKILLS_MAX
        && routines.len() <= AGENT_ROUTINES_MAX
        && routines.iter().all(is_template_routine)
        && snapshot_bytes(value) <= TEMPLATE_SNAPSHOT_BYTES
}

fn count_text(count: usize) -> String {
    count.to_string()
}

pub fn snapshot_problem_text(problem: &SnapshotProblem) -> String {
    match problem {
        SnapshotProblem::Name => format!("Give this agent a name of 1 to {} characters.", count_text(AGENT_NAME_MAX)),
        SnapshotProblem::Title => format!("The role is longer than {} characters. Shorten it.", count_text(AGENT_TITLE_MAX)),
        SnapshotProblem::NoInstructions => "Add instructions to this agent before publishing it.".to_owned(),
        SnapshotProblem::Instructions => format!("The instructions are longer than {} characters. Shorten them.", count_text(AGENT_DESCRIPTION_MAX)),
        SnapshotProblem::Avatar => "The avatar of this agent is not valid. Choose it again in the agent settings.".to_owned(),
        SnapshotProblem::Skills => format!("An agent can publish up to {} skills. Remove some of them.", count_text(TEMPLATE_SKILLS_MAX)),
        SnapshotProblem::LocalSkills => format!("An agent can publish up to {} local skills. Remove some of them.", count_text(TEMPLATE_EMBEDDED_SKILLS_MAX)),
        SnapshotProblem::Skill { name } => format!("The skill \"{name}\" cannot be published. Check its name and its SKILL.md."),
        SnapshotProblem::Routines => format!("An agent can publish up to {} routines. Remove some of them.", count_text(AGENT_ROUTINES_MAX)),
        SnapshotProblem::Routine { name } => format!(
            "The routine \"{}\" needs a name of up to {} characters and an instruction.",
            if name.is_empty() { "without a name" } else { name },
            count_text(ROUTINE_NAME_MAX)
        ),
        SnapshotProblem::TooLarge => "This agent is too large to publish. Shorten its instructions, skills or routines.".to_owned(),
    }
}

pub fn publish_refusal(snapshot: &Value) -> Option<String> {
    if let Some(problem) = snapshot_problem(snapshot) {
        return Some(snapshot_problem_text(&problem));
    }
    (!is_template_snapshot(snapshot)).then(|| "This agent cannot be published.".to_owned())
}

pub fn secret_fields(snapshot: &Value) -> Vec<(String, String)> {
    let text = |value: &Value, key| str_field(value, key).unwrap_or_default().to_owned();
    let mut fields = vec![
        ("Remove the secret or email address from the name before publishing.".to_owned(), text(snapshot, "name")),
        ("Remove the secret or email address from the title before publishing.".to_owned(), text(snapshot, "title")),
        ("Remove the secret or email address from the instructions before publishing.".to_owned(), text(snapshot, "description")),
    ];
    let empty = Vec::new();
    for routine in snapshot.get("routines").and_then(Value::as_array).unwrap_or(&empty) {
        let message = format!("Remove the secret or email address from the routine \"{}\" before publishing.", text(routine, "name"));
        fields.push((message.clone(), text(routine, "name")));
        fields.push((message, text(routine, "instruction")));
    }
    for skill in snapshot.get("skills").and_then(Value::as_array).unwrap_or(&empty) {
        if str_field(skill, "kind") == Some("embedded") {
            fields.push((format!("Remove the secret or email address from the skill \"{}\" before publishing.", text(skill, "name")), text(skill, "markdown")));
        }
    }
    fields
}

pub fn assert_no_secrets(snapshot: &Value, contains_secret: impl Fn(&str) -> bool) -> Result<(), CatalogError> {
    match secret_fields(snapshot).into_iter().find(|(_, text)| contains_secret(text)) {
        Some((message, _)) => Err(CatalogError::failed(message)),
        None => Ok(()),
    }
}

const ICU_ONLY_ZONES: [&str; 40] = [
    "ACT", "AET", "AGT", "ART", "AST", "BET", "BST", "CAT", "CNT", "CST", "CTT", "EAT", "ECT", "IET", "IST", "JST", "MIT", "NET", "NST", "PLT", "PNT", "PRT", "PST", "SST", "VST",
    "SystemV/AST4", "SystemV/AST4ADT", "SystemV/CST6", "SystemV/CST6CDT", "SystemV/EST5", "SystemV/EST5EDT", "SystemV/HST10", "SystemV/MST7", "SystemV/MST7MDT", "SystemV/PST8",
    "SystemV/PST8PDT", "SystemV/YST9", "SystemV/YST9YDT", "US/Pacific-New", "Canada/East-Saskatchewan",
];

fn is_offset_zone(value: &str) -> bool {
    let Some(rest) = value.strip_prefix(['+', '-', '\u{2212}']) else { return false };
    if !rest.is_ascii() {
        return false;
    }
    let (hours, minutes) = match rest.len() {
        2 => (rest, "00"),
        4 => rest.split_at(2),
        5 if rest.as_bytes()[2] == b':' => (&rest[..2], &rest[3..]),
        _ => return false,
    };
    let number = |text: &str| if text.bytes().all(|b| b.is_ascii_digit()) { text.parse::<u8>().ok() } else { None };
    matches!((number(hours), number(minutes)), (Some(h), Some(m)) if h < 24 && m < 60)
}

pub fn valid_timezone(timezone: &str) -> bool {
    is_offset_zone(timezone) || chrono_tz::Tz::from_str_insensitive(timezone).is_ok() || ICU_ONLY_ZONES.iter().any(|zone| zone.eq_ignore_ascii_case(timezone))
}
