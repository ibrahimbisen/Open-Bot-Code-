//! Mention names (`messaging-mentions.ts`) and the shared name cache the adapters use
//! (the TypeScript adapters kept a map of `Deferred` values and started each lookup detached).
use crate::types::AdapterResult;
use futures_util::StreamExt;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinSet;

const NAME_LOOKUPS: usize = 20;
const NAME_DEADLINE: Duration = Duration::from_millis(1_500);
const NAME_CONCURRENCY: usize = 4;

/// Looks up the names of the users in `ids` (first 20 distinct ids, 4 at a time, 1.5 s in all).
/// Ids with no name, a failed lookup, or a name equal to the id are left out. Names lose runs of white space.
pub async fn mention_names<I, F, Fut>(ids: I, name_of: F) -> HashMap<String, String>
where
    I: IntoIterator<Item = String>,
    F: Fn(String) -> Fut,
    Fut: Future<Output = AdapterResult<String>>,
{
    let mut seen = HashSet::new();
    let distinct: Vec<String> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .take(NAME_LOOKUPS)
        .collect();
    if distinct.is_empty() {
        return HashMap::new();
    }
    let lookups = futures_util::stream::iter(distinct.into_iter().map(|id| {
        let lookup = name_of(id.clone());
        async move {
            let name = lookup
                .await
                .map(|n| collapse_spaces(&n))
                .unwrap_or_default();
            (id, name)
        }
    }))
    .buffered(NAME_CONCURRENCY)
    .collect::<Vec<_>>();
    match tokio::time::timeout(NAME_DEADLINE, lookups).await {
        Ok(entries) => entries
            .into_iter()
            .filter(|(id, name)| !name.is_empty() && name != id)
            .collect(),
        Err(_) => HashMap::new(),
    }
}

fn collapse_spaces(text: &str) -> String {
    crate::js::js_trim(
        &text
            .split(|c: char| crate::js::is_js_space(c))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
    .to_string()
}

static MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@([A-Za-z0-9]+)").unwrap());

/// Replaces `@<id>` with `@<name>` for the ids that have a name.
pub fn with_mention_names(text: &str, names: &HashMap<String, String>) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    MENTION
        .replace_all(text, |caps: &regex::Captures| match names.get(&caps[1]) {
            Some(name) if !name.is_empty() => format!("@{name}"),
            _ => caps[0].to_string(),
        })
        .into_owned()
}

/// One cached lookup per key. The first caller starts the lookup in a task that the cache owns, so the lookup
/// ends even when the caller gave up waiting. A lookup can say it must not be kept (a temporary failure).
pub struct NameCache {
    entries: Mutex<HashMap<String, watch::Receiver<Option<String>>>>,
    tasks: Mutex<JoinSet<()>>,
}

impl Default for NameCache {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            tasks: Mutex::new(JoinSet::new()),
        }
    }
}

impl NameCache {
    /// `lookup` returns the value and whether to keep it for later calls.
    pub async fn get<Fut>(self: &Arc<Self>, key: &str, lookup: impl FnOnce() -> Fut) -> String
    where
        Fut: Future<Output = (String, bool)> + Send + 'static,
    {
        let mut receiver = {
            let mut entries = self.entries.lock().unwrap();
            if let Some(existing) = entries.get(key) {
                existing.clone()
            } else {
                let (sender, receiver) = watch::channel(None);
                entries.insert(key.to_string(), receiver.clone());
                let cache = Arc::clone(self);
                let owned_key = key.to_string();
                let future = lookup();
                let mut tasks = self.tasks.lock().unwrap();
                while tasks.try_join_next().is_some() {}
                tasks.spawn(async move {
                    let (value, keep) = future.await;
                    if !keep {
                        cache.entries.lock().unwrap().remove(&owned_key);
                    }
                    let _ = sender.send(Some(value));
                });
                receiver
            }
        };
        loop {
            if let Some(value) = receiver.borrow_and_update().clone() {
                return value;
            }
            if receiver.changed().await.is_err() {
                // The lookup task ended without a value (aborted): fall back to the key.
                return receiver.borrow().clone().unwrap_or_else(|| key.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_replace_ids() {
        let names = HashMap::from([("42".to_string(), "Ana".to_string())]);
        assert_eq!(
            with_mention_names("hi @42 and @43 @42", &names),
            "hi @Ana and @43 @Ana"
        );
        assert_eq!(with_mention_names("hi @42", &HashMap::new()), "hi @42");
    }

    #[tokio::test]
    async fn lookups_skip_failures_and_same_names() {
        let names = mention_names(["1", "2", "3", "1"].map(String::from), |id| async move {
            match id.as_str() {
                "1" => Ok("  Ana   B ".to_string()),
                "2" => Err(crate::types::AdapterError::other("no")),
                _ => Ok("3".to_string()),
            }
        })
        .await;
        assert_eq!(
            names,
            HashMap::from([("1".to_string(), "Ana B".to_string())])
        );
    }

    #[tokio::test]
    async fn cache_shares_one_lookup_and_forgets_temporary_failures() {
        let cache = Arc::new(NameCache::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..2 {
            let calls = calls.clone();
            let value = cache
                .get("a", move || async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    ("Ana".to_string(), true)
                })
                .await;
            assert_eq!(value, "Ana");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let first = cache.get("b", || async { ("b".to_string(), false) }).await;
        assert_eq!(first, "b");
        let second = cache.get("b", || async { ("Bob".to_string(), true) }).await;
        assert_eq!(second, "Bob");
    }
}
