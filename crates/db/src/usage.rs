//! Usage tables (`agent_usage_*`): the parts of `database/agent-usage.ts` that need no price list.
//!
//! Ported: `collectionStartedAt`, `reroute`, `turnModel`, `startTurn`, `recordSkillLoad` (the caller passes the
//! estimated cost, because the price list still lives in TypeScript) and `readTurn`.
//! Not ported yet: `record` (needs `estimateUsageCost` inside its transaction), `readTurnTotals`, `read`/`readHost`
//! (usage report) and `recordUsageMessage`.

use crate::schema::{DbError, Result, now_iso};
use crate::store::CodeBotDb;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

pub const TOKEN_KEYS: [&str; 4] = ["uncachedInput", "cachedInput", "cacheCreation", "output"];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTokens {
    pub uncached_input: Option<i64>,
    pub cached_input: Option<i64>,
    pub cache_creation: Option<i64>,
    pub output: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TurnModelUsage {
    pub provider: String,
    pub model: String,
    pub tokens: UsageTokens,
}

pub struct SkillLoadSample {
    pub agent_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub provider: String,
    pub model: String,
    pub skill: String,
    pub tokens: Option<i64>,
    /// `estimateUsageCost(...).cost`, computed by the caller (`None` when `tokens` is `None` or unpriced).
    pub cost: Option<f64>,
    pub occurred_at: String,
}

fn invalid(what: &str) -> DbError {
    DbError::Message(format!("Invalid {what}."))
}

fn token(value: Option<&Value>) -> Result<Option<i64>> {
    match value {
        Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let float = n.as_f64().unwrap_or(f64::NAN);
            if !float.is_finite() || float < 0.0 {
                return Err(invalid("analytics number"));
            }
            if float.fract() != 0.0 || float > 9_007_199_254_740_991.0 {
                return Err(invalid("analytics token count"));
            }
            Ok(Some(float as i64))
        }
        _ => Err(invalid("analytics number")),
    }
}

/// `decodeUsageTokens` on the stored `tokens_json`.
pub fn decode_usage_tokens(text: &str) -> Result<UsageTokens> {
    let value: Value = serde_json::from_str(text).map_err(|_| invalid("usage tokens"))?;
    let Some(map) = value.as_object() else { return Err(invalid("usage tokens")) };
    Ok(UsageTokens {
        uncached_input: token(map.get("uncachedInput"))?,
        cached_input: token(map.get("cachedInput"))?,
        cache_creation: token(map.get("cacheCreation"))?,
        output: token(map.get("output"))?,
    })
}

fn add(total: Option<i64>, value: Option<i64>) -> Option<i64> {
    Some(total? + value?)
}

pub struct AgentUsage<'a> {
    db: &'a CodeBotDb,
}

impl<'a> AgentUsage<'a> {
    pub fn new(db: &'a CodeBotDb) -> Self {
        Self { db }
    }

    pub fn collection_started_at(&self) -> Result<String> {
        self.db
            .connection()
            .query_row("SELECT applied_at FROM schema_migrations WHERE version = 15", [], |r| r.get(0))
            .optional()?
            .ok_or_else(|| DbError::Message("Analytics schema is unavailable.".into()))
    }

    pub fn reroute(&self, agent_id: &str, session_id: &str, turn_id: &str, model: &str) -> Result<()> {
        self.db.connection().execute(
            "UPDATE agent_usage_activity SET model = ? WHERE agent_id = ? AND activity_id = ?",
            params![model, agent_id, format!("turn:{session_id}:{turn_id}")],
        )?;
        Ok(())
    }

    pub fn turn_model(&self, agent_id: &str, session_id: &str, turn_id: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .connection()
            .query_row(
                "SELECT model FROM agent_usage_activity WHERE agent_id = ? AND activity_id = ?",
                params![agent_id, format!("turn:{session_id}:{turn_id}")],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn start_turn(&self, agent_id: &str, session_id: &str, turn_id: &str, provider: &str, model: &str) -> Result<()> {
        self.db.connection().execute(
            "INSERT OR IGNORE INTO agent_usage_activity VALUES (?, ?, ?, ?, ?, ?, 'turn', ?)",
            params![agent_id, format!("turn:{session_id}:{turn_id}"), session_id, turn_id, provider, model, now_iso()],
        )?;
        Ok(())
    }

    pub fn record_skill_load(&self, sample: &SkillLoadSample) -> Result<()> {
        let key = serde_json::to_string(&[&sample.session_id, &sample.item_id, &sample.skill])
            .map_err(|e| DbError::Message(e.to_string()))?;
        self.db.connection().execute(
            "INSERT OR IGNORE INTO agent_usage_skill_loads VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                sample.agent_id,
                key,
                sample.session_id,
                sample.turn_id,
                sample.provider,
                sample.model,
                sample.skill,
                sample.tokens,
                sample.cost,
                sample.occurred_at
            ],
        )?;
        Ok(())
    }

    pub fn read_turn(&self, agent_id: &str, turn_id: &str, since: &str) -> Result<Vec<TurnModelUsage>> {
        let mut statement = self.db.connection().prepare(
            "SELECT provider, model, tokens_json FROM agent_usage_records WHERE agent_id = ? AND occurred_at >= ? AND turn_id = ?",
        )?;
        let rows: Vec<(String, String, String)> = statement
            .query_map(params![agent_id, since, turn_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut models: Vec<TurnModelUsage> = Vec::new();
        for (provider, model, json) in rows {
            let tokens = decode_usage_tokens(&json)?;
            let at = match models.iter().position(|m| m.provider == provider && m.model == model) {
                Some(at) => at,
                None => {
                    let zero = Some(0);
                    models.push(TurnModelUsage {
                        provider,
                        model,
                        tokens: UsageTokens { uncached_input: zero, cached_input: zero, cache_creation: zero, output: zero },
                    });
                    models.len() - 1
                }
            };
            let total = &mut models[at].tokens;
            total.uncached_input = add(total.uncached_input, tokens.uncached_input);
            total.cached_input = add(total.cached_input, tokens.cached_input);
            total.cache_creation = add(total.cache_creation, tokens.cache_creation);
            total.output = add(total.output, tokens.output);
        }
        Ok(models)
    }
}
