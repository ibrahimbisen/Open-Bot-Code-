//! `collectProviderUsage` of `usage-collection.ts` as a pure function: provider notification in, usage actions out.
//!
//! The TS code calls `usage.startTurn / reroute / record`. Here the caller gets the list of those calls as JSON
//! and applies them to its own `AgentUsage` store. The lookups that read the store or the contracts are passed in:
//! `turnModel` (`usage.turnModel(...)`), `collectionStartedAt`, `accountCoversModel`, `keyOnlyProvider`.
//! Several Claude models in one notification come out in the key order of the parsed JSON object (sorted).
use crate::service::{INVALID_PARAMS, ServiceError};
use serde_json::{Map, Value, json};

const GROK_USD_TICKS: f64 = 10_000_000_000.0;
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

fn count(value: Option<&Value>) -> Option<i64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=MAX_SAFE).contains(&n)).then_some(n as i64)
}

fn cost(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn record_of<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Map<String, Value>> {
    value?.get(key)?.as_object()
}

fn string_of<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value?.get(key)?.as_str()
}

/// `isAgentModel`.
pub fn is_agent_model(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else { return false };
    value.encode_utf16().count() <= 160 && first.is_ascii_alphanumeric() && chars.all(|c| c.is_ascii_alphanumeric() || "._:/[],=-".contains(c))
}

#[derive(Clone, Copy, Default)]
struct Tokens {
    uncached: Option<i64>,
    cached: Option<i64>,
    creation: Option<i64>,
    output: Option<i64>,
}

impl Tokens {
    fn json(self) -> Value {
        json!({ "uncachedInput": self.uncached, "cachedInput": self.cached, "cacheCreation": self.creation, "output": self.output })
    }
}

/// `count(value.key ?? 0)`.
fn count_or_zero(map: &Map<String, Value>, key: &str) -> Option<i64> {
    match map.get(key) {
        None | Some(Value::Null) => Some(0),
        other => count(other),
    }
}

fn acp_tokens(value: &Map<String, Value>, creation_key: &str) -> Tokens {
    let input = count(value.get("inputTokens"));
    let cached = count_or_zero(value, "cachedReadTokens");
    let creation = count_or_zero(value, creation_key);
    Tokens {
        uncached: match (input, cached, creation) {
            (Some(i), Some(c), Some(w)) if i >= c + w => Some(i - c - w),
            _ => None,
        },
        cached,
        creation,
        output: count(value.get("outputTokens")),
    }
}

fn codex_tokens(breakdown: Option<&Map<String, Value>>) -> Option<Tokens> {
    let b = breakdown?;
    let input = count(b.get("inputTokens"));
    let cached = count(b.get("cachedInputTokens"));
    let written = count(b.get("cacheWriteInputTokens")).unwrap_or(0);
    Some(Tokens {
        uncached: match (input, cached) {
            (Some(i), Some(c)) if c + written <= i => Some(i - c - written),
            _ => None,
        },
        cached,
        creation: Some(written),
        output: count(b.get("outputTokens")),
    })
}

fn before(total: Tokens, last: Tokens) -> Option<Tokens> {
    let (Some(u), Some(c), Some(w), Some(o)) = (total.uncached, total.cached, total.creation, total.output) else { return None };
    let (Some(lu), Some(lc), Some(lw), Some(lo)) = (last.uncached, last.cached, last.creation, last.output) else { return None };
    let diffs = [u - lu, c - lc, w - lw, o - lo];
    diffs.iter().all(|v| *v >= 0).then_some(Tokens { uncached: Some(diffs[0]), cached: Some(diffs[1]), creation: Some(diffs[2]), output: Some(diffs[3]) })
}

fn sum(t: Tokens) -> Option<i64> {
    Some(t.uncached? + t.cached? + t.creation?)
}

fn earlier(total: Tokens, recent: Tokens) -> Tokens {
    let part = |all: Option<i64>, part: Option<i64>| match (all, part) {
        (Some(a), Some(p)) => Some((a - p).max(0)),
        _ => None,
    };
    Tokens {
        uncached: part(total.uncached, recent.uncached),
        cached: part(total.cached, recent.cached),
        creation: part(total.creation, recent.creation),
        output: part(total.output, recent.output),
    }
}

fn claude_turn_tokens(value: Option<&Map<String, Value>>) -> Tokens {
    let pick = |key: &str| match value {
        None => Some(0),
        Some(m) => count_or_zero(m, key),
    };
    Tokens { uncached: pick("inputTokens"), cached: pick("cacheReadInputTokens"), creation: pick("cacheCreationInputTokens"), output: pick("outputTokens") }
}

fn claude_turn_model<'a>(turn_models: &'a Map<String, Value>, models: &Map<String, Value>, model: &str) -> Option<&'a Map<String, Value>> {
    let plain = model.strip_suffix("[1m]").unwrap_or(model);
    turn_models
        .get(model)
        .and_then(Value::as_object)
        .or_else(|| if plain != model && !models.contains_key(plain) { turn_models.get(plain).and_then(Value::as_object) } else { None })
}

pub struct Collect<'a> {
    pub agent_id: &'a str,
    pub agent_model: &'a str,
    pub session_id: &'a str,
    pub provider: &'a str,
    pub session_created_at: &'a str,
    pub method: &'a str,
    pub params: &'a Value,
    pub turn_model: Option<&'a str>,
    pub collection_started_at: &'a str,
    pub account_covers_model: bool,
    pub key_only_provider: bool,
}

pub fn collect(c: &Collect) -> Vec<Value> {
    let params = Some(c.params);
    let base = |turn_id: &str, model: &str, counter: String| -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("agentId".into(), json!(c.agent_id));
        m.insert("sessionId".into(), json!(c.session_id));
        m.insert("turnId".into(), json!(turn_id));
        m.insert("provider".into(), json!(c.provider));
        m.insert("model".into(), json!(model));
        m.insert("counterId".into(), json!(counter));
        m
    };
    let record = |m: Map<String, Value>| json!({ "op": "record", "record": Value::Object(m) });
    if c.method == "turn/started" {
        if let Some(turn_id) = c.params.get("turn").and_then(|t| t.get("id")).and_then(Value::as_str).filter(|t| !t.is_empty()) {
            return vec![json!({ "op": "startTurn", "agentId": c.agent_id, "sessionId": c.session_id, "turnId": turn_id, "provider": c.provider, "model": c.agent_model })];
        }
        return Vec::new();
    }
    if c.method == "model/rerouted" {
        let turn_id = string_of(params, "turnId").filter(|t| !t.is_empty());
        let model = string_of(params, "toModel");
        if let (Some(turn_id), Some(model)) = (turn_id, model.filter(|m| is_agent_model(m))) {
            return vec![json!({ "op": "reroute", "agentId": c.agent_id, "sessionId": c.session_id, "turnId": turn_id, "model": model })];
        }
        return Vec::new();
    }
    if c.method != "thread/tokenUsage/updated" && c.method != "codebot/usage" {
        return Vec::new();
    }
    let turn_id = string_of(params, "turnId").unwrap_or("baseline");
    let turn_model = c.turn_model.unwrap_or(c.agent_model);
    let sid = c.session_id;
    if c.provider == "codex" {
        let token_usage = record_of(params, "tokenUsage").map(|m| Value::Object(m.clone()));
        let tu = token_usage.as_ref();
        let Some(tokens) = codex_tokens(record_of(tu, "total")) else { return Vec::new() };
        let last = codex_tokens(record_of(tu, "last"));
        let previous = last.and_then(|l| before(tokens, l));
        let mut m = base(turn_id, turn_model, format!("{sid}:codex:cache-writes"));
        m.insert("previousTokens".into(), previous.map_or(Value::Null, Tokens::json));
        m.insert("lastRequestInputTokens".into(), last.map_or(Value::Null, |l| json!(sum(l))));
        m.insert("tokens".into(), tokens.json());
        m.insert("baseline".into(), json!(turn_id == "baseline" || previous.is_none()));
        return vec![record(m)];
    }
    if c.provider == "claude" {
        let Some(models) = record_of(params, "modelUsage") else { return Vec::new() };
        let Some(counter) = string_of(params, "counterId").filter(|s| !s.is_empty()) else { return Vec::new() };
        let turn_models = record_of(params, "turnModelUsage");
        let mut out = Vec::new();
        for (model, value) in models {
            let Some(value) = value.as_object() else { continue };
            if !is_agent_model(model) {
                continue;
            }
            let turn_model = turn_models.and_then(|t| claude_turn_model(t, models, model));
            let tokens = Tokens {
                uncached: count(value.get("inputTokens")),
                cached: count(value.get("cacheReadInputTokens")),
                creation: count(value.get("cacheCreationInputTokens")),
                output: count(value.get("outputTokens")),
            };
            let mut m = base(turn_id, model, format!("{sid}:{counter}:{model}"));
            m.insert("previousTokens".into(), if turn_models.is_some() { earlier(tokens, claude_turn_tokens(turn_model)).json() } else { Value::Null });
            m.insert("smallestRequestInputTokens".into(), turn_model.map_or(Value::Null, |t| json!(count(t.get("smallestRequestInputTokens")))));
            m.insert("baseline".into(), json!(false));
            m.insert("tokens".into(), tokens.json());
            let basis = value.get("costBasis").and_then(Value::as_str);
            m.insert("reportedCost".into(), if matches!(basis, Some("unknown" | "managed")) { Value::Null } else { json!(cost(value.get("costUSD"))) });
            out.push(record(m));
        }
        return out;
    }
    let Some(value) = record_of(params, "usage") else { return Vec::new() };
    let prompt = string_of(params, "promptId").filter(|s| !s.is_empty()).unwrap_or(turn_id);
    let params_cost = || cost(c.params.get("cost"));
    let params_is_record = c.params.is_object();
    match c.provider {
        "antigravity" | "opencode" => {
            let output = count(value.get("outputTokens"));
            let thoughts = if c.provider == "antigravity" { count(value.get("thoughtTokens")).unwrap_or(0) } else { count_or_zero(value, "thoughtTokens").unwrap_or(0) };
            let tokens = Tokens {
                uncached: count(value.get("inputTokens")),
                cached: count_or_zero(value, "cachedReadTokens"),
                creation: count_or_zero(value, "cachedWriteTokens"),
                output: output.map(|o| o + thoughts),
            };
            let mut m = base(turn_id, turn_model, format!("{sid}:{}:{prompt}", c.provider));
            if c.provider == "opencode" {
                m.insert("costCounterId".into(), json!(format!("{sid}:opencode:cost")));
                m.insert("reportedCost".into(), if params_is_record && !c.account_covers_model { json!(params_cost()) } else { Value::Null });
            }
            m.insert("baseline".into(), json!(false));
            m.insert("tokens".into(), tokens.json());
            vec![record(m)]
        }
        "grok" => {
            let ticks = cost(value.get("costUsdTicks"));
            let mut m = base(turn_id, turn_model, format!("{sid}:grok:{prompt}"));
            m.insert("baseline".into(), json!(false));
            m.insert("tokens".into(), acp_tokens(value, "cacheCreationTokens").json());
            m.insert("reportedCost".into(), json!(ticks.map(|t| t / GROK_USD_TICKS)));
            vec![record(m)]
        }
        "acp" => {
            let mut m = base(turn_id, turn_model, format!("{sid}:acp:{prompt}"));
            m.insert("costCounterId".into(), json!(format!("{sid}:grok")));
            m.insert("baseline".into(), json!(false));
            m.insert("tokens".into(), acp_tokens(value, "cachedWriteTokens").json());
            m.insert("reportedCost".into(), if params_is_record { json!(params_cost()) } else { Value::Null });
            m.insert("zeroCostUnpriced".into(), json!(true));
            vec![record(m)]
        }
        _ => {
            let session_cost = c.provider == "pi" || c.key_only_provider;
            let mut m = base(turn_id, turn_model, format!("{sid}:grok"));
            m.insert("baseline".into(), json!(c.session_created_at < c.collection_started_at));
            m.insert("tokens".into(), acp_tokens(value, "cachedWriteTokens").json());
            m.insert("reportedCost".into(), if session_cost && params_is_record { json!(params_cost()) } else { Value::Null });
            m.insert("zeroCostUnpriced".into(), json!(session_cost));
            vec![record(m)]
        }
    }
}

/// `runtime:usage.collect`.
pub fn call(p: &Value) -> Result<Value, ServiceError> {
    let bad = |what: &str| ServiceError { code: INVALID_PARAMS, message: format!("Missing {what}.") };
    let agent = p.get("agent").ok_or_else(|| bad("agent"))?;
    let session = p.get("session").ok_or_else(|| bad("session"))?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string).ok_or_else(|| bad(k));
    let (agent_id, agent_model) = (text(agent, "id")?, text(agent, "model")?);
    let (session_id, provider, created) = (text(session, "id")?, text(session, "provider")?, text(session, "createdAt")?);
    let method = text(p, "method")?;
    let params = p.get("params").cloned().unwrap_or(Value::Null);
    let actions = collect(&Collect {
        agent_id: &agent_id,
        agent_model: &agent_model,
        session_id: &session_id,
        provider: &provider,
        session_created_at: &created,
        method: &method,
        params: &params,
        turn_model: p.get("turnModel").and_then(Value::as_str),
        collection_started_at: p.get("collectionStartedAt").and_then(Value::as_str).unwrap_or(""),
        account_covers_model: p.get("accountCoversModel").and_then(Value::as_bool).unwrap_or(false),
        key_only_provider: p.get("keyOnlyProvider").and_then(Value::as_bool).unwrap_or(false),
    });
    Ok(json!({ "actions": actions }))
}
