//! The `services:*` request methods. Each takes the JSON params and returns the JSON result or a `ServiceError`.
//! `services-probe` serves them over stdin/stdout, and `tests/conformance/fixtures/svc-*.json` replay through `call`.
//!
//! "Scenario" methods (`*.scenario`, `*.store`, ...) build a scratch folder from `files` (relative path to text or
//! `{"b64": ...}`; `links` makes symlinks on unix), run a list of `ops`, and report each op's result plus the tree
//! left on disk. This is how file based behaviour is compared with the recorded TypeScript output.
use crate::bitwarden::{self, BitwardenService, BwCli, BwRunner, RunError};
use crate::connectors::{BitwardenRecord, ConnectorKind, ConnectorStore, GitHubRecord, OnePasswordRecord};
use crate::custom_agents::{self as agents, CustomAgentStore, EnvInput, SaveInput};
use crate::model_servers as models;
use crate::skill_install;
use crate::skill_state as skills;
use crate::{FakeCipher, METHOD_NOT_FOUND, ServiceError};
use base64::Engine;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const METHODS: &[&str] = &[
    "services:skills.learning",
    "services:skills.managedSync",
    "services:skills.managedList",
    "services:skills.localLibrary",
    "services:skills.installState",
    "services:agents.parseSave",
    "services:agents.parseDelete",
    "services:agents.parseCheck",
    "services:agents.commandForm",
    "services:agents.assertArgs",
    "services:agents.assertWindowsScript",
    "services:agents.store",
    "services:bw.scenario",
    "services:bw.serverAddress",
    "services:bw.itemMatches",
    "services:models.prometheus",
    "services:models.gpu",
    "services:models.parseModelList",
    "services:models.parsers",
    "services:models.measure",
    "services:models.hostScan",
    "services:connectors.githubConfig",
    "services:connectors.store",
];

fn invalid(text: impl Into<String>) -> ServiceError {
    ServiceError::invalid(text)
}

fn field<'a>(params: &'a Value, name: &str) -> Result<&'a Value, ServiceError> {
    params.get(name).ok_or_else(|| invalid(format!("Missing parameter {name}.")))
}

fn str_field<'a>(params: &'a Value, name: &str) -> Result<&'a str, ServiceError> {
    field(params, name)?.as_str().ok_or_else(|| invalid(format!("Parameter {name} must be text.")))
}

fn opt_str<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Value::as_str)
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|l| l.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

// ---- scratch folders --------------------------------------------------------------------------------------

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(files: Option<&Value>, links: Option<&Value>) -> Result<Self, ServiceError> {
        let root = std::env::temp_dir().join(format!("codebot-services-{}", uuid::Uuid::new_v4()));
        let root = {
            std::fs::create_dir_all(&root)?;
            std::fs::canonicalize(&root)?
        };
        let scratch = Self { root };
        if let Some(Value::Object(map)) = files {
            for (name, content) in map {
                let path = scratch.root.join(name);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                match content {
                    Value::String(text) => std::fs::write(&path, text)?,
                    Value::Object(o) if o.get("dir") == Some(&Value::Bool(true)) => std::fs::create_dir_all(&path)?,
                    Value::Object(o) => {
                        let b64 = o.get("b64").and_then(Value::as_str).ok_or_else(|| invalid("Bad file entry."))?;
                        std::fs::write(&path, base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| invalid("Bad base64."))?)?;
                        #[cfg(unix)]
                        if o.get("exec") == Some(&Value::Bool(true)) {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
                        }
                    }
                    _ => return Err(invalid("Bad file entry.")),
                }
            }
        }
        #[cfg(unix)]
        if let Some(Value::Object(map)) = links {
            for (name, target) in map {
                let path = scratch.root.join(name);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let target = target.as_str().unwrap_or_default().replace("${ROOT}", &scratch.root.to_string_lossy());
                std::os::unix::fs::symlink(target, path)?;
            }
        }
        let _ = links;
        Ok(scratch)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Replaces the scratch path in text with `${ROOT}` so results do not hold the random folder.
    fn scrub(&self, text: &str) -> String {
        text.replace(&*self.root.to_string_lossy(), "${ROOT}")
    }

    fn relative(&self, path: &str) -> String {
        path.strip_prefix(&*self.root.to_string_lossy()).map(|p| p.trim_start_matches(['/', '\\']).to_owned()).unwrap_or_else(|| path.to_owned())
    }

    /// Every file and folder under the root: folders end with `/` and map to "", text files to their text,
    /// zip and binary files to `sha256:<hex>`.
    fn tree(&self) -> Value {
        self.tree_with(false)
    }

    /// With `zip_contents`, a zip maps to a hash of its unpacked files (names, content hashes, executable bits)
    /// instead of its bytes, because two zip writers never produce the same bytes.
    fn tree_with(&self, zip_contents: bool) -> Value {
        let mut out = Map::new();
        fn zip_digest(bytes: &[u8]) -> Option<String> {
            let archive = codebot_catalog::skills::read_skill_archive(bytes).ok()?;
            let listing: Vec<String> = archive
                .files
                .iter()
                .map(|(name, data)| format!("{name}|{:x}|{}", Sha256::digest(data), u8::from(archive.executable.contains(name))))
                .collect();
            Some(format!("zip:{:x}", Sha256::digest(listing.join("\n").as_bytes())))
        }
        fn walk(dir: &Path, root: &Path, zip_contents: bool, out: &mut Map<String, Value>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir).map(|r| r.filter_map(Result::ok).collect()).unwrap_or_default();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let path = entry.path();
                let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                if meta.file_type().is_symlink() {
                    out.insert(name, Value::String("<link>".into()));
                } else if meta.is_dir() {
                    out.insert(format!("{name}/"), Value::String(String::new()));
                    walk(&path, root, zip_contents, out);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    let text = String::from_utf8(bytes.clone()).ok().filter(|_| !name.ends_with(".zip"));
                    let zipped = if zip_contents && name.ends_with(".zip") { zip_digest(&bytes) } else { None };
                    out.insert(
                        name,
                        Value::String(
                            zipped.or(text).unwrap_or_else(|| format!("sha256:{}", Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>())),
                        ),
                    );
                }
            }
        }
        walk(&self.root, &self.root, zip_contents, &mut out);
        Value::Object(out)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `{"error": "..."}` for a failed op, `{"ok": value}` otherwise: the comparable shape of one op.
fn op_result(result: Result<Value, ServiceError>, scratch: &Scratch) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": scratch.scrub(&error.message) }),
    }
}

fn ops_of(params: &Value) -> Vec<Value> {
    params.get("ops").and_then(Value::as_array).cloned().unwrap_or_default()
}

// ---- skills -----------------------------------------------------------------------------------------------

fn skills_learning(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let path = scratch.path("pref.json");
    let results: Vec<Value> = ops_of(params)
        .iter()
        .map(|op| {
            let result = match op["op"].as_str() {
                Some("load") => skills::load_learning_mode(&path).map(Value::String),
                Some("set") => skills::set_learning_mode(&path, op["mode"].as_str().unwrap_or_default()).map(Value::String),
                _ => Err(invalid("Unknown op.")),
            };
            op_result(result, &scratch)
        })
        .collect();
    Ok(json!({ "results": results, "tree": scratch.tree() }))
}

fn skills_managed_sync(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let slug = str_field(params, "slug")?;
    let content = skills::read_managed_content(&scratch.path("source.md"), slug).map_err(|e| ServiceError::failed(scratch.scrub(&e.message)));
    let content = match content {
        Ok(c) => c,
        Err(_) => {
            let runs = params.get("runs").and_then(Value::as_u64).unwrap_or(1);
            let outcomes: Vec<Value> = (0..runs).map(|_| json!({ "workspaceFailure": true })).collect();
            return Ok(json!({ "outcomes": outcomes, "tree": scratch.tree() }));
        }
    };
    let workspace = scratch.path(opt_str(params, "workspace").unwrap_or("ws"));
    // Each op syncs again, like the app does on every agent start.
    let runs = params.get("runs").and_then(Value::as_u64).unwrap_or(1);
    let mut outcomes = Vec::new();
    for _ in 0..runs {
        outcomes.push(match skills::sync_targets(&workspace, &content, slug) {
            Ok(o) => json!({
                "collisions": o.collisions.iter().map(|c| scratch.relative(c)).collect::<Vec<_>>(),
                "failures": o.failures.iter().map(|(t, _)| scratch.relative(t)).collect::<Vec<_>>(),
            }),
            Err(_) => json!({ "workspaceFailure": true }),
        });
    }
    Ok(json!({ "outcomes": outcomes, "tree": scratch.tree() }))
}

fn skills_managed_list(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let workspace = scratch.path(opt_str(params, "workspace").unwrap_or("ws"));
    let reads = string_list(params.get("reads"));
    Ok(match skills::list_managed_for_chat(&workspace, &reads) {
        Ok(list) => json!({ "skills": list }),
        Err(_) => json!({ "workspaceFailure": true }),
    })
}

/// The comparable form of a skill detail: the file time is replaced.
fn normalize_detail(value: &mut Value, bundle_hash: bool) {
    match value {
        Value::Object(map) => {
            if map.contains_key("updatedAt") {
                map.insert("updatedAt".into(), Value::String("<time>".into()));
            }
            if bundle_hash && map.contains_key("bundleSha256") {
                map.insert("bundleSha256".into(), Value::String("<sha>".into()));
            }
            map.values_mut().for_each(|v| normalize_detail(v, bundle_hash));
        }
        Value::Array(list) => list.iter_mut().for_each(|v| normalize_detail(v, bundle_hash)),
        _ => {}
    }
}

fn skills_local_library(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let library = skills::LocalSkillLibrary::new(scratch.path("library"));
    let zip_contents = params.get("zipContents").and_then(Value::as_bool).unwrap_or(false);
    let workspace = scratch.path(opt_str(params, "workspace").unwrap_or("ws"));
    // The one agent of this scenario; an op naming another agent finds none.
    let workspace_of = |op: &Value| (op["agent"].as_str().unwrap_or("agent-1") == "agent-1").then(|| workspace.clone());
    let bytes = |op: &Value| {
        base64::engine::general_purpose::STANDARD.decode(op["b64"].as_str().unwrap_or_default()).map_err(|_| invalid("Bad base64."))
    };
    let results: Vec<Value> = ops_of(params)
        .iter()
        .map(|op| {
            let id = op["id"].as_str().unwrap_or_default();
            let result = match op["op"].as_str() {
                Some("list") => library.list_with_unreadable(),
                Some("get") => library.get(id, op["revision"].as_i64()),
                Some("revisions") => library.revisions(id).map(|r| json!(r)),
                Some("create") => bytes(op).and_then(|b| library.create_from_bundle(&b, op["newId"].as_str().map(str::to_owned))),
                Some("revise") => bytes(op).and_then(|b| library.revise_from_bundle(id, op["expected"].as_i64().unwrap_or(0), &b)),
                Some("createSource") => {
                    library.create_from_source(workspace_of(op).as_deref(), op["source"].as_str().unwrap_or_default(), op["newId"].as_str().map(str::to_owned))
                }
                Some("reviseSource") => {
                    library.revise_from_source(workspace_of(op).as_deref(), id, op["expected"].as_i64().unwrap_or(0), op["source"].as_str().unwrap_or_default())
                }
                Some("withdraw") => library.withdraw(id, op["revision"].as_i64().unwrap_or(0)).map(|()| Value::Null),
                Some("bundleSha") => library
                    .bundle(id, op["revision"].as_i64().unwrap_or(0))
                    .map(|b| Value::String(Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect())),
                _ => Err(invalid("Unknown op.")),
            };
            let mut shown = op_result(result, &scratch);
            normalize_detail(&mut shown, zip_contents);
            shown
        })
        .collect();
    Ok(json!({ "results": results, "tree": scratch.tree_with(zip_contents) }))
}

/// `SkillMarketplaceService` install tracking over a lock file: `list` (listInstalled), `lockedIds`, `revision`, `packFolders`.
fn skills_install_state(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let workspace = scratch.path(opt_str(params, "workspace").unwrap_or("ws"));
    let provider = codebot_catalog::skills::FolderProvider {
        reads: string_list(params.get("reads")),
        cli_name: opt_str(params, "cliName").unwrap_or_default().to_owned(),
        all_folders: string_list(params.get("allFolders")),
    };
    let known = params.get("available").and_then(Value::as_object).cloned().unwrap_or_default();
    // Local skills ask the local library for their newest revision; GitHub skills are never asked (TypeScript:
    // no GitHub reader here); the others ask the catalog, which `available` stands in for.
    let library = skills::LocalSkillLibrary::new(scratch.path("library"));
    let available = |id: &str| {
        if id.starts_with("local-skill-") {
            return library.get(id, None).ok().and_then(|d| d["version"].as_f64());
        }
        if id.starts_with("github:") {
            return None;
        }
        known.get(id).and_then(Value::as_f64)
    };
    let results: Vec<Value> = ops_of(params)
        .iter()
        .map(|op| {
            let result = match op["op"].as_str() {
                Some("list") => skill_install::list_installed(&workspace, &provider, &available).map(Value::Array),
                Some("lockedIds") => skill_install::read_lock(&workspace).map(|l| json!(l.skills.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>())),
                Some("revision") => skill_install::read_lock(&workspace).map(|l| {
                    let id = op["skillId"].as_str().unwrap_or_default();
                    l.skills.iter().find(|(k, _)| k == id).map_or(Value::Null, |(_, e)| Value::Number(e.version.clone()))
                }),
                Some("packFolders") => skill_install::read_pack_folders(&workspace).map(|m| json!(m)),
                _ => Err(invalid("Unknown op.")),
            };
            op_result(result, &scratch)
        })
        .collect();
    Ok(json!({ "results": results, "tree": scratch.tree() }))
}

// ---- custom agents ------------------------------------------------------------------------------------------

fn unit(result: Result<Value, ServiceError>) -> Result<Value, ServiceError> {
    // Errors are part of the comparable outcome of the parse methods: pass them through as errors.
    result
}

fn save_input_json(input: &SaveInput) -> Value {
    serde_json::to_value(input).expect("serializable")
}

fn input_of(value: &Value) -> Result<SaveInput, ServiceError> {
    agents::parse_save(value, "darwin")
}

fn agents_store(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let can_persist = params.get("canPersist").and_then(Value::as_bool).unwrap_or(true);
    let known = params.get("known").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut store = CustomAgentStore::new(scratch.path("custom-agents.json"), Box::new(FakeCipher { persist: can_persist }), agents::map_resolver(known));
    let results: Vec<Value> = ops_of(params)
        .iter()
        .map(|op| {
            let result = (|| -> Result<Value, ServiceError> {
                match op["op"].as_str() {
                    Some("load") => store.load().map(|()| Value::Null),
                    Some("list") => Ok(Value::Array(store.list())),
                    Some("configs") => Ok(Value::Array(store.configs())),
                    Some("save") => store.save(&input_of(&op["input"])?).map(|()| Value::Null),
                    Some("remove") => store.remove(op["id"].as_str().unwrap_or_default()).map(|()| Value::Null),
                    Some("checkEnv") => {
                        let env: Vec<EnvInput> = serde_json::from_value(op["env"].clone()).map_err(|e| invalid(e.to_string()))?;
                        store.check_env(&env, op["saved"].as_str()).map(|m| Value::Object(m.into_iter().map(|(k, v)| (k, Value::String(v))).collect()))
                    }
                    Some("changesSave") => agents::changes_save(&mut store, &input_of(&op["input"])?).map(Value::Array),
                    Some("changesSaveIfUnchanged") => {
                        agents::changes_save_if_unchanged(&mut store, &input_of(&op["input"])?, op.get("expected").filter(|v| !v.is_null())).map(Value::Array)
                    }
                    Some("changesRemove") => agents::changes_remove(&mut store, op["id"].as_str().unwrap_or_default()).map(Value::Array),
                    _ => Err(invalid("Unknown op.")),
                }
            })();
            op_result(result, &scratch)
        })
        .collect();
    let _ = save_input_json;
    Ok(json!({ "results": results, "tree": scratch.tree() }))
}

// ---- bitwarden ---------------------------------------------------------------------------------------------------

/// One scripted reply: the argument list it answers, the reply (text, or an error object), and whether it was used.
type Rule = (Vec<String>, Option<Value>, bool);

struct ScriptRunner {
    rules: RefCell<Vec<Rule>>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl BwRunner for ScriptRunner {
    fn run(&self, executable: &str, args: &[String], extra: &BTreeMap<String, String>) -> Result<String, RunError> {
        self.calls.borrow_mut().push(json!({ "executable": executable, "args": args, "env": extra }));
        let mut rules = self.rules.borrow_mut();
        let Some(index) = rules.iter().position(|(a, _, used)| !used && a == args) else { return Err(RunError::Failed) };
        rules[index].2 = true;
        match rules[index].1.clone() {
            Some(Value::String(output)) => Ok(output),
            Some(Value::Object(o)) if o.get("error").and_then(Value::as_str) == Some("backfill") => Err(RunError::KeyIdBackfill),
            _ => Err(RunError::Failed),
        }
    }
}

fn bw_scenario(params: &Value) -> Result<Value, ServiceError> {
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let calls = Rc::new(RefCell::new(Vec::new()));
    let rules = params["script"]
        .as_array()
        .map(|list| list.iter().map(|r| (string_list(r.get("args")), r.get("reply").cloned(), false)).collect())
        .unwrap_or_default();
    let runner = ScriptRunner { rules: RefCell::new(rules), calls: calls.clone() };
    let found = params.get("cliFound").and_then(Value::as_bool).unwrap_or(true);
    let install = params.get("installer").and_then(Value::as_str).map(str::to_owned);
    let find: bitwarden::Finder = Box::new(move |_login_shell| {
        if found {
            Ok(BwCli { executable: "/fake/bw".to_owned(), launch_path: None })
        } else {
            Err(ServiceError::failed(bitwarden::text::CLI_MISSING))
        }
    });
    let host = params.get("host").and_then(Value::as_bool).unwrap_or(false);
    let data_dir = scratch.path("bwdata");
    let host_options = host.then(|| bitwarden::HostOptions {
        store: ConnectorStore::<BitwardenRecord>::new(scratch.path("store.json"), Box::new(FakeCipher { persist: true })),
        data_directory: data_dir.clone(),
        install_cli: install.map(|path| -> bitwarden::Installer { Box::new(move || Ok(path.clone())) }),
    });
    let mut service = BitwardenService::new(Box::new(runner), find, host_options);
    let status_json = |s: &bitwarden::Status| serde_json::to_value(s).expect("serializable");
    let results: Vec<Value> = ops_of(params)
        .iter()
        .map(|op| {
            let result: Result<Value, bitwarden::BwError> = match op["op"].as_str() {
                Some("load") => Ok(json!(service.load())),
                Some("connect") => service.connect(op["key"].as_str().unwrap_or_default()).map(|s| status_json(&s)),
                Some("connectHost") => service
                    .connect_with_api_key(
                        op["serverUrl"].as_str().unwrap_or_default(),
                        op["clientId"].as_str().unwrap_or_default(),
                        op["clientSecret"].as_str().unwrap_or_default(),
                        op["masterPassword"].as_str().unwrap_or_default(),
                        0.0,
                    )
                    .map(|s| status_json(&s)),
                Some("disconnect") => service.disconnect().map(|s| status_json(&s)),
                Some("status") => Ok(status_json(&service.status())),
                Some("logins") => service.logins_for(op["origin"].as_str().unwrap_or_default()).map(|l| match l {
                    Some(list) => bitwarden::logins_json(&list),
                    None => Value::Null,
                }),
                Some("secret") => service
                    .secret_for(op["id"].as_str().unwrap_or_default(), op["origin"].as_str().unwrap_or_default(), op["kind"].as_str().unwrap_or("password"))
                    .map(|s| json!(s)),
                _ => Ok(Value::Null),
            };
            match result {
                Ok(v) => json!({ "ok": v }),
                Err(e) => json!({ "error": e.text() }),
            }
        })
        .collect();
    let mut tree = scratch.tree();
    // The stored record holds a timestamp; compare everything else.
    if let Some(Value::String(file)) = tree.get("store.json").cloned() {
        let sealed = serde_json::from_str::<Value>(&file).ok().and_then(|v| v["record"].as_str().map(str::to_owned));
        let plain = sealed.and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()).and_then(|b| crate::Cipher::decrypt(&FakeCipher { persist: true }, &b).ok());
        if let Some(mut record) = plain.and_then(|p| serde_json::from_str::<Value>(&p).ok()) {
            record["connectedAt"] = json!(0);
            tree["store.json"] = record;
        }
    }
    let calls: Value = serde_json::from_str(&scratch.scrub(&Value::Array(calls.borrow().clone()).to_string())).unwrap_or(Value::Null);
    Ok(json!({ "results": results, "calls": calls, "tree": tree }))
}

// ---- model servers -----------------------------------------------------------------------------------------------

fn samples_json(samples: &[models::Sample]) -> Value {
    Value::Array(
        samples
            .iter()
            .map(|s| {
                let labels: Map<String, Value> = s.labels.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
                json!({ "name": s.name, "labels": labels, "value": s.value })
            })
            .collect(),
    )
}

struct MockReader {
    routes: Map<String, Value>,
    requests: RefCell<Vec<Value>>,
}

impl models::ServerReader for MockReader {
    fn read(&self, request: &models::ReadRequest) -> Result<models::Answer, models::ReadFailure> {
        let headers = models::request_headers(request.url, request.credentials, request.accept);
        let authorization = headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("authorization"));
        let mut extra: Vec<String> = headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("accept") && !n.eq_ignore_ascii_case("authorization")).map(|(n, _)| n.to_lowercase()).collect();
        extra.sort();
        self.requests.borrow_mut().push(json!({ "url": request.url.as_str(), "authorization": authorization, "extraHeaders": extra, "accept": request.accept }));
        let Some(route) = self.routes.get(request.url.as_str()) else { return Err(models::ReadFailure::Refused) };
        if let Some(kind) = route.get("failure").and_then(Value::as_str) {
            return Err(models::ReadFailure::parse(kind, None));
        }
        let status = route.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
        match status {
            300..=399 => return Err(models::ReadFailure::Redirect),
            401 | 403 => return Err(models::ReadFailure::Unauthorized(status)),
            s if !(200..300).contains(&s) => return Err(models::ReadFailure::Http(status)),
            _ => {}
        }
        let body = match route.get("body") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        if body.len() > request.body_limit {
            return Err(models::ReadFailure::TooLarge);
        }
        Ok(models::Answer { body, content_type: None, ms: 0 })
    }
}

fn credentials_of(value: Option<&Value>, base_url: &str) -> Option<models::Credentials> {
    let v = value?.as_object()?;
    let headers: Vec<(String, String)> =
        v.get("headers").and_then(Value::as_array).map(|l| l.iter().filter_map(|h| Some((h["name"].as_str()?.to_owned(), h["value"].as_str()?.to_owned()))).collect()).unwrap_or_default();
    models::server_credentials(base_url, v.get("apiKey").and_then(Value::as_str), &headers)
}

fn models_measure(params: &Value) -> Result<Value, ServiceError> {
    let target = field(params, "target")?;
    let base_url = str_field(target, "baseUrl")?.to_owned();
    let gpu_url = target.get("gpuStatusUrl").and_then(Value::as_str).map(str::to_owned);
    let measure_target = models::MeasureTarget {
        credentials: credentials_of(target.get("credentials"), &base_url),
        gpu_credentials: credentials_of(target.get("gpuCredentials"), gpu_url.as_deref().unwrap_or(&base_url)),
        gpu_status_url: gpu_url,
        base_url,
    };
    let opts = field(params, "options")?;
    let options = models::MeasureOptions {
        timeout_ms: opts.get("timeoutMs").and_then(Value::as_u64).unwrap_or(2000),
        known_kind: opts.get("knownKind").and_then(Value::as_str).map(str::to_owned),
        known_version: opts.get("knownVersion").and_then(Value::as_str).map(str::to_owned),
    };
    let reader = MockReader { routes: params.get("routes").and_then(Value::as_object).cloned().unwrap_or_default(), requests: RefCell::new(Vec::new()) };
    let reading = models::measure_server(&measure_target, &options, &reader);
    let mut requests = reader.requests.borrow().clone();
    requests.sort_by_key(|r| r["url"].as_str().unwrap_or_default().to_owned());
    Ok(json!({ "reading": reading, "requests": requests }))
}

fn models_parsers(params: &Value) -> Result<Value, ServiceError> {
    let body = str_field(params, "body")?;
    Ok(match str_field(params, "which")? {
        "ollamaLoaded" => json!(models::ollama_loaded(body)),
        "lmStudio" => json!(models::lm_studio_models(body).map(|(a, l)| json!({ "available": a, "loaded": l }))),
        "vllm" => json!(models::vllm_metrics(body)),
        "version" => json!(models::version_of(body)),
        "hasVllmSeries" => json!(models::has_prometheus_series(body, "vllm:")),
        other => return Err(invalid(format!("Unknown parser {other}."))),
    })
}

// ---- connectors ------------------------------------------------------------------------------------------------------

fn connectors_store(params: &Value) -> Result<Value, ServiceError> {
    let kind = ConnectorKind::parse(str_field(params, "kind")?).ok_or_else(|| invalid("Unknown connector."))?;
    let scratch = Scratch::new(params.get("files"), params.get("links"))?;
    let path = scratch.path("connector.json");
    let cipher = || Box::new(FakeCipher { persist: true });
    fn run<R: crate::connectors::ConnectorRecord>(mut store: ConnectorStore<R>, ops: &[Value], scratch: &Scratch) -> Vec<Value> {
        ops.iter()
            .map(|op| {
                let result = (|| -> Result<Value, ServiceError> {
                    match op["op"].as_str() {
                        Some("load") => Ok(json!(store.load())),
                        Some("read") => Ok(store.read_record().map_or(Value::Null, |r| serde_json::to_value(r).expect("serializable"))),
                        Some("write") => {
                            let record: R = serde_json::from_value(op["record"].clone()).map_err(|e| invalid(e.to_string()))?;
                            let flips = op["currentAfter"].as_u64();
                            let calls = std::cell::Cell::new(0u64);
                            store.write(record, || {
                                calls.set(calls.get() + 1);
                                flips.is_none_or(|n| calls.get() <= n)
                            })
                            .map(|kept| json!(kept))
                        }
                        Some("clear") => store.clear().map(|()| Value::Null),
                        _ => Err(invalid("Unknown op.")),
                    }
                })();
                op_result(result, scratch)
            })
            .collect()
    }
    let ops = ops_of(params);
    let results = match kind {
        ConnectorKind::GitHub => run(ConnectorStore::<GitHubRecord>::new(path, cipher()), &ops, &scratch),
        ConnectorKind::OnePassword => run(ConnectorStore::<OnePasswordRecord>::new(path, cipher()), &ops, &scratch),
        ConnectorKind::Bitwarden => run(ConnectorStore::<BitwardenRecord>::new(path, cipher()), &ops, &scratch),
    };
    let mut tree = scratch.tree();
    // The sealed text depends on the key order of the written record; compare the decrypted record.
    if let Some(Value::String(file)) = tree.get("connector.json").cloned() {
        let sealed = serde_json::from_str::<Value>(&file).ok().and_then(|v| v["record"].as_str().map(str::to_owned));
        let plain = sealed.and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()).and_then(|b| crate::Cipher::decrypt(&FakeCipher { persist: true }, &b).ok());
        if let Some(record) = plain.and_then(|p| serde_json::from_str::<Value>(&p).ok()) {
            tree["connector.json"] = json!({ "version": 1, "record": record });
        }
    }
    Ok(json!({ "results": results, "tree": tree }))
}

// ---- dispatch ----------------------------------------------------------------------------------------------------------

pub fn call(method: &str, params: &Value) -> Result<Value, ServiceError> {
    match method {
        "services:skills.learning" => skills_learning(params),
        "services:skills.managedSync" => skills_managed_sync(params),
        "services:skills.managedList" => skills_managed_list(params),
        "services:skills.localLibrary" => skills_local_library(params),
        "services:skills.installState" => skills_install_state(params),
        "services:agents.parseSave" => unit(agents::parse_save(field(params, "input")?, opt_str(params, "platform").unwrap_or("darwin")).map(|i| save_input_json(&i))),
        "services:agents.parseDelete" => agents::parse_delete(field(params, "input")?).map(|id| json!({ "id": id })),
        "services:agents.parseCheck" => {
            agents::parse_check(field(params, "input")?, opt_str(params, "platform").unwrap_or("darwin")).map(|c| serde_json::to_value(c).expect("serializable"))
        }
        "services:agents.commandForm" => Ok(json!(agents::agent_command_form(str_field(params, "command")?, opt_str(params, "platform").unwrap_or("darwin")))),
        "services:agents.assertArgs" => agents::assert_agent_args(&string_list(params.get("args"))).map(|()| Value::Null),
        "services:agents.assertWindowsScript" => {
            agents::assert_windows_script_args(str_field(params, "executable")?, &string_list(params.get("args")), opt_str(params, "platform").unwrap_or("darwin")).map(|()| Value::Null)
        }
        "services:agents.store" => agents_store(params),
        "services:bw.scenario" => bw_scenario(params),
        "services:bw.serverAddress" => Ok(json!(bitwarden::server_address(str_field(params, "value")?))),
        "services:bw.itemMatches" => {
            let item = bitwarden::decode_item(field(params, "item")?);
            Ok(json!(item.is_some_and(|i| bitwarden::item_matches(&i, str_field(params, "folderId").unwrap_or_default(), str_field(params, "origin").unwrap_or_default()))))
        }
        "services:models.prometheus" => {
            let names = params.get("names").map(|_| string_list(params.get("names")));
            let wanted = move |n: &str| names.as_ref().is_none_or(|l| l.iter().any(|x| x == n));
            Ok(samples_json(&models::parse_prometheus_text(str_field(params, "text")?, &wanted)))
        }
        "services:models.gpu" => Ok(models::parse_gpu_status(str_field(params, "body")?).unwrap_or(Value::Null)),
        "services:models.parseModelList" => Ok(Value::Array(models::parse_model_list(field(params, "entries")?.as_array().map_or(&[][..], |v| v.as_slice())))),
        "services:models.parsers" => models_parsers(params),
        "services:models.measure" => models_measure(params),
        "services:models.hostScan" => Ok(json!(models::host_scan_targets(str_field(params, "input")?))),
        "services:connectors.githubConfig" => {
            let env: BTreeMap<String, String> = params
                .get("env")
                .and_then(Value::as_object)
                .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned()))).collect())
                .unwrap_or_default();
            Ok(json!(crate::connectors::github_app_config(&env)))
        }
        "services:connectors.store" => connectors_store(params),
        other => Err(ServiceError::new(METHOD_NOT_FOUND, format!("Unknown method {other}."))),
    }
}
