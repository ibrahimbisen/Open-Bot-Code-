//! Custom agent templates: port of the pure checks in `ipc-agent-templates.ts` and
//! `agent-marketplace-service.ts` (`imageMimeType`).
//! Not ported: routine schedule validation (`isReleasedRoutineSchedule`); a routine is only checked for
//! name and instruction. `assertNoSecrets` needs the secret detector of `@codebot/logging` (not ported).
use crate::js_len;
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

/// `imageMimeType(bytes)`.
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

fn is_template_routine(routine: &Value) -> bool {
    let (Some(name), Some(instruction)) = (str_field(routine, "name"), str_field(routine, "instruction")) else { return false };
    !crate::skills::js_trim(name).is_empty()
        && js_len(name) <= ROUTINE_NAME_MAX
        && !crate::skills::js_trim(instruction).is_empty()
        && js_len(instruction) <= ROUTINE_INSTRUCTION_MAX
        && routine.get("active").is_some_and(Value::is_boolean)
}

/// `agentTemplateSnapshotProblem(value)`. The snapshot is JSON in the wire shape.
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
    let hue_ok = hue.is_none_or(|h| h.is_null() || h.as_i64().is_some_and(|n| AVATAR_HUES.contains(&n) && h.is_i64()));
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
    if snapshot.to_string().len() > TEMPLATE_SNAPSHOT_BYTES {
        return Some(SnapshotProblem::TooLarge);
    }
    None
}
