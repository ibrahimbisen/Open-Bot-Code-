//! `leftover-service.ts`: the overview, the settings and the jobs of the leftover limits, and the check (`tick`) that
//! reminds a person of unused limits before they reset and starts their jobs.
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::model::{
    Account, AccountRef, DEFAULT_ACCOUNT_ID, Rule, above_floor, limit_account, limit_windows, matches_rule,
    new_reset_window, rule_window, same_account,
};
use super::store::{Record, Store, limits};
use crate::agent_text::source_text;
use crate::error::{ChannelError, Outcome};
use crate::js::{js_slice_to, number_value};

/// `LEFTOVER_REMINDER_JOB_TEXT_LIMIT`.
const REMINDER_JOB_TEXT_LIMIT: usize = 200;

/// `LeftoverPersonInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub key: String,
    pub name: String,
    pub owner: bool,
}

/// `LeftoverViewer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    pub key: String,
    pub owner: bool,
}

/// `LeftoverJobStart`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStart {
    pub person_key: String,
    pub agent_id: String,
    pub prompt: String,
    pub account: AccountRef,
}

/// `LeftoverServiceDependencies`. `usage` fails with the text that the app logs; `start_job` with the error that the
/// caller of `startJob` shows.
#[async_trait]
pub trait Dependencies: Send + Sync {
    async fn people(&self) -> Vec<Person>;
    async fn accounts_of(&self, person: &Person, known: &[AccountRef]) -> Vec<AccountRef>;
    async fn usage(&self) -> Result<Value, String>;
    fn known_usage(&self) -> Value;
    async fn account_label(&self, account: &AccountRef) -> Option<String>;
    /// `agents()`: `LeftoverAgent` values (`id`, `provider`, `providerAccountId`, `pendingRuntime`, `backupModels`).
    async fn agents(&self) -> Vec<Value>;
    async fn agent_allowed(&self, person_key: &str, agent_id: &str) -> bool;
    async fn pool_accounts(&self, provider: &str, person: &Person) -> Option<Vec<String>>;
    /// The task id of the started job (`{ taskId }`).
    async fn start_job(&self, start: JobStart) -> Outcome<Option<String>>;
    async fn job_running(&self, job: &Value) -> bool;
    async fn notify(&self, person_key: &str, event: Value);
    /// `Date.now()`.
    fn now_ms(&self) -> f64;
}

struct PersonAccounts {
    person: Person,
    record: Record,
    accounts: Vec<Account>,
}

/// `LeftoverService`.
pub struct Service {
    store: Arc<Store>,
    dependencies: Arc<dyn Dependencies>,
    ticks: AsyncMutex<()>,
}

fn refused(text: String) -> ChannelError {
    ChannelError::plain(text)
}

impl Service {
    pub fn new(store: Arc<Store>, dependencies: Arc<dyn Dependencies>) -> Self {
        Self { store, dependencies, ticks: AsyncMutex::new(()) }
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    fn now_seconds(&self) -> f64 {
        self.dependencies.now_ms() / 1000.0
    }

    fn now_iso(&self) -> String {
        let ms = (self.now_seconds() * 1000.0) as i64;
        crate::js::iso_string(ms).unwrap_or_default()
    }

    async fn person(&self, key: &str) -> Option<Person> {
        self.dependencies.people().await.into_iter().find(|person| person.key == key)
    }

    /// `#accounts(usage, person, record)`.
    async fn accounts(&self, usage: &Value, person: &Person, record: &Record) -> Vec<Account> {
        let now = self.now_seconds();
        let mut rows: Vec<(String, Account)> = Vec::new();
        let mut known: Vec<AccountRef> = Vec::new();
        for limit in usage.get("limits").and_then(Value::as_array).into_iter().flatten() {
            let Some(account) = limit_account(limit) else { continue };
            if rows.iter().any(|(key, _)| *key == account.key()) {
                continue;
            }
            let (five_hour, weekly) = limit_windows(limit, now);
            if five_hour.is_none() && weekly.is_none() {
                continue;
            }
            let label = self.dependencies.account_label(&account).await;
            known.push(account.clone());
            rows.push((
                account.key(),
                Account {
                    provider: account.provider,
                    account_id: account.account_id,
                    label,
                    five_hour,
                    weekly,
                    matches_rule: false,
                },
            ));
        }
        let rule = Rule::of(&record.settings);
        let own = self.dependencies.accounts_of(person, &known).await;
        own.iter()
            .filter_map(|account| {
                let (_, row) = rows.iter().find(|(key, _)| *key == account.key())?;
                Some(Account { matches_rule: matches_rule(row, &rule, now), ..row.clone() })
            })
            .collect()
    }

    /// `#everyone(usage)`.
    async fn everyone(&self, usage: &Value) -> Vec<PersonAccounts> {
        let mut people = Vec::new();
        for person in self.dependencies.people().await.into_iter().take(limits::PEOPLE) {
            let record = self.store.get(&person.key);
            let accounts = self.accounts(usage, &person, &record).await;
            people.push(PersonAccounts { person, record, accounts });
        }
        people
    }

    /// `#view(viewer, usage)`.
    async fn view(&self, viewer: &Viewer, usage: &Value) -> Value {
        let mut people: Vec<(bool, Value)> = Vec::new();
        for PersonAccounts { person, record, accounts } in self.everyone(usage).await {
            let is_self = person.key == viewer.key;
            if !is_self && !viewer.owner {
                continue;
            }
            let hidden = !is_self && record.settings.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            let shown: Vec<Value> =
                if hidden { Vec::new() } else { accounts.iter().take(limits::ACCOUNTS).map(Account::to_value).collect() };
            people.push((
                is_self,
                json!({
                    "personId": person.key,
                    "name": js_slice_to(&person.name, limits::NAME),
                    "self": is_self,
                    "hidden": hidden,
                    "accounts": shown,
                }),
            ));
        }
        people.sort_by_key(|(is_self, _)| !*is_self);
        let own = self.store.get(&viewer.key);
        json!({
            "people": people.into_iter().map(|(_, person)| person).collect::<Vec<_>>(),
            "settings": own.settings,
            "jobs": own.jobs,
            "started": own.started,
        })
    }

    /// `#usage()`: a failed read is logged, and there are no limits.
    async fn usage(&self) -> Value {
        match self.dependencies.usage().await {
            Ok(usage) => usage,
            Err(error) => {
                tracing::warn!(error, "Leftover limits could not read usage.");
                json!({ "limits": [] })
            }
        }
    }

    /// `overview(viewer)`.
    pub async fn overview(&self, viewer: &Viewer) -> Value {
        let usage = self.usage().await;
        self.view(viewer, &usage).await
    }

    /// `saveSettings(viewer, settings)`.
    pub async fn save_settings(&self, viewer: &Viewer, settings: Value) -> Outcome<Value> {
        self.store.update(&viewer.key, |record| (Record { settings, ..record }, ())).await?;
        self.tick().await;
        Ok(self.overview(viewer).await)
    }

    /// `addJob(viewer, { prompt, agentId })`.
    pub async fn add_job(&self, viewer: &Viewer, prompt: &str, agent_id: &str) -> Outcome<Value> {
        self.require_agent(&viewer.key, agent_id).await?;
        if self.store.get(&viewer.key).jobs.len() >= limits::JOBS {
            let limit = limits::JOBS.to_string();
            return Err(refused(source_text("error.team.leftoverTooManyJobs", &[("limit", &limit)])));
        }
        let job = json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "prompt": prompt,
            "agentId": agent_id,
            "state": "waiting",
            "createdAt": self.now_iso(),
        });
        self.store
            .update(&viewer.key, |mut record| {
                record.jobs.push(job);
                (record, ())
            })
            .await?;
        self.tick().await;
        Ok(self.overview(viewer).await)
    }

    /// `removeJob(viewer, jobId)`.
    pub async fn remove_job(&self, viewer: &Viewer, job_id: &str) -> Outcome<Value> {
        self.store
            .update(&viewer.key, |mut record| {
                record.jobs.retain(|job| job.get("id").and_then(Value::as_str) != Some(job_id));
                (record, ())
            })
            .await?;
        Ok(self.overview(viewer).await)
    }

    /// `startJob(viewer, jobId)`.
    pub async fn start_job(&self, viewer: &Viewer, job_id: &str) -> Outcome<Value> {
        let person = self.person(&viewer.key).await;
        let job = self
            .store
            .get(&viewer.key)
            .jobs
            .into_iter()
            .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(job_id));
        let (Some(person), Some(job)) = (person, job) else {
            return Err(refused(source_text("error.team.leftoverJobNotFound", &[])));
        };
        let usage = self.usage().await;
        let record = self.store.get(&person.key);
        let accounts = self.accounts(&usage, &person, &record).await;
        let agent_id = job.get("agentId").and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(account) = self.job_account(&person.key, &agent_id, &accounts).await else {
            return Err(refused(source_text("error.team.leftoverNotOwnAccount", &[])));
        };
        let rule = Rule::of(&record.settings);
        if !above_floor(&account, &rule) {
            let floor = crate::js::stringify(&record.settings.get("floorPercent").cloned().unwrap_or(Value::Null));
            return Err(refused(source_text("error.team.leftoverBelowFloor", &[("floor", &floor)])));
        }
        self.start(&person, &job, &account).await?;
        Ok(self.overview(viewer).await)
    }

    /// `tick()`: one check at a time, on the usage that is known (no new read). It does not fail: a failed write or
    /// start is logged.
    pub async fn tick(&self) {
        let _tick = self.ticks.lock().await;
        let usage = self.dependencies.known_usage();
        for entry in self.everyone(&usage).await {
            self.tick_person(entry).await;
        }
    }

    /// `ownAccount(personKey, agentId)`: the account a job of the agent runs on, when every account the agent may use
    /// (its pools too) is the person's own.
    pub async fn own_account(&self, person_key: &str, agent_id: &str) -> Option<AccountRef> {
        let person = self.person(person_key).await?;
        let agents = self.dependencies.agents().await;
        let agent = agents.iter().find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(agent_id))?;
        if !self.dependencies.agent_allowed(person_key, agent_id).await {
            return None;
        }
        let used = agent_accounts(agent);
        let mut providers: Vec<&str> = Vec::new();
        for account in &used {
            if !providers.contains(&account.provider.as_str()) {
                providers.push(&account.provider);
            }
        }
        let mut pools = Vec::new();
        for provider in providers {
            for account_id in self.dependencies.pool_accounts(provider, &person).await.unwrap_or_default() {
                pools.push(AccountRef::new(provider, &account_id));
            }
        }
        let known: Vec<AccountRef> = used.iter().chain(pools.iter()).cloned().collect();
        let own = self.dependencies.accounts_of(&person, &known).await;
        let owned = |account: &AccountRef| own.iter().any(|candidate| same_account(candidate, account));
        if used.iter().all(owned) && pools.iter().all(owned) { used.first().cloned() } else { None }
    }

    /// `#jobAccount(personKey, agentId, accounts)`.
    async fn job_account(&self, person_key: &str, agent_id: &str, accounts: &[Account]) -> Option<Account> {
        let account = self.own_account(person_key, agent_id).await?;
        accounts.iter().find(|candidate| same_account(&candidate.reference(), &account)).cloned()
    }

    /// `#requireAgent(personKey, agentId)`.
    async fn require_agent(&self, person_key: &str, agent_id: &str) -> Outcome<()> {
        let agents = self.dependencies.agents().await;
        if !agents.iter().any(|agent| agent.get("id").and_then(Value::as_str) == Some(agent_id)) {
            return Err(refused(source_text("error.team.leftoverAgentNotFound", &[])));
        }
        if !self.dependencies.agent_allowed(person_key, agent_id).await {
            return Err(refused(source_text("error.team.leftoverNoAccess", &[])));
        }
        if self.own_account(person_key, agent_id).await.is_none() {
            return Err(refused(source_text("error.team.leftoverNotOwnAccount", &[])));
        }
        Ok(())
    }

    /// `#tickPerson(entry)`.
    async fn tick_person(&self, entry: PersonAccounts) {
        let PersonAccounts { person, record, accounts } = entry;
        let rule = Rule::of(&record.settings);
        for account in &accounts {
            if !account.matches_rule {
                continue;
            }
            let Some(resets_at) = rule_window(account).and_then(|window| window.resets_at) else { continue };
            let key = account.reference().key();
            let reminded = self.store.get(&person.key).reminded.get(&key).and_then(Value::as_f64);
            if new_reset_window(reminded, resets_at) {
                let saved = self
                    .store
                    .update(&person.key, |mut current| {
                        current.reminded.insert(key.clone(), number_value(resets_at));
                        (current, ())
                    })
                    .await;
                if let Err(error) = saved {
                    tracing::warn!(error = %error, "Leftover reminder not saved.");
                }
                self.notify(&person.key, account, "reminder", None).await;
            }
            if !above_floor(account, &rule) {
                continue;
            }
            let current = self.store.get(&person.key);
            let mut running = false;
            for started in &current.started {
                let same = started_account(started).is_some_and(|started| same_account(&started, &account.reference()));
                if same && self.dependencies.job_running(started).await {
                    running = true;
                    break;
                }
            }
            if running {
                continue;
            }
            let mut job = None;
            for candidate in &current.jobs {
                let agent_id = candidate.get("agentId").and_then(Value::as_str).unwrap_or_default();
                let job_account = self.job_account(&person.key, agent_id, &accounts).await;
                if job_account.is_some_and(|job_account| same_account(&job_account.reference(), &account.reference())) {
                    job = Some(candidate.clone());
                    break;
                }
            }
            let Some(job) = job else { continue };
            if record.settings.get("jobMode").and_then(Value::as_str) == Some("auto") {
                if let Err(error) = self.start(&person, &job, account).await {
                    tracing::warn!(error = %error, "Leftover job did not start.");
                }
                continue;
            }
            if job.get("state").and_then(Value::as_str) == Some("asking") {
                continue;
            }
            let job_id = job.get("id").cloned();
            let saved = self
                .store
                .update(&person.key, |mut latest| {
                    for candidate in &mut latest.jobs {
                        if candidate.get("id") == job_id.as_ref() {
                            let mut asking = candidate.as_object().cloned().unwrap_or_default();
                            asking.insert("state".to_owned(), json!("asking"));
                            *candidate = Value::Object(asking);
                        }
                    }
                    (latest, ())
                })
                .await;
            if let Err(error) = saved {
                tracing::warn!(error = %error, "Leftover job not saved.");
            }
            let prompt = job.get("prompt").and_then(Value::as_str).map(str::to_owned);
            self.notify(&person.key, account, "job-ask", prompt.as_deref()).await;
        }
    }

    /// `#start(person, job, account)`.
    async fn start(&self, person: &Person, job: &Value, account: &Account) -> Outcome<()> {
        let reference = account.reference();
        let text = |key: &str| job.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let task_id = self
            .dependencies
            .start_job(JobStart {
                person_key: person.key.clone(),
                agent_id: text("agentId"),
                prompt: text("prompt"),
                account: reference.clone(),
            })
            .await?;
        let started = json!({
            "id": job.get("id").cloned().unwrap_or(Value::Null),
            "prompt": job.get("prompt").cloned().unwrap_or(Value::Null),
            "agentId": job.get("agentId").cloned().unwrap_or(Value::Null),
            "provider": reference.provider,
            "accountId": reference.account_id,
            "taskId": task_id,
            "startedAt": self.now_iso(),
        });
        let job_id = job.get("id").cloned();
        self.store
            .update(&person.key, |mut record| {
                record.jobs.retain(|candidate| candidate.get("id") != job_id.as_ref());
                record.started.insert(0, started);
                (record, ())
            })
            .await?;
        self.notify(&person.key, account, "job-started", Some(&text("prompt"))).await;
        Ok(())
    }

    /// `#notify(personKey, account, kind, job?)`.
    async fn notify(&self, person_key: &str, account: &Account, kind: &str, job: Option<&str>) {
        let window = rule_window(account);
        let mut event = Map::new();
        event.insert("type".to_owned(), json!("leftover-reminder"));
        event.insert("kind".to_owned(), json!(kind));
        event.insert("provider".to_owned(), json!(account.provider));
        event.insert("leftPercent".to_owned(), number_value(window.map_or(0.0, |window| window.left_percent)));
        event.insert("resetsAt".to_owned(), window.and_then(|window| window.resets_at).map_or(Value::Null, number_value));
        if let Some(job) = job {
            event.insert("job".to_owned(), json!(js_slice_to(job, REMINDER_JOB_TEXT_LIMIT)));
        }
        self.dependencies.notify(person_key, Value::Object(event)).await;
    }
}

/// The account of a started job (`{ provider, accountId }`).
fn started_account(started: &Value) -> Option<AccountRef> {
    Some(AccountRef::new(started.get("provider")?.as_str()?, started.get("accountId")?.as_str()?))
}

fn account_id_or_default(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).map_or_else(|| DEFAULT_ACCOUNT_ID.to_owned(), str::to_owned)
}

/// `agentAccounts(agent)`: the accounts the agent may use (its own, the pending runtime's, its backup models'),
/// without repeats.
pub fn agent_accounts(agent: &Value) -> Vec<AccountRef> {
    let provider = |value: &Value| value.get("provider").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut choices = vec![AccountRef { provider: provider(agent), account_id: account_id_or_default(agent.get("providerAccountId")) }];
    if let Some(pending) = agent.get("pendingRuntime").filter(|pending| super::model::truthy(pending)) {
        choices.push(AccountRef {
            provider: provider(pending),
            account_id: account_id_or_default(pending.get("providerAccountId")),
        });
    }
    for choice in agent.pointer("/backupModels/order").and_then(Value::as_array).into_iter().flatten() {
        choices.push(AccountRef { provider: provider(choice), account_id: account_id_or_default(choice.get("providerAccountId")) });
    }
    let mut unique: Vec<AccountRef> = Vec::new();
    for choice in choices {
        if !unique.iter().any(|candidate| same_account(candidate, &choice)) {
            unique.push(choice);
        }
    }
    unique
}
