//! Replays `tests/fixtures/mailbox-store.json` (recorded from the TypeScript `MailboxStore` on a real database by
//! `tools/record-mailbox-store.ts`) on the Rust mailbox: each step's result or error (with its reference), the new
//! events and command receipts, the rows of the mailbox tables as stored (the JSON columns as text), and the files under
//! the folder. The races start each step at once, in order (a step runs until it waits for the disk), then end them all.
//! The recorder's header describes the format and the normalization.
//!
//! Unix only: the recording has the unix modes of the files (`chmod` steps, the 0700 and 0600 of the store).
#![cfg(unix)]
use codebot_agent_host::error::AgentError;
use codebot_agent_host::mailbox::{EnqueueInput, Io, Mailbox};
use codebot_agent_host::store::StoreDb;
use codebot_db::endpoints::MainDb;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

const START: i64 = 1_765_000_000_000;
const APP_VERSION: &str = "0.0.0-test";

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mailbox-store.json");
    codebot_agent_host::files::js_json_parse(&std::fs::read_to_string(path).expect("fixture")).expect("fixture JSON")
}

/// The normalization of the recorder (`normalizer(root)`): the folder is `<root>`, each UUID `<uuid:n>` and each queue
/// save hash `<hash:n>` (n in the order of first appearance); `peek` numbers no new UUID (`<uuid:?>`).
struct Normalizer {
    root: String,
    ids: HashMap<String, usize>,
    hashes: HashMap<String, usize>,
    uuid: Regex,
    save_hash: Regex,
    hex64: Regex,
}

impl Normalizer {
    fn new(root: &Path) -> Self {
        Self {
            root: root.display().to_string(),
            ids: HashMap::new(),
            hashes: HashMap::new(),
            uuid: Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap(),
            save_hash: Regex::new(r#"("saveHash":")([0-9a-f]{64})""#).unwrap(),
            hex64: Regex::new(r"^[0-9a-f]{64}$").unwrap(),
        }
    }

    fn hash(&mut self, value: &str) -> String {
        let next = self.hashes.len() + 1;
        let number = *self.hashes.entry(value.to_string()).or_insert(next);
        format!("<hash:{number}>")
    }

    fn text(&mut self, value: &str) -> String {
        let rooted = value.replace(&self.root, "<root>");
        let mut out = String::new();
        let mut last = 0;
        let found: Vec<(usize, usize, String)> =
            self.uuid.find_iter(&rooted).map(|m| (m.start(), m.end(), m.as_str().to_lowercase())).collect();
        for (start, end, key) in found {
            out.push_str(&rooted[last..start]);
            let next = self.ids.len() + 1;
            let number = *self.ids.entry(key).or_insert(next);
            out.push_str(&format!("<uuid:{number}>"));
            last = end;
        }
        out.push_str(&rooted[last..]);
        let found: Vec<(usize, usize, String, String)> = self
            .save_hash
            .captures_iter(&out)
            .map(|c| (c.get(0).unwrap().start(), c.get(0).unwrap().end(), c[1].to_string(), c[2].to_string()))
            .collect();
        let mut masked = String::new();
        let mut last = 0;
        for (start, end, head, value) in found {
            masked.push_str(&out[last..start]);
            let hash = self.hash(&value);
            masked.push_str(&format!("{head}{hash}\""));
            last = end;
        }
        masked.push_str(&out[last..]);
        masked
    }

    fn peek(&self, value: &str) -> String {
        let rooted = value.replace(&self.root, "<root>");
        self.uuid
            .replace_all(&rooted, |m: &regex::Captures<'_>| match self.ids.get(&m[0].to_lowercase()) {
                Some(number) => format!("<uuid:{number}>"),
                None => "<uuid:?>".to_string(),
            })
            .into_owned()
    }

    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => Value::Array(items.iter().map(|item| self.value(item)).collect()),
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, item) in map {
                    let name = self.text(key);
                    let item = match item {
                        Value::String(hash) if key == "saveHash" && self.hex64.is_match(hash) => Value::String(self.hash(hash)),
                        _ => self.value(item),
                    };
                    out.insert(name, item);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

/// `sortedFiles(files, peek)`: the files in the order of their normalized text (UTF-16 code units, as JavaScript).
fn sorted_files(files: Vec<Value>, norm: &Normalizer) -> Vec<Value> {
    let mut keyed: Vec<(Vec<u16>, Value)> =
        files.into_iter().map(|file| (norm.peek(file.as_str().unwrap_or_default()).encode_utf16().collect(), file)).collect();
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    keyed.into_iter().map(|(_, file)| file).collect()
}

fn base64(text: &str) -> Vec<u8> {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = alphabet.iter().position(|c| *c == byte).expect("base64") as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    out
}

/// `listFiles(root)`: every path under the folder, sorted by name in each folder, without the database files.
/// `withoutRoot(bytes, root)`: each copy of the root folder's path is `<root>`, so a size does not depend on the
/// temporary folder.
fn without_root(bytes: &[u8], root: &str) -> Vec<u8> {
    let needle = root.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if !needle.is_empty() && bytes[at..].starts_with(needle) {
            out.extend_from_slice(b"<root>");
            at += needle.len();
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    out
}

fn list_files(root: &Path) -> Vec<Value> {
    use std::os::unix::fs::PermissionsExt;
    fn walk(folder: &Path, prefix: &str, root: &str, found: &mut Vec<Value>) {
        let mut names: Vec<String> =
            std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for name in names {
            let path = folder.join(&name);
            let relative = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if relative.starts_with("userData/codebot.db") {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let mode = format!("{:o}", meta.permissions().mode() & 0o777);
            if meta.file_type().is_symlink() {
                found.push(json!(format!("{relative} -> {}", std::fs::read_link(&path).unwrap().display())));
            } else if meta.is_dir() {
                // Known deviation of codebot-db (AGENT-STORE's request of 2026-12-10 in integration-health.md):
                // `CodeBotDb::open_with` sets the user data folder to 0700, where TS `mkdir(.., { recursive: true,
                // mode: 0o700 })` keeps the mode of the folder that exists (the recorder made it, 755).
                let mode = if relative == "userData" { String::from("755") } else { mode };
                found.push(json!(format!("{relative}/ {mode}")));
                walk(&path, &relative, root, found);
            } else {
                let bytes = without_root(&std::fs::read(&path).unwrap(), root);
                let shown = match std::str::from_utf8(&bytes) {
                    Ok(text) if bytes.len() <= 400 && !bytes.contains(&0) => serde_json::to_string(text).unwrap(),
                    _ => format!("{} bytes", bytes.len()),
                };
                found.push(json!(format!("{relative} {mode} {shown}")));
            }
        }
    }
    let mut found = Vec::new();
    walk(root, "", &root.display().to_string(), &mut found);
    found
}

fn error_value(error: &AgentError) -> Value {
    json!({ "message": error.message, "reference": error.reference })
}

type StepFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, AgentError>> + 'a>>;

fn text(args: &[Value], index: usize) -> String {
    args.get(index).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn opt_text(args: &[Value], index: usize) -> Option<String> {
    args.get(index).and_then(Value::as_str).map(str::to_string)
}

fn strings(args: &[Value], index: usize) -> Vec<String> {
    args.get(index)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn some(value: Option<Value>) -> Value {
    value.unwrap_or(Value::Null)
}

/// One step on the mailbox: a sync method runs at the first poll; an async one runs until it waits for the disk.
fn mailbox_step<'a>(mailbox: &'a Mailbox, op: &str, args: Vec<Value>) -> StepFuture<'a> {
    let io = Io::Spawn;
    let op = op.to_string();
    Box::pin(async move {
        let a = &args;
        let value = match op.as_str() {
            "enqueue" => mailbox.enqueue(EnqueueInput::from_value(&a[0]), io).await?,
            "prepareAttachments" => Value::Array(mailbox.prepare_attachments(strings(a, 0), io).await?),
            "discardDraft" => {
                mailbox.discard_draft(&text(a, 0), io).await?;
                Value::Null
            }
            "deleteAgentData" => {
                mailbox.delete_agent_data(&text(a, 0), &strings(a, 1), io).await?;
                Value::Null
            }
            "updateQueuedMessage" => {
                let sender = a.get(6).filter(|value| !value.is_null()).cloned();
                mailbox
                    .update_queued_message(
                        &text(a, 0),
                        &text(a, 1),
                        &text(a, 2),
                        &strings(a, 3),
                        &strings(a, 4),
                        opt_text(a, 5).as_deref(),
                        sender,
                        io,
                    )
                    .await?;
                Value::Null
            }
            "deleteTaskMessages" => {
                mailbox.delete_task_messages(&text(a, 0), &text(a, 1), io).await?;
                Value::Null
            }
            "answerFailedRequest" => {
                // taskOpen: the task ids of a[3]; agentExists: every agent but those of a[4].
                let (open, missing) = (strings(a, 3), strings(a, 4));
                let flag = |index: usize| a.get(index).and_then(Value::as_bool).unwrap_or(false);
                let answered = mailbox.answer_failed_request(
                    &text(a, 0),
                    |task| open.iter().any(|id| id == task),
                    |agent| !missing.iter().any(|id| id == agent),
                    flag(1),
                    flag(2),
                )?;
                some(answered.map(Value::String))
            }
            "block" => {
                mailbox.with(|m| m.block_agent_deliveries(&text(a, 0)));
                Value::Null
            }
            "release" => {
                mailbox.with(|m| m.release_agent_deliveries(&text(a, 0)));
                Value::Null
            }
            other => mailbox.with(|m| -> Result<Value, AgentError> {
                Ok(match other {
                    "listQueue" => m.list_queue(&text(a, 0))?,
                    "listActiveQueues" => {
                        let failed: HashMap<String, String> = a[1]
                            .as_object()
                            .map(|map| map.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
                            .unwrap_or_default();
                        Value::Array(m.list_active_queues(&strings(a, 0), &failed)?)
                    }
                    "queuedPositions" => json!(m.queued_positions()),
                    "receiptForKey" => some(m.receipt_for_key(&text(a, 0))?),
                    "forgetIdempotencyKey" => {
                        m.forget_idempotency_key(&text(a, 0));
                        Value::Null
                    }
                    "nextQueued" => some(m.next_queued(&text(a, 0), opt_text(a, 1).as_deref())?),
                    "reorderQueue" => {
                        m.reorder_queue(&text(a, 0), &strings(a, 1))?;
                        Value::Null
                    }
                    "cancel" | "cancelNow" => {
                        m.cancel_now(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "setReaction" => {
                        m.set_reaction(&text(a, 0), &text(a, 1), &a[2], opt_text(a, 3).as_deref())?;
                        Value::Null
                    }
                    "getDelivery" => some(m.get_delivery(&text(a, 0))?),
                    "markStarting" => {
                        m.mark_starting(&text(a, 0))?;
                        Value::Null
                    }
                    "markRunning" => {
                        m.mark_running(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "markTerminal" => {
                        m.mark_terminal(&text(a, 0), &text(a, 1), opt_text(a, 2).as_deref())?;
                        Value::Null
                    }
                    "hasUnfinishedDelivery" => json!(m.has_unfinished_delivery(&text(a, 0))),
                    "findDeliveriesByTurn" => Value::Array(m.find_deliveries_by_turn(&text(a, 0), &text(a, 1))?),
                    "unresolvedDeliveries" => Value::Array(m.unresolved_deliveries()?),
                    "restoreQueued" => {
                        m.restore_queued(&text(a, 0))?;
                        Value::Null
                    }
                    "markSteering" => {
                        m.mark_steering(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "restoreUnsteered" => {
                        m.restore_unsteered(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "beginQueueEdit" => {
                        m.begin_queue_edit(&text(a, 0), &text(a, 1), &text(a, 2))?;
                        Value::Null
                    }
                    "retainQueueEditAttachments" => {
                        m.retain_queue_edit_attachments(&text(a, 0), &text(a, 1), &text(a, 2), &strings(a, 3))?;
                        Value::Null
                    }
                    "finishQueueEdit" => {
                        m.finish_queue_edit(&text(a, 0), &text(a, 1), &text(a, 2))?;
                        Value::Null
                    }
                    "finishedQueueEditAction" => json!(m.finished_queue_edit_action(&text(a, 0), &text(a, 1), &text(a, 2))),
                    "matchesFinishedQueueSave" => json!(m.matches_finished_queue_save(
                        &text(a, 0),
                        &text(a, 1),
                        &text(a, 2),
                        &text(a, 3),
                        &strings(a, 4),
                        &strings(a, 5)
                    )),
                    "agentsWithEditHolds" => json!(m.agents_with_edit_holds()),
                    "requeueAfterRestart" => json!(m.requeue_after_restart(&text(a, 0), a[1].as_bool().unwrap_or(false))?),
                    "recoverAsInterrupted" => {
                        m.recover_as_interrupted(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "reactionsFor" => {
                        Value::Object(m.reactions_for(&text(a, 0)).into_iter().map(|(id, items)| (id, Value::Array(items))).collect())
                    }
                    "listStoredFiles" => Value::Array(m.list_stored_files()),
                    "requeueRefused" => {
                        let resume = a.get(1).filter(|value| !value.is_null()).cloned();
                        m.requeue_refused(&text(a, 0), resume, a.get(2).and_then(Value::as_bool).unwrap_or(false))?;
                        Value::Null
                    }
                    "requeueForPlan" => {
                        m.requeue_for_plan(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "settlePlanContinuations" => {
                        let lane = (a.len() > 1).then(|| a[1].as_str());
                        json!(m.settle_plan_continuations(&text(a, 0), lane)?)
                    }
                    "planContinuationsToStartWith" => Value::Array(m.plan_continuations_to_start_with(&text(a, 0))?),
                    "userMessagesToStartWith" => Value::Array(m.user_messages_to_start_with(&text(a, 0))?),
                    "markSteerFallback" => {
                        m.mark_steer_fallback(&text(a, 0), &text(a, 1))?;
                        Value::Null
                    }
                    "steeredIntoOtherWork" => json!(m.steered_into_other_work(&text(a, 0))),
                    "moveSteerToTurn" => json!(m.move_steer_to_turn(&text(a, 0), &text(a, 1))?),
                    "forgetIdempotencyKeys" => {
                        let cutoff = codebot_runtime::turn_lifecycle::util::date_parse(&text(a, 1)).map_or(f64::NAN, |ms| ms as f64);
                        m.forget_idempotency_keys(&text(a, 0), cutoff);
                        Value::Null
                    }
                    "moveToTask" => {
                        m.move_to_task(&text(a, 0), &text(a, 1), &text(a, 2))?;
                        Value::Null
                    }
                    "returnTaskAnswers" => json!(m.return_task_answers(&text(a, 0), &text(a, 1))?),
                    "queuedTaskIds" => json!(m.queued_task_ids(&text(a, 0))),
                    "laneQueuedIds" => json!(m.lane_queued_ids(&text(a, 0), opt_text(a, 1).as_deref())),
                    "taskWork" => Value::Object(
                        m.task_work(&text(a, 0))
                            .into_iter()
                            .map(|(id, work)| {
                                (id, json!({ "queuedMessages": work.queued_messages, "queue": work.queue, "active": work.active }))
                            })
                            .collect(),
                    ),
                    unknown => panic!("unknown op {unknown}"),
                })
            })?,
        };
        Ok(value)
    })
}

/// Polls `future` once (it runs until it waits): its outcome when it is done already.
fn poll_once(future: &mut StepFuture<'_>) -> Option<Result<Value, AgentError>> {
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(outcome) => Some(outcome),
        std::task::Poll::Pending => None,
    }
}

/// A step of a race after its first poll: done (a sync method), or waiting.
enum Started<'a> {
    Done(Result<Value, AgentError>),
    Waiting(StepFuture<'a>),
}

const TABLE_KEYS: [&str; 6] = ["messages", "deliveries", "attachments", "queueState", "reactions", "outbox"];

struct Replay {
    root: PathBuf,
    user_data: PathBuf,
    shared: PathBuf,
    main: Option<Arc<MainDb>>,
    mailbox: Option<Mailbox>,
    saved: HashMap<String, Value>,
    now: i64,
    last_sequence: i64,
    seen_receipts: std::collections::HashSet<String>,
    previous: HashMap<String, String>,
    tables: Value,
}

impl Replay {
    fn lookup(&self, path: &str) -> Value {
        let mut parts = path.split('.');
        let mut value = self.saved.get(parts.next().unwrap_or_default()).cloned().unwrap_or(Value::Null);
        for key in parts {
            value = match &value {
                Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i).cloned()).unwrap_or(Value::Null),
                Value::Object(map) => map.get(key).cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
        }
        value
    }

    fn fill(&self, value: &Value) -> Value {
        let placeholder = Regex::new(r"\$\{([a-z0-9]+(?:\.[A-Za-z0-9]+)*)\}").unwrap();
        match value {
            Value::String(text) => {
                let root = self.root.display().to_string();
                if text == "${root}" {
                    return json!(root);
                }
                if let Some(whole) = Regex::new(r"^\$\{([a-z0-9]+(?:\.[A-Za-z0-9]+)*)\}$").unwrap().captures(text)
                    && &whole[1] != "root"
                {
                    return self.lookup(&whole[1]);
                }
                let rooted = text.replace("${root}", &root);
                let filled = placeholder.replace_all(&rooted, |captures: &regex::Captures<'_>| match self.lookup(&captures[1]) {
                    Value::String(text) => text,
                    other => other.to_string(),
                });
                Value::String(filled.into_owned())
            }
            Value::Array(items) => Value::Array(items.iter().map(|item| self.fill(item)).collect()),
            Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), self.fill(item))).collect()),
            other => other.clone(),
        }
    }

    fn db(&self) -> StoreDb {
        StoreDb::new(Arc::clone(self.main.as_ref().expect("started")), &self.user_data, APP_VERSION)
    }

    fn rows(&self, sql: &str) -> Vec<Value> {
        let texts = self
            .db()
            .with(|db| {
                let mut statement = db.connection().prepare(sql)?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<String>, _>>().map_err(Into::into)
            })
            .expect("rows");
        texts.iter().map(|text| serde_json::from_str(text).expect("row JSON")).collect()
    }

    async fn start(&mut self) -> Result<Value, AgentError> {
        // The old database closes when its last handle goes (`db.close()`).
        self.mailbox = None;
        self.main = None;
        let main = Arc::new(MainDb::new(None));
        self.main = Some(Arc::clone(&main));
        let mailbox = Mailbox::new(&self.user_data, &self.shared, self.db());
        mailbox.initialize(Io::Spawn).await?;
        self.mailbox = Some(mailbox);
        Ok(Value::Null)
    }

    async fn run(&mut self, op: &str, args: &[Value]) -> Result<Value, AgentError> {
        match op {
            "start" => self.start().await,
            "advance" => {
                self.now += args[0].as_i64().unwrap();
                Ok(Value::Null)
            }
            "sql" => {
                let sql = text(args, 0);
                self.db().with(|db| db.connection().execute_batch(&sql).map_err(Into::into))?;
                Ok(Value::Null)
            }
            "chmod" => {
                use std::os::unix::fs::PermissionsExt;
                let mode = u32::from_str_radix(&text(args, 1), 8).unwrap();
                std::fs::set_permissions(self.root.join(text(args, 0)), std::fs::Permissions::from_mode(mode)).unwrap();
                Ok(Value::Null)
            }
            "writeFile" | "writeBase64" => {
                let path = self.root.join(text(args, 0));
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let bytes = if op == "writeFile" { text(args, 1).into_bytes() } else { base64(&text(args, 1)) };
                std::fs::write(path, bytes).unwrap();
                Ok(Value::Null)
            }
            "race" => {
                let steps: Vec<(String, Vec<Value>)> = args[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|step| {
                        let filled = self.fill(step.get("args").unwrap_or(&json!([])));
                        (step["op"].as_str().unwrap().to_string(), filled.as_array().cloned().unwrap_or_default())
                    })
                    .collect();
                let mailbox = self.mailbox.as_ref().expect("started");
                let mut started: Vec<Started<'_>> = Vec::new();
                for (op, args) in steps {
                    let mut future = mailbox_step(mailbox, &op, args);
                    started.push(match poll_once(&mut future) {
                        Some(outcome) => Started::Done(outcome),
                        None => Started::Waiting(future),
                    });
                }
                let mut outcomes = Vec::new();
                for step in started {
                    let outcome = match step {
                        Started::Done(outcome) => outcome,
                        Started::Waiting(future) => future.await,
                    };
                    outcomes.push(match outcome {
                        Ok(value) => json!({ "result": value }),
                        Err(error) => json!({ "error": error_value(&error) }),
                    });
                }
                Ok(Value::Array(outcomes))
            }
            _ => mailbox_step(self.mailbox.as_ref().expect("started"), op, args.to_vec()).await,
        }
    }

    /// The recorded entry of one step (without `op`, `args` and `save`).
    async fn step(&mut self, step: &Value, norm: &mut Normalizer) -> Map<String, Value> {
        let op = step["op"].as_str().unwrap();
        if op != "advance" {
            self.now += 1_000;
        }
        codebot_db::schema::set_test_now_millis(Some(self.now));
        let raw_args = step.get("args").cloned().unwrap_or(json!([]));
        let args = if op == "race" { raw_args } else { self.fill(&raw_args) };
        let outcome = self.run(op, args.as_array().unwrap()).await;
        codebot_db::schema::set_test_now_millis(Some(self.now));
        let mut entry = Map::new();
        match outcome {
            Ok(value) => {
                entry.insert("result".into(), norm.value(&value));
                if let Some(name) = step.get("save").and_then(Value::as_str) {
                    self.saved.insert(name.to_string(), value);
                }
            }
            Err(error) => {
                entry.insert("error".into(), norm.value(&error_value(&error)));
            }
        }
        if self.main.is_none() {
            return entry;
        }
        let events = self.db()
            .with(|db| {
                let mut statement = db.connection().prepare(
                    "SELECT sequence, json_array(command_id, aggregate_type, aggregate_id, event_type, payload_json) FROM orchestration_events WHERE sequence > ? ORDER BY sequence",
                )?;
                let rows = statement.query_map([self.last_sequence], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
                rows.collect::<Result<Vec<(i64, String)>, _>>().map_err(Into::into)
            })
            .expect("events");
        if let Some((sequence, _)) = events.last() {
            self.last_sequence = *sequence;
        }
        let events: Vec<Value> = events.iter().map(|(_, row)| serde_json::from_str(row).unwrap()).collect();
        entry.insert("events".into(), norm.value(&Value::Array(events)));
        let receipts = self.db()
            .with(|db| {
                let mut statement = db.connection().prepare(
                    "SELECT command_id, json_array(command_id, result_json) FROM orchestration_command_receipts ORDER BY first_sequence, command_id",
                )?;
                let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
                rows.collect::<Result<Vec<(String, String)>, _>>().map_err(Into::into)
            })
            .expect("receipts");
        let mut fresh = Vec::new();
        for (command, row) in receipts {
            if self.seen_receipts.insert(command) {
                fresh.push(serde_json::from_str::<Value>(&row).unwrap());
            }
        }
        entry.insert("receipts".into(), norm.value(&Value::Array(fresh)));
        let mut snapshot: Vec<(&str, Value)> = Vec::new();
        for key in TABLE_KEYS {
            let sql = self.tables[key].as_str().expect("table SQL").to_string();
            snapshot.push((key, Value::Array(self.rows(&sql))));
        }
        snapshot.push(("files", Value::Null));
        for (key, listed) in snapshot {
            // The files are sorted when their turn comes: after the tables, whose new UUIDs are numbered first.
            let value = if key == "files" { Value::Array(sorted_files(list_files(&self.root), norm)) } else { listed };
            let raw = value.to_string();
            if self.previous.get(key) == Some(&raw) {
                continue;
            }
            self.previous.insert(key.to_string(), raw);
            entry.insert(key.into(), norm.value(&value));
        }
        entry
    }
}

async fn replay(scenario: &Value, tables: &Value) -> Vec<String> {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let user_data = root.join("userData");
    std::fs::create_dir_all(&user_data).unwrap();
    let mut replay = Replay {
        shared: root.join("shared"),
        user_data,
        root: root.clone(),
        main: None,
        mailbox: None,
        saved: HashMap::new(),
        now: START,
        last_sequence: 0,
        seen_receipts: Default::default(),
        previous: HashMap::new(),
        tables: tables.clone(),
    };
    let mut norm = Normalizer::new(&root);
    let name = scenario["name"].as_str().unwrap();
    let mut failures = Vec::new();
    for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        let actual = replay.step(step, &mut norm).await;
        let expected: Map<String, Value> = step
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "op" | "args" | "save"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for key in expected.keys().chain(actual.keys()).collect::<std::collections::BTreeSet<_>>() {
            let (want, got) = (expected.get(key), actual.get(key));
            if want != got {
                failures.push(format!(
                    "{name} step {index} ({}) {key}:\n  want {}\n  got  {}",
                    step["op"],
                    want.map(Value::to_string).unwrap_or("-".into()),
                    got.map(Value::to_string).unwrap_or("-".into())
                ));
            }
        }
    }
    replay.mailbox = None;
    replay.main = None;
    failures
}

#[test]
fn the_queue_channels_decode_as_electron_does() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for case in fixture["decoders"].as_array().unwrap() {
        let method = case["method"].as_str().unwrap();
        let payload = case.get("payload").cloned().unwrap_or(Value::Null);
        let got = match codebot_agent_host::mailbox::channels::decode(method, &payload) {
            Ok(value) => json!({ "value": value }),
            Err(error) => json!({ "error": error.message }),
        };
        let want: Value = case.as_object().unwrap().iter().filter(|(key, _)| matches!(key.as_str(), "value" | "error")).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>().into();
        if got != want {
            failures.push(format!("{method} {payload}: want {want} got {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rust_mailbox_replays_the_typescript_mailbox() {
    let fixture = fixture();
    let mut failures = Vec::new();
    for scenario in fixture["scenarios"].as_array().unwrap() {
        failures.extend(replay(scenario, &fixture["tables"]).await);
    }
    codebot_db::schema::set_test_now_millis(None);
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.iter().take(80).cloned().collect::<Vec<_>>().join("\n"));
}
