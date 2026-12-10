use super::flow::GitHubError;
use codebot_services::connectors::GitHubRecord;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

pub const MCP_SERVER_ID: &str = "codebot-github";
pub const MCP_SERVER_NAME: &str = "github";
pub const MCP_SERVER_URL: &str = "https://api.githubcopilot.com/mcp/";
const GIT_CREDENTIAL_KEY: &str = "credential.https://github.com.helper";
const GIT_USE_HTTP_PATH_KEY: &str = "credential.https://github.com.useHttpPath";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitConfigForm {
    Parameters,
    Count,
}

pub struct ToolFiles {
    directory: PathBuf,
    repositories_written: Mutex<Option<String>>,
}

fn io_error(error: &std::io::Error) -> GitHubError {
    GitHubError::Other(error.to_string())
}

#[cfg(unix)]
fn private_mode(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn private_mode(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn git_config_count(value: Option<&str>) -> u64 {
    match value {
        Some(text) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) => text.parse::<u64>().unwrap_or(u64::MAX),
        _ => 0,
    }
}

fn own_git_config_parameters(inherited: Option<&str>) -> String {
    [
        format!("m=$(printf '\\047%s\\047' {GIT_USE_HTTP_PATH_KEY}=true)"),
        "case $GIT_CONFIG_PARAMETERS in (*\"$m\"*) a=${GIT_CONFIG_PARAMETERS##*\"$m\"};; (*) a=;; esac".to_owned(),
        format!("a={}$a; GIT_CONFIG_PARAMETERS=${{a# }}; export GIT_CONFIG_PARAMETERS", shell_quote(inherited.unwrap_or(""))),
    ]
    .join("; ")
}

impl ToolFiles {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory, repositories_written: Mutex::new(None) }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn gh_config_directory(&self) -> PathBuf {
        self.directory.join("gh")
    }

    pub fn credential_file(&self) -> PathBuf {
        self.directory.join("token")
    }

    pub fn repositories_file(&self) -> PathBuf {
        self.directory.join("repositories")
    }

    pub fn write(&self, record: &GitHubRecord, entries: &[(String, String)]) -> Result<(), GitHubError> {
        let gh = self.gh_config_directory();
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&gh).map_err(|error| io_error(&error))?;
        private_mode(&self.directory).map_err(|error| io_error(&error))?;
        private_mode(&gh).map_err(|error| io_error(&error))?;
        let hosts = [
            "github.com:".to_owned(),
            "    users:".to_owned(),
            format!("        {}:", record.login),
            format!("            oauth_token: {}", record.access_token),
            "    git_protocol: https".to_owned(),
            format!("    oauth_token: {}", record.access_token),
            format!("    user: {}", record.login),
            String::new(),
        ]
        .join("\n");
        codebot_services::fsutil::write_atomically(&gh.join("hosts.yml"), &hosts, false).map_err(|error| io_error(&error))?;
        codebot_services::fsutil::write_atomically(&self.credential_file(), &record.access_token, false).map_err(|error| io_error(&error))?;
        self.write_repositories(entries)
    }

    pub fn write_repositories(&self, entries: &[(String, String)]) -> Result<(), GitHubError> {
        let content: String = entries.iter().map(|(repository, token)| format!("{repository}\t{token}\n")).collect();
        let mut written = self.repositories_written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.as_deref() == Some(content.as_str()) {
            return Ok(());
        }
        codebot_services::fsutil::write_atomically(&self.repositories_file(), &content, false).map_err(|error| io_error(&error))?;
        *written = Some(content);
        Ok(())
    }

    pub fn remove(&self) {
        *self.repositories_written.lock().unwrap_or_else(PoisonError::into_inner) = None;
        match std::fs::remove_dir_all(&self.directory) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(target: "github-connector", cause = %error, "The GitHub token files could not be removed.");
            }
            _ => {}
        }
    }

    pub fn agent_environment(&self, inherited: &BTreeMap<String, String>, form: GitConfigForm) -> Vec<(String, String)> {
        let slashes = |path: PathBuf| path.to_string_lossy().replace('\\', "/");
        let token_file = shell_quote(&slashes(self.credential_file()));
        let repositories_file = shell_quote(&slashes(self.repositories_file()));
        let inherited_git_config = inherited.get("GIT_CONFIG_PARAMETERS").map(String::as_str);
        let first = git_config_count(inherited.get("GIT_CONFIG_COUNT").map(String::as_str));
        let own_gh_config = match inherited.get("GH_CONFIG_DIR") {
            None => "unset GH_CONFIG_DIR".to_owned(),
            Some(directory) => format!("GH_CONFIG_DIR={}; export GH_CONFIG_DIR", shell_quote(directory)),
        };
        let own_git_config = match form {
            GitConfigForm::Count => format!("GIT_CONFIG_COUNT={first}; export GIT_CONFIG_COUNT"),
            GitConfigForm::Parameters => own_git_config_parameters(inherited_git_config),
        };
        let helper = [
            "!f() { test \"$1\" = get || exit 0; p=; s=; h=; u=".to_owned(),
            "while IFS='=' read -r k v; do case $k in (path) p=$v;; (protocol) s=$v;; (host) h=$v;; (username) u=$v;; esac; done".to_owned(),
            format!(
                "t=; test -n \"$p\" && t=$(awk -F '\\t' -v r=\"$p\" 'BEGIN {{ sub(/\\/+$/, \"\", r); sub(/\\.git$/, \"\", r) }} tolower($1) == tolower(r) {{ print $2; exit }}' {repositories_file} 2>/dev/null)"
            ),
            format!(
                "test -n \"$t\" || {{ o=$({{ printf 'protocol=%s\\nhost=%s\\n' \"$s\" \"$h\"; test -z \"$p\" || printf 'path=%s\\n' \"$p\"; test -z \"$u\" || printf 'username=%s\\n' \"$u\"; echo; }} | ({own_gh_config}; {own_git_config}; GIT_ASKPASS= SSH_ASKPASS= GIT_TERMINAL_PROMPT=0 GCM_INTERACTIVE=never exec git credential fill) 2>/dev/null) || o="
            ),
            "c=$(printf '%s\\n' \"$o\" | while IFS= read -r l; do case $l in (username=?*|password=?*) printf '%s\\n' \"$l\";; esac; done)".to_owned(),
            "case $c in (*password=*) printf '%s\\n' \"$c\"; exit 0;; esac; }".to_owned(),
            "echo username=x-access-token; printf 'password='".to_owned(),
            format!("if test -n \"$t\"; then printf '%s' \"$t\"; else cat {token_file}; fi; echo; }}; f"),
        ]
        .join("; ");
        let settings = [(GIT_CREDENTIAL_KEY, String::new()), (GIT_CREDENTIAL_KEY, helper), (GIT_USE_HTTP_PATH_KEY, "true".to_owned())];
        let gh_config = self.gh_config_directory().to_string_lossy().into_owned();
        match form {
            GitConfigForm::Count => {
                let mut environment = vec![
                    ("GH_CONFIG_DIR".to_owned(), gh_config),
                    ("GIT_CONFIG_COUNT".to_owned(), first.saturating_add(settings.len() as u64).to_string()),
                ];
                for (offset, (key, value)) in settings.into_iter().enumerate() {
                    let index = first.saturating_add(offset as u64);
                    environment.push((format!("GIT_CONFIG_KEY_{index}"), key.to_owned()));
                    environment.push((format!("GIT_CONFIG_VALUE_{index}"), value));
                }
                environment
            }
            GitConfigForm::Parameters => {
                let mut parts: Vec<String> = inherited_git_config.filter(|value| !value.is_empty()).map(str::to_owned).into_iter().collect();
                parts.extend(settings.iter().map(|(key, value)| shell_quote(&format!("{key}={value}"))));
                vec![("GH_CONFIG_DIR".to_owned(), gh_config), ("GIT_CONFIG_PARAMETERS".to_owned(), parts.join(" "))]
            }
        }
    }
}

pub fn mcp_server(url: Option<String>) -> Value {
    json!({
        "id": MCP_SERVER_ID,
        "name": MCP_SERVER_NAME,
        "transport": "http",
        "enabled": true,
        "command": "",
        "args": [],
        "env": [],
        "envPassthrough": [],
        "workingDirectory": "",
        "url": url.unwrap_or_else(|| MCP_SERVER_URL.to_owned()),
        "headers": [],
    })
}
