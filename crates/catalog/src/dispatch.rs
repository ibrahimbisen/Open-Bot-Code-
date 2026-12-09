use crate::{CatalogError, METHOD_NOT_FOUND, agents, memory, password, plugins, providers, skills};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const METHODS: &[&str] = &[
    "catalog:skills.frontmatter",
    "catalog:skills.inspectMarkdown",
    "catalog:skills.inspectArchive",
    "catalog:skills.slugify",
    "catalog:skills.unsafePath",
    "catalog:skills.homeTagSlug",
    "catalog:skills.listHome",
    "catalog:skills.folderNames",
    "catalog:skills.userFolderNames",
    "catalog:skills.listFolder",
    "catalog:skills.listHomeFolder",
    "catalog:skills.readArchive",
    "catalog:skills.providers",
    "catalog:plugins.appConfig",
    "catalog:plugins.slugFor",
    "catalog:plugins.servers",
    "catalog:plugins.validate",
    "catalog:agents.snapshotProblem",
    "catalog:agents.imageMime",
    "catalog:agents.isSnapshot",
    "catalog:agents.secretFields",
    "catalog:agents.validTimezone",
    "catalog:agents.releasedSchedule",
    "catalog:memory.normalizeSite",
    "catalog:memory.sitesForHost",
    "catalog:memory.promptLine",
    "catalog:password.websiteMatches",
    "catalog:password.signInPage",
    "catalog:password.opVersionSupported",
    "catalog:password.opAccountLabel",
    "catalog:password.protonFailure",
    "catalog:password.protonAccessKey",
    "catalog:password.protonEnv",
    "catalog:password.opFind",
    "catalog:password.protonVaultNames",
    "catalog:password.protonShareIds",
    "catalog:password.protonCreatedKey",
    "catalog:password.protonItemActive",
    "catalog:password.protonLoginDetails",
    "catalog:password.protonLoginPassword",
];

fn decode<T: for<'de> Deserialize<'de>>(params: &Value) -> Result<T, CatalogError> {
    serde_json::from_value(params.clone()).map_err(|e| CatalogError::invalid(format!("Invalid parameters: {e}")))
}

fn encode_bytes(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn path_text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn read_archive(bytes: &[u8]) -> Result<Value, CatalogError> {
    let archive = skills::read_skill_archive(bytes)?;
    let files: Vec<Value> = archive.order.iter().map(|name| json!([name, archive.files.get(name).map(|data| encode_bytes(data)).unwrap_or_default()])).collect();
    Ok(json!({ "files": files, "executable": archive.executable_order }))
}

fn provider_table() -> Value {
    json!({ "providers": providers::PROVIDERS, "workspaceFolders": providers::workspace_skill_folders() })
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serializable")
}

fn bytes_of(b64: &str) -> Result<Vec<u8>, CatalogError> {
    base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| CatalogError::invalid("Invalid base64."))
}

#[derive(Deserialize)]
struct FrontmatterParams {
    text: String,
    slug: String,
}
#[derive(Deserialize)]
struct MarkdownParams {
    markdown: String,
}
#[derive(Deserialize)]
struct Base64Params {
    base64: String,
}
#[derive(Deserialize)]
struct NameParams {
    name: String,
}
#[derive(Deserialize)]
struct IdParams {
    id: String,
}
#[derive(Deserialize)]
struct SlugForParams {
    config: plugins::McpServerConfig,
    servers: Vec<plugins::CatalogPluginServer>,
    home: String,
}
#[derive(Deserialize)]
struct RootParams {
    root: String,
}
#[derive(Deserialize)]
struct ValueParams {
    value: String,
}
#[derive(Deserialize)]
struct PromptLineParams {
    text: String,
    block: String,
}
#[derive(Deserialize)]
struct WebsiteParams {
    website: password::VaultWebsite,
    origin: String,
}
#[derive(Deserialize)]
struct SignInParams {
    url: Option<String>,
    hosts: Vec<String>,
}
#[derive(Deserialize)]
struct OutputParams {
    output: String,
}
#[derive(Deserialize)]
struct AccountParams {
    account: password::OpAccount,
}
#[derive(Deserialize)]
struct ProtonFailureParams {
    stdout: String,
    stderr: String,
}
#[derive(Deserialize)]
struct HomeParams {
    home: String,
}
#[derive(Deserialize)]
struct DirectoryParams {
    directory: String,
}
#[derive(Deserialize)]
struct ListFolderParams {
    workspace: String,
    provider: String,
    #[serde(default)]
    exclude: Vec<String>,
    locale: Option<String>,
}
#[derive(Deserialize)]
struct ListHomeFolderParams {
    home: String,
    #[serde(default)]
    exclude: Vec<String>,
}
#[derive(Deserialize)]
struct TimezoneParams {
    timezone: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpFindParams {
    path_env: String,
    extra_dirs: Option<Vec<String>>,
    managed: Option<String>,
}
#[derive(Deserialize)]
struct ProtonEnvParams {
    parent: BTreeMap<String, String>,
    extra: BTreeMap<String, String>,
}

pub fn call(method: &str, params: &Value) -> Result<Value, CatalogError> {
    match method {
        "catalog:skills.frontmatter" => {
            let p: FrontmatterParams = decode(params)?;
            Ok(to_value(&skills::read_skill_frontmatter(&p.text, &p.slug)))
        }
        "catalog:skills.inspectMarkdown" => {
            let p: MarkdownParams = decode(params)?;
            skills::inspect_skill_markdown(&p.markdown).map(|v| to_value(&v))
        }
        "catalog:skills.inspectArchive" => {
            let p: Base64Params = decode(params)?;
            skills::inspect_archive(&bytes_of(&p.base64)?).map(|v| to_value(&v))
        }
        "catalog:skills.slugify" => {
            let p: NameParams = decode(params)?;
            skills::slugify(&p.name).map(Value::String)
        }
        "catalog:skills.unsafePath" => {
            let p: NameParams = decode(params)?;
            Ok(json!(skills::is_unsafe_archive_path(&p.name)))
        }
        "catalog:skills.homeTagSlug" => {
            let p: IdParams = decode(params)?;
            Ok(json!(skills::home_skill_tag_slug(&p.id)))
        }
        "catalog:skills.listHome" => {
            let p: HomeParams = decode(params)?;
            let root = crate::nodepath::join(&[&p.home, ".agents/skills"]);
            let list: Vec<Value> = skills::list_home_skills(std::path::Path::new(&p.home))
                .into_iter()
                .map(|s| {
                    let directory = crate::nodepath::join(&[&root, &s.slug]);
                    let file = crate::nodepath::join(&[&directory, "SKILL.md"]);
                    json!({ "slug": s.slug, "description": s.description, "directory": directory, "file": file })
                })
                .collect();
            Ok(Value::Array(list))
        }
        "catalog:skills.folderNames" => {
            let p: DirectoryParams = decode(params)?;
            Ok(json!(skills::skill_folder_names(std::path::Path::new(&p.directory))))
        }
        "catalog:skills.userFolderNames" => {
            let p: DirectoryParams = decode(params)?;
            Ok(json!(skills::user_skill_folder_names(std::path::Path::new(&p.directory))))
        }
        "catalog:skills.listFolder" => {
            let p: ListFolderParams = decode(params)?;
            let provider = skills::FolderProvider::for_provider(&p.provider).ok_or_else(|| CatalogError::invalid(format!("Unknown agent provider: {}", p.provider)))?;
            let exclude = p.exclude.into_iter().collect();
            let collator = crate::collate::LocaleCollator::new(p.locale.as_deref());
            Ok(to_value(&skills::list_folder_skills_in(std::path::Path::new(&p.workspace), &provider, &exclude, &collator)))
        }
        "catalog:skills.listHomeFolder" => {
            let p: ListHomeFolderParams = decode(params)?;
            let exclude = p.exclude.into_iter().collect();
            Ok(to_value(&skills::list_home_folder_skills(std::path::Path::new(&p.home), &exclude)))
        }
        "catalog:skills.readArchive" => {
            let p: Base64Params = decode(params)?;
            read_archive(&bytes_of(&p.base64)?)
        }
        "catalog:skills.providers" => Ok(provider_table()),
        "catalog:plugins.appConfig" => Ok(plugins::create_plugin_app_config(params.get("app").unwrap_or(&Value::Null))),
        "catalog:plugins.slugFor" => {
            let p: SlugForParams = decode(params)?;
            Ok(json!(plugins::catalog_plugin_slug(&p.config, &p.servers, &p.home)))
        }
        "catalog:plugins.servers" => {
            let p: RootParams = decode(params)?;
            Ok(to_value(&plugins::load_catalog_plugin_servers(std::path::Path::new(&p.root))))
        }
        "catalog:plugins.validate" => {
            let p: RootParams = decode(params)?;
            Ok(to_value(&plugins::validate_catalog(std::path::Path::new(&p.root))))
        }
        "catalog:agents.snapshotProblem" => Ok(to_value(&agents::snapshot_problem(params.get("snapshot").unwrap_or(&Value::Null)))),
        "catalog:agents.imageMime" => {
            let p: Base64Params = decode(params)?;
            Ok(json!(agents::image_mime_type(&bytes_of(&p.base64)?)))
        }
        "catalog:agents.isSnapshot" => Ok(json!(agents::is_template_snapshot(params.get("snapshot").unwrap_or(&Value::Null)))),
        "catalog:agents.secretFields" => {
            let fields: Vec<Value> = agents::secret_fields(params.get("snapshot").unwrap_or(&Value::Null)).into_iter().map(|(message, text)| json!([message, text])).collect();
            Ok(Value::Array(fields))
        }
        "catalog:agents.validTimezone" => {
            let p: TimezoneParams = decode(params)?;
            Ok(json!(agents::valid_timezone(&p.timezone)))
        }
        "catalog:agents.releasedSchedule" => Ok(json!(agents::is_released_routine_schedule(params.get("schedule").unwrap_or(&Value::Null)))),
        "catalog:memory.normalizeSite" => {
            let p: ValueParams = decode(params)?;
            Ok(json!(memory::normalize_memory_site(&p.value)))
        }
        "catalog:memory.sitesForHost" => {
            let p: ValueParams = decode(params)?;
            Ok(json!(memory::memory_sites_for_host(&p.value)))
        }
        "catalog:memory.promptLine" => {
            let p: PromptLineParams = decode(params)?;
            Ok(json!(memory::memory_prompt_line(&p.text, &p.block)))
        }
        "catalog:password.websiteMatches" => {
            let p: WebsiteParams = decode(params)?;
            Ok(json!(password::website_matches_origin(&p.website, &p.origin)))
        }
        "catalog:password.signInPage" => {
            let p: SignInParams = decode(params)?;
            let hosts: Vec<&str> = p.hosts.iter().map(String::as_str).collect();
            Ok(json!(password::allowed_sign_in_page(p.url.as_deref(), &hosts)))
        }
        "catalog:password.opVersionSupported" => {
            let p: OutputParams = decode(params)?;
            Ok(json!(password::op_cli_version_supported(&p.output)))
        }
        "catalog:password.opAccountLabel" => {
            let p: AccountParams = decode(params)?;
            Ok(json!(password::op_account_label(&p.account)))
        }
        "catalog:password.protonFailure" => {
            let p: ProtonFailureParams = decode(params)?;
            let failure = password::proton_cli_failure(&p.stdout, &p.stderr);
            Ok(json!({ "code": failure.code, "message": failure.message }))
        }
        "catalog:password.protonAccessKey" => {
            let p: ValueParams = decode(params)?;
            Ok(json!(password::proton_pass_access_key(&p.value)))
        }
        "catalog:password.protonVaultNames" => {
            let p: OutputParams = decode(params)?;
            Ok(json!(password::proton_vault_names(&p.output)?))
        }
        "catalog:password.protonShareIds" => {
            let p: OutputParams = decode(params)?;
            Ok(json!(password::proton_vault_share_ids(&p.output)?))
        }
        "catalog:password.protonCreatedKey" => {
            let p: OutputParams = decode(params)?;
            Ok(json!(password::proton_created_access_key(&p.output)))
        }
        "catalog:password.protonItemActive" => Ok(json!(password::proton_item_active(params.get("state")))),
        "catalog:password.protonLoginDetails" => {
            let p: OutputParams = decode(params)?;
            let value = serde_json::from_str::<Value>(&p.output).map_err(|e| CatalogError::failed(e.to_string()))?;
            Ok(to_value(&password::proton_login_details(&value)))
        }
        "catalog:password.protonLoginPassword" => {
            let p: OutputParams = decode(params)?;
            let value = serde_json::from_str::<Value>(&p.output).map_err(|e| CatalogError::failed(e.to_string()))?;
            Ok(json!(password::proton_login_password(&value)))
        }
        "catalog:password.protonEnv" => {
            let p: ProtonEnvParams = decode(params)?;
            Ok(to_value(&password::proton_pass_env(&p.parent, &p.extra)))
        }
        "catalog:password.opFind" => {
            let p: OpFindParams = decode(params)?;
            let extra: Vec<&str> = match &p.extra_dirs {
                Some(dirs) => dirs.iter().map(String::as_str).collect(),
                None => password::OP_EXTRA_DIRECTORIES.to_vec(),
            };
            let found = password::find_op_executables_in(&p.path_env, &extra, p.managed.map(std::path::PathBuf::from));
            Ok(json!(found.iter().map(|path| path_text(path)).collect::<Vec<_>>()))
        }
        other => Err(CatalogError::new(METHOD_NOT_FOUND, format!("No endpoint named {other}."))),
    }
}
