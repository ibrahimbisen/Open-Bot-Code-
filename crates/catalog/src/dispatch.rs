//! The `catalog:*` request methods. Each takes the JSON params and gives the JSON result, or a `CatalogError`.
//! The bridge (or the adapter `src/main/rust-bridge/catalog.ts`) routes these names here, and the
//! conformance fixtures `tests/conformance/fixtures/catalog-*.json` replay them.
use crate::{CatalogError, METHOD_NOT_FOUND, agents, memory, password, plugins, skills};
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
    "catalog:plugins.appConfig",
    "catalog:plugins.slugFor",
    "catalog:plugins.servers",
    "catalog:plugins.validate",
    "catalog:agents.snapshotProblem",
    "catalog:agents.imageMime",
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
];

fn decode<T: for<'de> Deserialize<'de>>(params: &Value) -> Result<T, CatalogError> {
    serde_json::from_value(params.clone()).map_err(|e| CatalogError::invalid(format!("Invalid parameters: {e}")))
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
struct ProtonEnvParams {
    parent: BTreeMap<String, String>,
    extra: BTreeMap<String, String>,
}

/// Runs one `catalog:*` method.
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
        "catalog:password.protonEnv" => {
            let p: ProtonEnvParams = decode(params)?;
            Ok(to_value(&password::proton_pass_env(&p.parent, &p.extra)))
        }
        other => Err(CatalogError::new(METHOD_NOT_FOUND, format!("No endpoint named {other}."))),
    }
}
