//! The agent helpers of the router: `unknownAgentMessage` (`src/backend/agent/unknown-agent.ts`).
use crate::contracts::{is_generated_agent_id, is_uuid_v4};
use crate::texts::{Param, text_with};
use serde_json::Value;

const NEAR_ID_EDITS: usize = 2;

/// `unknownAgentMessage(id, candidates)`.
pub fn unknown_agent_message(id: &str, candidates: &[Value]) -> String {
    let prefixed = is_uuid_v4(id).then(|| format!("agent-{id}"));
    let near: Vec<&Value> = candidates
        .iter()
        .filter(|agent| {
            let agent_id = agent.get("id").and_then(Value::as_str).unwrap_or_default();
            is_generated_agent_id(agent_id)
                && (prefixed.as_deref() == Some(agent_id) || within_edits(id, agent_id, NEAR_ID_EDITS))
        })
        .collect();
    match near.as_slice() {
        [near] => {
            let name = serde_json::to_string(near.get("name").unwrap_or(&Value::Null)).unwrap_or_default();
            let near_id = near.get("id").and_then(Value::as_str).unwrap_or_default();
            text_with(
                "error.backend.agentIdNear",
                &[("id", Param::Text(id)), ("name", Param::Text(&name)), ("nearId", Param::Text(near_id))],
            )
        }
        _ => text_with("error.backend.agentIdUnknown", &[("id", Param::Text(id))]),
    }
}

/// `withinEdits(from, to, limit)`: the edit distance of the UTF-16 units is at most `limit`.
fn within_edits(from: &str, to: &str, limit: usize) -> bool {
    let from: Vec<u16> = from.encode_utf16().collect();
    let to: Vec<u16> = to.encode_utf16().collect();
    if from.len().abs_diff(to.len()) > limit {
        return false;
    }
    let mut previous: Vec<usize> = (0..=to.len()).collect();
    for row in 1..=from.len() {
        let mut current = vec![row];
        for column in 1..=to.len() {
            let change = usize::from(from[row - 1] != to[column - 1]);
            let value = (previous[column] + 1).min(current[column - 1] + 1).min(previous[column - 1] + change);
            current.push(value);
        }
        if current.iter().min().copied().unwrap_or(0) > limit {
            return false;
        }
        previous = current;
    }
    previous[to.len()] <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_count_as_the_typescript_counts_them() {
        assert!(within_edits("agent-abc", "agent-abd", 2));
        assert!(!within_edits("agent-abc", "agent-xyz", 2));
        assert!(within_edits("", "ab", 2));
        assert!(!within_edits("", "abc", 2));
    }
}
