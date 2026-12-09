//! The local skill tools of `agent/skill-tools.ts`: `create_skill`, `revise_skill`, `list_local_skills`,
//! `read_local_skill`, `install_local_skill`, `set_skill_enabled`, `uninstall_skill`.
//!
//! These tools never let an error escape: every failure becomes an answer with the redacted message (the
//! `reportFailure` of the router).

use super::router::{Ctx, Handler, redacted_failure};
use super::zod::{Pattern, S};
use super::{HandlerResult, ToolCall, ToolError, tool_result};
use serde_json::{Map, Value, json};

pub const SKILL_TOOLS: [&str; 7] = [
    "create_skill",
    "revise_skill",
    "list_local_skills",
    "read_local_skill",
    "install_local_skill",
    "set_skill_enabled",
    "uninstall_skill",
];

const PATH_MAX: usize = 4_096;
const IDENTIFIER_MAX: usize = 128;
const GITHUB_SKILL_ID_MAX_LENGTH: usize = 256;

/// `skillConversationEventItemType`'s input plus the skill name.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillEvent {
    /// `created`, `revised` or `installed`.
    pub action: &'static str,
    pub skill_id: String,
    pub revision: Value,
    pub skill_name: String,
}

/// `LocalSkillTools` plus the two callbacks of `runLocalSkillTool`. An `Err` is the message of the failure.
pub trait LocalSkillTools {
    fn create(&mut self, input: &Value) -> Result<Value, String>;
    fn revise(&mut self, input: &Value) -> Result<Value, String>;
    /// `{ skills, unreadable }`.
    fn list(&mut self) -> Result<(Vec<Value>, Vec<Value>), String>;
    fn get(&mut self, input: &Value) -> Result<Value, String>;
    fn install(&mut self, input: &Value) -> Result<Value, String>;
    fn list_installed(&mut self, agent_id: &str) -> Result<Vec<Value>, String>;
    fn set_enabled(&mut self, input: &Value) -> Result<Value, String>;
    fn uninstall(&mut self, agent_id: &str, skill_id: &str) -> Result<(), String>;
    /// `targetAgent(agentId)`: `requireAgent(agentId ?? sender).id`.
    fn target_agent(&mut self, requested: Option<&str>, sender: &str) -> Result<String, String>;
    /// `onChanged(event)`: persist and publish the system message of the change.
    fn changed(&mut self, sender: &str, call: &ToolCall, event: &SkillEvent) -> Result<(), String>;
}

fn is_local_skill_id(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("local-skill-") else {
        return false;
    };
    rest.chars().count() == 36
        && rest
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c) || c == '-')
}

const SKILL_ID_PATTERN: Pattern = Pattern {
    matches: is_local_skill_id,
    source: "/^local-skill-[\\da-f-]{36}$/u",
};

fn source_path() -> S {
    S::bounded(1, PATH_MAX)
}

fn target_agent_id() -> S {
    S::trimmed(1, IDENTIFIER_MAX).opt()
}

fn create_schema() -> S {
    S::strict(vec![("sourcePath", source_path())])
}

fn revise_schema() -> S {
    S::strict(vec![
        ("skillId", S::pattern(SKILL_ID_PATTERN)),
        ("expectedRevision", S::revision()),
        ("sourcePath", source_path()),
    ])
}

fn read_schema() -> S {
    S::strict(vec![
        ("skillId", S::pattern(SKILL_ID_PATTERN)),
        ("revision", S::revision().opt()),
    ])
}

fn install_schema() -> S {
    S::strict(vec![
        ("agentId", target_agent_id()),
        ("skillId", S::pattern(SKILL_ID_PATTERN)),
        ("revision", S::revision()),
    ])
}

fn set_enabled_schema() -> S {
    S::strict(vec![
        ("agentId", target_agent_id()),
        ("skillId", S::trimmed(1, GITHUB_SKILL_ID_MAX_LENGTH)),
        ("enabled", S::Bool),
    ])
}

fn uninstall_schema() -> S {
    S::strict(vec![
        ("agentId", target_agent_id()),
        ("skillId", S::trimmed(1, GITHUB_SKILL_ID_MAX_LENGTH)),
    ])
}

fn parse(schema: S, args: Option<&Value>) -> Result<Map<String, Value>, String> {
    match schema.safe_parse(args) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Ok(Map::new()),
        Err(issues) => Err(ToolError::Invalid(issues).message()),
    }
}

fn pick(skill: &Value, key: &str) -> Option<Value> {
    skill.get(key).cloned()
}

/// `skillToolSummary`. A key the skill lacks is `undefined`, which JSON leaves out.
fn summary(skill: &Value) -> Map<String, Value> {
    let mut map = Map::new();
    for key in ["id", "slug", "name", "description", "version", "updatedAt"] {
        if let Some(v) = pick(skill, key) {
            map.insert(key.into(), v);
        }
    }
    map
}

/// `skillToolDetail`.
fn detail(skill: &Value) -> Map<String, Value> {
    let mut map = summary(skill);
    for key in ["files", "instructions"] {
        if let Some(v) = pick(skill, key) {
            map.insert(key.into(), v);
        }
    }
    let example = pick(skill, "examplePrompt");
    if let Some(example) = example {
        let truthy = match &example {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
            _ => true,
        };
        if truthy {
            map.insert("examplePrompt".into(), example);
        }
    }
    map
}

fn event_for(
    action: &'static str,
    id: Option<Value>,
    revision: Option<Value>,
    name: Option<Value>,
) -> SkillEvent {
    let text = |v: Option<Value>| {
        v.and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    };
    SkillEvent {
        action,
        skill_id: text(id),
        revision: revision.unwrap_or(Value::Null),
        skill_name: text(name),
    }
}

/// `runLocalSkillTool(...)`: the value of the tool, or the message of the failure.
fn run(api: &mut dyn LocalSkillTools, call: &ToolCall, sender: &str) -> Result<Value, String> {
    let args = call.arguments.as_ref();
    match call.tool.as_str() {
        "create_skill" => {
            let input = parse(create_schema(), args)?;
            let mut request = Map::new();
            request.insert("agentId".into(), json!(sender));
            request.extend(input);
            let skill = api.create(&Value::Object(request))?;
            api.changed(
                sender,
                call,
                &event_for(
                    "created",
                    pick(&skill, "id"),
                    pick(&skill, "version"),
                    pick(&skill, "name"),
                ),
            )?;
            Ok(Value::Object(detail(&skill)))
        }
        "revise_skill" => {
            let input = parse(revise_schema(), args)?;
            let mut request = Map::new();
            request.insert("agentId".into(), json!(sender));
            request.extend(input);
            let skill = api.revise(&Value::Object(request))?;
            api.changed(
                sender,
                call,
                &event_for(
                    "revised",
                    pick(&skill, "id"),
                    pick(&skill, "version"),
                    pick(&skill, "name"),
                ),
            )?;
            Ok(Value::Object(detail(&skill)))
        }
        "read_local_skill" => {
            let input = parse(read_schema(), args)?;
            let mut request = Map::new();
            request.insert("skillId".into(), input["skillId"].clone());
            if let Some(revision) = input.get("revision") {
                request.insert("revision".into(), revision.clone());
            }
            let skill = api.get(&Value::Object(request))?;
            let mut out = detail(&skill);
            if let Some(path) = pick(&skill, "archivePath") {
                out.insert("archivePath".into(), path);
            }
            Ok(Value::Object(out))
        }
        "install_local_skill" => {
            let input = parse(install_schema(), args)?;
            let target = api.target_agent(input.get("agentId").and_then(Value::as_str), sender)?;
            let mut request = input;
            request.insert("agentId".into(), json!(target));
            let skill = api.install(&Value::Object(request))?;
            api.changed(
                sender,
                call,
                &event_for(
                    "installed",
                    pick(&skill, "skillId"),
                    pick(&skill, "installedVersion"),
                    pick(&skill, "name"),
                ),
            )?;
            Ok(skill)
        }
        "list_local_skills" => {
            let (skills, unreadable) = api.list()?;
            let listed: Vec<Value> = skills.iter().map(|s| Value::Object(summary(s))).collect();
            if unreadable.is_empty() {
                Ok(Value::Array(listed))
            } else {
                Ok(json!({ "skills": listed, "unreadable": unreadable }))
            }
        }
        "set_skill_enabled" => {
            let input = parse(set_enabled_schema(), args)?;
            let target = api.target_agent(input.get("agentId").and_then(Value::as_str), sender)?;
            let mut request = input;
            request.insert("agentId".into(), json!(target));
            api.set_enabled(&Value::Object(request))
        }
        "uninstall_skill" => {
            let input = parse(uninstall_schema(), args)?;
            let target = api.target_agent(input.get("agentId").and_then(Value::as_str), sender)?;
            let skill_id = input["skillId"].as_str().unwrap_or_default().to_string();
            let installed = api.list_installed(&target)?;
            let found = installed.iter().any(|s| {
                s["skillId"].as_str() == Some(skill_id.as_str())
                    && s["origin"].as_str() != Some("workspace")
            });
            if !found {
                return Err("Skill not found.".into());
            }
            api.uninstall(&target, &skill_id)?;
            Ok(json!({ "agentId": target, "skillId": skill_id, "removed": true }))
        }
        _ => Err("Unknown local skill tool.".into()),
    }
}

/// The router handler of the skill tools. `api` is `None` when the app has no local skills.
pub struct SkillTools<L: LocalSkillTools> {
    pub api: Option<L>,
}

impl<L: LocalSkillTools> Handler for SkillTools<L> {
    fn tools(&self) -> Vec<String> {
        SKILL_TOOLS.iter().map(|t| t.to_string()).collect()
    }

    fn handle(&mut self, call: &ToolCall, ctx: &Ctx<'_>) -> HandlerResult {
        if !SKILL_TOOLS.contains(&call.tool.as_str()) {
            return Ok(None);
        }
        let outcome = match self.api.as_mut() {
            None => Err("Local skill tools are unavailable.".to_string()),
            Some(api) => run(api, call, ctx.sender_agent_id),
        };
        Ok(Some(match outcome {
            Ok(value) => {
                let mut answer = tool_result(&value);
                if let Some(items) = answer["contentItems"].as_array_mut() {
                    for item in items {
                        let text = item["text"].as_str().unwrap_or_default().to_string();
                        item["text"] = Value::String((ctx.redact_text)(&text));
                    }
                }
                answer
            }
            Err(message) => redacted_failure(&message, ctx.redact_text),
        }))
    }
}
