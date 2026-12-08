//! Password managers: port of the CLI wrappers and pure rules of `onepassword-connector-service.ts`,
//! `proton-pass-driver.ts`, `password-managers-service.ts` and `password-vault.ts`.
//!
//! The TS code has drivers for 1Password (`op`) and Proton Pass (`pass-cli`). Bitwarden is only a brand
//! name in `PASSWORD_MANAGER_BRANDS`: there is no `bw` or `pass` wrapper in the TS code, so none is ported.
//! Nothing here reads a vault. Tests use fake CLI scripts only.
use crate::CatalogError;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

// ---- vault website rules (password-vault.ts) ----------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VaultAutofill {
    Anywhere,
    Exact,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct VaultWebsite {
    pub url: String,
    pub autofill: VaultAutofill,
}

/// 1Password website behavior names to `VaultAutofill`.
pub fn autofill_from_op(value: &str) -> VaultAutofill {
    match value {
        "ExactDomain" => VaultAutofill::Exact,
        "Never" => VaultAutofill::Never,
        _ => VaultAutofill::Anywhere,
    }
}

/// `websiteUrl(value)`: a URL, with `https://` added when there is no scheme.
pub fn website_url(value: &str) -> Option<url::Url> {
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").expect("regex"));
    let trimmed = crate::skills::js_trim(value);
    if trimmed.is_empty() {
        return None;
    }
    let text = if SCHEME.is_match(trimmed) { trimmed.to_owned() } else { format!("https://{trimmed}") };
    url::Url::parse(&text).ok()
}

fn is_web(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// JavaScript `URL.host`: hostname plus `:port` when the port is not the scheme default.
fn host_with_port(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// `getDomain(hostname, { allowPrivateDomains: true })` of tldts: the registrable domain.
fn registrable_domain(hostname: &str) -> Option<String> {
    let host = hostname.trim_end_matches('.').to_lowercase();
    psl::domain_str(&host).map(str::to_owned)
}

/// `websiteMatchesOrigin(website, origin)`.
pub fn website_matches_origin(website: &VaultWebsite, origin: &str) -> bool {
    if website.autofill == VaultAutofill::Never {
        return false;
    }
    let (Some(page), Some(saved)) = (website_url(origin), website_url(&website.url)) else { return false };
    if !is_web(&saved) {
        return false;
    }
    if page.scheme() == "http" {
        return saved.scheme() == "http" && host_with_port(&page) == host_with_port(&saved);
    }
    if page.scheme() != "https" {
        return false;
    }
    let (page_host, saved_host) = (page.host_str().unwrap_or_default(), saved.host_str().unwrap_or_default());
    if saved.scheme() == "http" {
        return page_host == saved_host;
    }
    if website.autofill == VaultAutofill::Exact {
        return host_with_port(&page) == host_with_port(&saved);
    }
    if page_host == saved_host {
        return true;
    }
    match registrable_domain(page_host) {
        Some(domain) => Some(domain) == registrable_domain(saved_host),
        None => false,
    }
}

/// `allowedSignInPage(url, hosts)`: only https pages on the driver's own hosts, no credentials, no port.
pub fn allowed_sign_in_page(url: Option<&str>, hosts: &[&str]) -> Option<String> {
    let page = url::Url::parse(url?).ok()?;
    if page.scheme() != "https" || !page.username().is_empty() || page.password().is_some() || page.port().is_some() {
        return None;
    }
    hosts.contains(&page.host_str()?).then(|| page.to_string())
}

// ---- shared CLI runner ----------------------------------------------------------------------

#[derive(Debug)]
pub struct CliOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// True when the child was killed because it ran past its time or output limit.
    pub killed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CliRunError {
    Cancelled,
    Spawn(String),
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut stream: R, cap: usize, over: tokio::sync::mpsc::Sender<()>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() > cap {
                    let _ = over.send(()).await;
                    break;
                }
            }
        }
    }
    out
}

/// Spawns `executable args` with exactly `env` (no inherited variables), no stdin, and waits.
/// Kills the child on cancel, on timeout, or when stdout+stderr pass `max_bytes`.
pub async fn run_cli(executable: &Path, args: &[String], env: &BTreeMap<String, String>, timeout: Duration, max_bytes: usize, cancel: &CancellationToken) -> Result<CliOutput, CliRunError> {
    let mut command = Command::new(executable);
    command.args(args).env_clear().envs(env).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(|e| CliRunError::Spawn(e.to_string()))?;
    let (over_tx, mut over_rx) = tokio::sync::mpsc::channel::<()>(2);
    let out_task = tokio::spawn(read_capped(child.stdout.take().expect("piped"), max_bytes, over_tx.clone()));
    let err_task = tokio::spawn(read_capped(child.stderr.take().expect("piped"), max_bytes, over_tx));
    let mut killed = false;
    let status = tokio::select! {
        status = child.wait() => status.ok(),
        () = cancel.cancelled() => { let _ = child.kill().await; out_task.abort(); err_task.abort(); return Err(CliRunError::Cancelled); }
        () = tokio::time::sleep(timeout) => { killed = true; let _ = child.kill().await; None }
        Some(()) = over_rx.recv() => { killed = true; let _ = child.kill().await; None }
    };
    // A grandchild can keep the pipes open after the child is gone; do not wait for it past a short grace.
    let grace = if killed { Duration::from_millis(300) } else { Duration::from_secs(5) };
    let stdout = tokio::time::timeout(grace, out_task).await.ok().and_then(Result::ok).unwrap_or_default();
    let stderr = tokio::time::timeout(grace, err_task).await.ok().and_then(Result::ok).unwrap_or_default();
    Ok(CliOutput { code: status.and_then(|s| s.code()), stdout: String::from_utf8_lossy(&stdout).into_owned(), stderr: String::from_utf8_lossy(&stderr).into_owned(), killed })
}

/// Parent environment as a map (Windows variable names compare case-insensitively in TS; kept as given).
fn parent_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

// ---- 1Password (op) -------------------------------------------------------------------------

pub const ONEPASSWORD_SHARED_VAULT: &str = "Shared with CodeBot";
pub const OP_MIN_CLI_VERSION: (u64, u64) = (2, 18);
pub const OP_CLI_TIMEOUT: Duration = Duration::from_secs(120);
pub const OP_SETUP_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
pub const OP_MAX_BUFFER: usize = 4 * 1024 * 1024;
pub const OP_APP_UNREACHABLE_RETRIES: u32 = 3;
pub const OP_APP_UNREACHABLE_FIRST_WAIT: Duration = Duration::from_millis(250);
/// Variables removed from the environment of every `op` call, so a stray token cannot pick the account.
pub const OP_IDENTITY_VARIABLES: [&str; 3] = ["OP_SERVICE_ACCOUNT_TOKEN", "OP_CONNECT_TOKEN", "OP_CONNECT_HOST"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpFailure {
    /// "cannot connect to 1Password app": retried by the caller.
    AppUnreachable,
    /// Any other CLI failure. `forbidden` is true for HTTP 403.
    Cli { detail: String, forbidden: bool },
    Cancelled,
    Spawn(String),
}

/// `cliVersionSupported(output)`.
pub fn op_cli_version_supported(output: &str) -> bool {
    let mut numbers = crate::skills::js_trim(output).split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let (major, minor) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    major > OP_MIN_CLI_VERSION.0 || (major == OP_MIN_CLI_VERSION.0 && minor >= OP_MIN_CLI_VERSION.1)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpAccount {
    pub account_uuid: String,
    pub email: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpVault {
    pub id: String,
    pub name: String,
}

fn parse_list<T: for<'a> Deserialize<'a>>(output: &str) -> Result<Vec<T>, CatalogError> {
    serde_json::from_str(output).map_err(|e| CatalogError::failed(format!("The 1Password CLI answered in an unexpected form: {e}")))
}

/// `accountListSchema`: non-empty `account_uuid`.
pub fn parse_op_accounts(output: &str) -> Result<Vec<OpAccount>, CatalogError> {
    let accounts: Vec<OpAccount> = parse_list(output)?;
    if accounts.iter().any(|a| a.account_uuid.is_empty()) {
        return Err(CatalogError::failed("The 1Password CLI answered in an unexpected form."));
    }
    Ok(accounts)
}

pub fn parse_op_vaults(output: &str) -> Result<Vec<OpVault>, CatalogError> {
    let vaults: Vec<OpVault> = parse_list(output)?;
    if vaults.iter().any(|v| v.id.is_empty()) {
        return Err(CatalogError::failed("The 1Password CLI answered in an unexpected form."));
    }
    Ok(vaults)
}

/// `accountLabel(account)`.
pub fn op_account_label(account: &OpAccount) -> String {
    match (account.email.as_deref().filter(|s| !s.is_empty()), account.url.as_deref().filter(|s| !s.is_empty())) {
        (Some(email), Some(url)) => format!("{email} ({url})"),
        (Some(email), None) => email.to_owned(),
        (None, Some(url)) => url.to_owned(),
        (None, None) => account.account_uuid.clone(),
    }
}

/// Masks service account tokens in text that may be logged or shown. The TS `redactText` (package
/// `@codebot/logging`) is broader and is not ported; callers should pass their own redactor to `OpCli`.
pub fn redact_basic(text: &str) -> String {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"ops_[A-Za-z0-9+/=_-]{16,}").expect("regex"));
    TOKEN.replace_all(text, "[redacted]").into_owned()
}

/// `findCliExecutables`: `op` in each PATH folder plus the two Homebrew folders, then the managed copy.
pub fn find_op_executables(path_env: &str, managed: Option<PathBuf>) -> Vec<PathBuf> {
    let name = if cfg!(windows) { "op.exe" } else { "op" };
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path_env).filter(|p| !p.as_os_str().is_empty()).collect();
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    let mut seen = std::collections::BTreeSet::new();
    let mut found = Vec::new();
    for dir in dirs {
        if !seen.insert(dir.clone()) {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            found.push(candidate);
        }
    }
    found.extend(managed);
    found
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Runs the `op` CLI like `runOnePasswordCli`: parent environment without the identity variables,
/// 2 minute limit (or `timeout`), 4 MB buffer. Success gives stdout.
pub async fn run_op_cli(executable: &Path, args: &[String], timeout: Duration, cancel: &CancellationToken, redact: &dyn Fn(&str) -> String) -> Result<String, OpFailure> {
    static UNREACHABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)cannot connect to 1Password app").expect("regex"));
    static FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\(403\)|\bforbidden\b").expect("regex"));
    let mut env = parent_env();
    for name in OP_IDENTITY_VARIABLES {
        env.remove(name);
    }
    let output = run_cli(executable, args, &env, timeout, OP_MAX_BUFFER, cancel).await.map_err(|e| match e {
        CliRunError::Cancelled => OpFailure::Cancelled,
        CliRunError::Spawn(m) => OpFailure::Spawn(m),
    })?;
    if output.code == Some(0) && !output.killed {
        return Ok(output.stdout);
    }
    if UNREACHABLE.is_match(&output.stderr) {
        return Err(OpFailure::AppUnreachable);
    }
    let last = output.stderr.trim().lines().last().unwrap_or("").to_owned();
    let detail = if last.is_empty() {
        if output.killed { "Command failed: the CLI was stopped after its time or output limit.".to_owned() } else { format!("Command failed with exit code {}", output.code.unwrap_or(-1)) }
    } else {
        last
    };
    Err(OpFailure::Cli { detail: redact(&detail), forbidden: FORBIDDEN.is_match(&output.stderr) })
}

/// `#run` of the connector: `run_op_cli` retried while the 1Password app is unreachable
/// (3 retries, 250 ms then doubling).
pub async fn run_op_cli_with_retry(executable: &Path, args: &[String], timeout: Duration, cancel: &CancellationToken, redact: &dyn Fn(&str) -> String) -> Result<String, OpFailure> {
    let mut wait = OP_APP_UNREACHABLE_FIRST_WAIT;
    let mut attempt = 0;
    loop {
        match run_op_cli(executable, args, timeout, cancel, redact).await {
            Err(OpFailure::AppUnreachable) if attempt < OP_APP_UNREACHABLE_RETRIES => {
                attempt += 1;
                tokio::select! { () = tokio::time::sleep(wait) => {}, () = cancel.cancelled() => return Err(OpFailure::Cancelled) }
                wait *= 2;
            }
            other => return other,
        }
    }
}

/// The CLI arguments the connector uses (one place, so tests can check them).
pub mod op_args {
    use super::ONEPASSWORD_SHARED_VAULT;
    pub fn version() -> Vec<String> {
        vec!["--version".into()]
    }
    pub fn account_list() -> Vec<String> {
        ["account", "list", "--format", "json"].map(String::from).to_vec()
    }
    pub fn vault_list(account_uuid: &str) -> Vec<String> {
        ["vault", "list", "--account", account_uuid, "--format", "json"].map(String::from).to_vec()
    }
    pub fn vault_create(account_uuid: &str) -> Vec<String> {
        [
            "vault",
            "create",
            ONEPASSWORD_SHARED_VAULT,
            "--description",
            "Logins that CodeBot agents may use to sign in to sites.",
            "--account",
            account_uuid,
            "--format",
            "json",
        ]
        .map(String::from)
        .to_vec()
    }
}

// ---- Proton Pass (pass-cli) -------------------------------------------------------------------

pub const PROTON_PASS_SHARED_VAULT: &str = "Shared with CodeBot";
pub const PROTON_PASS_SIGN_IN_HOSTS: [&str; 1] = ["account.proton.me"];
pub const PROTON_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
pub const PROTON_SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(10);
pub const PROTON_SIGN_IN_TIMEOUT: Duration = Duration::from_secs(11 * 60);
pub const PROTON_MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// Parent variables passed to `pass-cli`; everything else is dropped.
pub const PROTON_PARENT_ENV: [&str; 7] = ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SystemRoot", "TEMP", "TMP"];

/// The environment of one `pass-cli` call: update-check and telemetry off, a short list of parent
/// variables (`TMPDIR` and `PATH` included), then the caller's variables on top.
pub fn proton_pass_env(parent: &BTreeMap<String, String>, extra: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::from([("PROTON_PASS_NO_UPDATE_CHECK".to_owned(), "1".to_owned()), ("PROTON_PASS_DISABLE_TELEMETRY".to_owned(), "1".to_owned())]);
    for name in PROTON_PARENT_ENV.iter().chain(["TMPDIR", "PATH"].iter()) {
        if let Some(value) = parent.get(*name).filter(|v| !v.is_empty()) {
            env.insert((*name).to_owned(), value.clone());
        }
    }
    env.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    env
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtonErrorCode {
    Plan,
    Expired,
    ExtraPassword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonFailure {
    pub code: Option<ProtonErrorCode>,
    pub message: &'static str,
}

/// `cliFailure(result)`: classifies a failed `pass-cli` run from its output text.
pub fn proton_cli_failure(stdout: &str, stderr: &str) -> ProtonFailure {
    static EXPIRED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)invalid or expired personal access token|invalid, expired or has been deleted").expect("regex"));
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)incorrect extra password").expect("regex"));
    let text = format!("{stdout}\n{stderr}");
    if text.contains("not yet allowed to use our CLI") {
        return ProtonFailure { code: Some(ProtonErrorCode::Plan), message: "Your Proton plan does not include the Proton Pass CLI. It needs a Proton plan that includes Pass Plus. Change the plan, then connect again." };
    }
    if EXPIRED.is_match(&text) {
        return ProtonFailure { code: Some(ProtonErrorCode::Expired), message: "The Proton Pass access ended. Connect again." };
    }
    if EXTRA.is_match(&text) {
        return ProtonFailure { code: Some(ProtonErrorCode::ExtraPassword), message: "The extra password is not correct. Enter it again." };
    }
    ProtonFailure { code: None, message: "Could not connect Proton Pass. Connect again." }
}

/// `runProtonPassCli`: `env` is the call's own variables (see `proton_pass_env`, built from the real
/// parent environment by `run_proton_pass_cli`).
pub async fn run_proton_pass_cli(executable: &Path, args: &[String], extra_env: &BTreeMap<String, String>, timeout: Duration, cancel: &CancellationToken) -> Result<CliOutput, CliRunError> {
    let env = proton_pass_env(&parent_env(), extra_env);
    run_cli(executable, args, &env, timeout, PROTON_MAX_OUTPUT_BYTES, cancel).await
}

/// Arguments the driver uses.
pub mod proton_args {
    pub fn login() -> Vec<String> {
        vec!["login".into()]
    }
    pub fn vault_list() -> Vec<String> {
        ["vault", "list", "--output", "json"].map(String::from).to_vec()
    }
    pub fn vault_create(name: &str) -> Vec<String> {
        ["vault", "create", "--name", name].map(String::from).to_vec()
    }
    pub fn item_view(share_id: &str, item_id: &str) -> Vec<String> {
        vec!["item".into(), "view".into(), format!("pass://{share_id}/{item_id}"), "--output".into(), "json".into()]
    }
    pub fn item_totp(share_id: &str, item_id: &str) -> Vec<String> {
        vec!["item".into(), "view".into(), format!("pass://{share_id}/{item_id}/totp?totp=code")]
    }
}

/// `protonPassAccessKey(value)`: accepts `pst_...::...` with an optional `PROTON_PASS_PERSONAL_ACCESS_TOKEN=` prefix.
pub fn proton_pass_access_key(value: &str) -> Option<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^pst_[^\s:]+::\S+$").expect("regex"));
    const TOKEN_VARIABLE: &str = "PROTON_PASS_PERSONAL_ACCESS_TOKEN";
    let mut key = crate::skills::js_trim(value);
    if let Some(rest) = key.strip_prefix(&format!("{TOKEN_VARIABLE}=")) {
        key = crate::skills::js_trim(rest);
    }
    KEY.is_match(key).then(|| key.to_owned())
}
