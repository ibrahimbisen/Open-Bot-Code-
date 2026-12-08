//! Port of src/main/explorer/explorer-git.ts. Shells out to `git` with the same arguments, environment,
//! timeout (20 s) and output cap (32 MiB) as the TypeScript code, and parses the same formats.
use crate::error::{Error, Reason, Result, text};
use crate::limits;
use crate::paths::{self, Root, is_inside, normalize, resolve_inside, resolve_nearest, s};
use crate::text::decode_text;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const GIT_OUTPUT_BYTES: usize = 32 * 1_024 * 1_024;
const BINARY_SNIFF_BYTES: usize = 8_000;
const FIELD: char = '\u{1f}';

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum State {
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "not-repository")]
    NotRepository,
    #[serde(rename = "git-missing")]
    GitMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
    Ignored,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusInput {
    pub root: String,
    pub ignored: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct LogInput {
    pub root: String,
    pub skip: u64,
    pub limit: u64,
}
#[derive(Debug, Clone, Deserialize)]
pub struct CommitInput {
    pub root: String,
    pub hash: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct DiffInput {
    pub root: String,
    pub path: String,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(rename = "originalPath", default)]
    pub original_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Branch {
    pub name: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GitFile {
    pub path: String,
    #[serde(rename = "relativePath")]
    pub relative_path: String,
    pub index: Option<Change>,
    pub worktree: Option<Change>,
    #[serde(rename = "originalPath")]
    pub original_path: Option<String>,
    pub directory: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: State,
    pub root: String,
    pub repository: Option<String>,
    pub branch: Option<Branch>,
    pub files: Vec<GitFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Commit {
    pub hash: String,
    #[serde(rename = "shortHash")]
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    #[serde(rename = "authoredAt")]
    pub authored_at: u64,
    pub refs: Vec<String>,
    pub parents: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Log {
    pub state: State,
    pub commits: Vec<Commit>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommitFile {
    pub path: String,
    #[serde(rename = "relativePath")]
    pub relative_path: String,
    pub change: Change,
    #[serde(rename = "originalPath")]
    pub original_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitFiles {
    pub state: State,
    pub files: Vec<CommitFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diff {
    pub state: State,
    pub path: String,
    pub original: Option<String>,
    pub modified: Option<String>,
    pub binary: bool,
    #[serde(rename = "tooLarge")]
    pub too_large: bool,
}

enum Failure {
    Unavailable(State),
    TooLarge,
    Error(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure::Error(error)
    }
}
impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Failure::Error(error.into())
    }
}

struct GitResult {
    stdout: Vec<u8>,
    stderr: String,
    code: i32,
}

struct Repository {
    root: PathBuf,
    top: PathBuf,
}

fn git_text(value: &str) -> String {
    if value.encode_utf16().count() > limits::GIT_TEXT {
        let mut kept: Vec<u16> = value.encode_utf16().take(limits::GIT_TEXT - 1).collect();
        kept.push(0x2026);
        String::from_utf16_lossy(&kept)
    } else {
        value.to_owned()
    }
}

fn change_from_code(code: char) -> Option<Change> {
    match code {
        'A' | 'C' => Some(Change::Added),
        'M' | 'T' => Some(Change::Modified),
        'D' => Some(Change::Deleted),
        'R' => Some(Change::Renamed),
        'U' => Some(Change::Conflicted),
        _ => None,
    }
}

fn join_slashed(top: &Path, relative: &str) -> String {
    let mut path = top.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
    }
    s(&path)
}

/// `parts.slice(n).join(" ")`.
fn tail(parts: &[&str], from: usize) -> String {
    parts.get(from..).map(|p| p.join(" ")).unwrap_or_default()
}

pub fn parse_git_status(output: &str, top: &Path) -> (Branch, Vec<GitFile>) {
    let mut branch = Branch::default();
    let mut files = Vec::new();
    let records: Vec<&str> = output.split('\0').collect();
    let file_at = |relative: &str, index: Option<Change>, worktree: Option<Change>, original: Option<&str>| {
        let directory = relative.ends_with('/');
        let clean = if directory { &relative[..relative.len() - 1] } else { relative };
        GitFile {
            path: join_slashed(top, clean),
            relative_path: clean.to_owned(),
            index,
            worktree,
            original_path: original.map(|o| join_slashed(top, o)),
            directory,
        }
    };
    let mut at = 0;
    while at < records.len() {
        let record = records[at];
        if let Some(oid) = record.strip_prefix("# branch.oid ") {
            branch.head = if oid == "(initial)" { None } else { Some(oid.chars().take(12).collect()) };
        } else if let Some(name) = record.strip_prefix("# branch.head ") {
            branch.name = if name == "(detached)" { None } else { Some(git_text(name)) };
        } else if let Some(upstream) = record.strip_prefix("# branch.upstream ") {
            branch.upstream = Some(git_text(upstream));
        } else if let Some(ab) = record.strip_prefix("# branch.ab ") {
            let parsed = ab.strip_prefix('+').and_then(|rest| rest.split_once(" -")).and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)));
            let (ahead, behind) = parsed.unwrap_or((0, 0));
            branch.ahead = ahead;
            branch.behind = behind;
        } else if record.starts_with("1 ") {
            let parts: Vec<&str> = record.split(' ').collect();
            let path = tail(&parts, 8);
            let state: Vec<char> = parts.get(1).copied().unwrap_or("..").chars().collect();
            files.push(file_at(&path, state.first().and_then(|c| change_from_code(*c)), state.get(1).and_then(|c| change_from_code(*c)), None));
        } else if record.starts_with("2 ") {
            let parts: Vec<&str> = record.split(' ').collect();
            let path = tail(&parts, 9);
            let state: Vec<char> = parts.get(1).copied().unwrap_or("..").chars().collect();
            let original = records.get(at + 1).copied().unwrap_or("");
            at += 1;
            files.push(file_at(&path, state.first().and_then(|c| change_from_code(*c)), state.get(1).and_then(|c| change_from_code(*c)), Some(original)));
        } else if record.starts_with("u ") {
            let parts: Vec<&str> = record.split(' ').collect();
            files.push(file_at(&tail(&parts, 10), Some(Change::Conflicted), Some(Change::Conflicted), None));
        } else if let Some(path) = record.strip_prefix("? ") {
            files.push(file_at(path, None, Some(Change::Untracked), None));
        } else if let Some(path) = record.strip_prefix("! ") {
            files.push(file_at(path, None, Some(Change::Ignored), None));
        }
        at += 1;
    }
    (branch, files)
}

pub fn parse_git_log(output: &str) -> Vec<Commit> {
    let mut commits = Vec::new();
    for record in output.split('\0') {
        let record = record.trim_start_matches('\n');
        let fields: Vec<&str> = record.split(FIELD).collect();
        let (Some(hash), Some(short), Some(seconds), Some(refs), Some(parents)) = (fields.first(), fields.get(1), fields.get(3), fields.get(4), fields.get(5)) else {
            continue;
        };
        if hash.is_empty() || short.is_empty() {
            continue;
        }
        let author = fields.get(2).copied().unwrap_or("");
        let subject = fields.get(6..).map(|f| f.join(&FIELD.to_string())).unwrap_or_default();
        commits.push(Commit {
            hash: (*hash).to_owned(),
            short_hash: (*short).to_owned(),
            subject: git_text(&subject),
            author: git_text(author),
            authored_at: seconds.parse::<f64>().map(|n| (n * 1_000.0) as u64).unwrap_or(0),
            refs: refs.split(", ").map(|r| git_text(r.trim())).filter(|r| !r.is_empty()).take(limits::GIT_REFS).collect(),
            parents: parents.split(' ').filter(|p| !p.is_empty()).take(limits::GIT_PARENTS).map(str::to_owned).collect(),
        });
    }
    commits
}

pub fn parse_git_name_status(output: &str, top: &Path) -> Vec<CommitFile> {
    let mut files = Vec::new();
    let records: Vec<&str> = output.split('\0').collect();
    let mut at = 0;
    while at < records.len() {
        let code = records[at];
        if code.is_empty() {
            at += 1;
            continue;
        }
        let kind = code.chars().next().unwrap_or(' ');
        if kind == 'R' || kind == 'C' {
            let original = records.get(at + 1).copied().unwrap_or("");
            let path = records.get(at + 2).copied().unwrap_or("");
            at += 3;
            if path.is_empty() {
                continue;
            }
            files.push(CommitFile {
                path: join_slashed(top, path),
                relative_path: path.to_owned(),
                change: if kind == 'R' { Change::Renamed } else { Change::Added },
                original_path: if kind == 'R' { Some(join_slashed(top, original)) } else { None },
            });
            continue;
        }
        let path = records.get(at + 1).copied().unwrap_or("");
        at += 2;
        if path.is_empty() {
            continue;
        }
        files.push(CommitFile {
            path: join_slashed(top, path),
            relative_path: path.to_owned(),
            change: change_from_code(kind).unwrap_or(Change::Modified),
            original_path: None,
        });
    }
    files
}

#[derive(Clone)]
pub struct Git {
    pub command: String,
    /// Replaces PATH for the git process (TS `gitSearchPath`).
    pub search_path: Option<String>,
}

enum Blob {
    Missing,
    TooLarge,
    Bytes(Vec<u8>),
}

impl Git {
    pub fn new(command: impl Into<String>, search_path: Option<String>) -> Self {
        Self { command: command.into(), search_path }
    }

    async fn run(&self, cwd: &Path, args: &[String], max: usize) -> std::result::Result<GitResult, Failure> {
        let mut command = Command::new(&self.command);
        command
            .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never")
            .env("LC_ALL", "C");
        if let Some(path) = &self.search_path {
            command.env("PATH", path);
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(Failure::Unavailable(State::GitMissing)),
            Err(error) => return Err(error.into()),
        };
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let work = async {
            let read_out = async {
                let mut bytes = Vec::new();
                (&mut stdout).take(max as u64 + 1).read_to_end(&mut bytes).await.map(|_| bytes)
            };
            let read_err = async {
                let mut bytes = Vec::new();
                stderr.read_to_end(&mut bytes).await.map(|_| bytes)
            };
            let (out, err) = tokio::join!(read_out, read_err);
            let out = out?;
            if out.len() > max {
                return Ok::<_, std::io::Error>(None);
            }
            let status = child.wait().await?;
            Ok(Some((out, err?, status.code().unwrap_or(-1))))
        };
        match tokio::time::timeout(GIT_TIMEOUT, work).await {
            Err(_) => Err(Failure::Error(Error::Other(text::GIT_TIMEOUT.to_owned()))),
            Ok(Err(error)) => Err(error.into()),
            Ok(Ok(None)) => Err(Failure::TooLarge),
            Ok(Ok(Some((stdout, stderr, code)))) => Ok(GitResult { stdout, stderr: String::from_utf8_lossy(&stderr).into_owned(), code }),
        }
    }

    fn failure(result: &GitResult) -> Failure {
        if result.stderr.to_lowercase().contains("not a git repository") {
            return Failure::Unavailable(State::NotRepository);
        }
        let line = result.stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let detail = git_text(line.strip_prefix("fatal: ").unwrap_or(line));
        Failure::Error(Error::Other(format!("Git reported an error: {detail}")))
    }

    async fn output(&self, cwd: &Path, args: &[&str]) -> std::result::Result<String, Failure> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let result = self.run(cwd, &args, GIT_OUTPUT_BYTES).await?;
        if result.code != 0 {
            return Err(Self::failure(&result));
        }
        Ok(String::from_utf8_lossy(&result.stdout).into_owned())
    }

    async fn repository(&self, roots: &[Root], root_input: &str) -> std::result::Result<Repository, Failure> {
        let resolved = resolve_inside(roots, root_input)?;
        if !roots.iter().any(|r| Path::new(&r.path) == resolved.real) {
            return Err(Error::outside().into());
        }
        let out = self.output(&resolved.real, &["rev-parse", "--show-toplevel"]).await?;
        let top = out.strip_suffix('\n').map(|t| t.strip_suffix('\r').unwrap_or(t)).unwrap_or(&out);
        if top.is_empty() {
            return Err(Failure::Unavailable(State::NotRepository));
        }
        Ok(Repository { root: resolved.real, top: normalize(Path::new(top)) })
    }

    async fn blob(&self, repo: &Repository, revision: &str, path: &Path) -> std::result::Result<Blob, Failure> {
        let relative = path.strip_prefix(&repo.top).unwrap_or(path);
        let slashed: Vec<String> = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let object = format!("{revision}:{}", slashed.join("/"));
        match self.run(&repo.top, &["cat-file".into(), "blob".into(), object], limits::GIT_DIFF_BYTES).await {
            Ok(result) if result.code == 0 => Ok(Blob::Bytes(result.stdout)),
            Ok(_) => Ok(Blob::Missing),
            Err(Failure::TooLarge) => Ok(Blob::TooLarge),
            Err(other) => Err(other),
        }
    }

    async fn working_file(path: &Path) -> std::result::Result<Blob, Failure> {
        match tokio::fs::metadata(path).await {
            Ok(meta) if !meta.is_file() => Ok(Blob::Missing),
            Ok(meta) if meta.len() > limits::GIT_DIFF_BYTES as u64 => Ok(Blob::TooLarge),
            Ok(_) => Ok(Blob::Bytes(tokio::fs::read(path).await?)),
            Err(error) if crate::error::is_missing_io(&error) => Ok(Blob::Missing),
            Err(error) => Err(error.into()),
        }
    }

    async fn parents(&self, repo: &Repository, hash: &str) -> std::result::Result<Vec<String>, Failure> {
        let line = self.output(&repo.top, &["rev-list", "--parents", "-n", "1", hash, "--"]).await?;
        Ok(line.trim().split(' ').skip(1).map(str::to_owned).collect())
    }

    pub async fn status(&self, roots: &[Root], input: &StatusInput) -> Result<Status> {
        let attempt = async {
            let repo = self.repository(roots, &input.root).await?;
            let ignored = if input.ignored { "--ignored=matching" } else { "--ignored=no" };
            let text = self
                .output(&repo.root, &["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=normal", ignored, "--", "."])
                .await?;
            let (branch, parsed) = parse_git_status(&text, &repo.top);
            let files: Vec<GitFile> = parsed.into_iter().filter(|f| is_inside(&repo.root, Path::new(&f.path))).collect();
            let truncated = files.len() > limits::GIT_FILES;
            Ok::<_, Failure>(Status {
                state: State::Ready,
                root: s(&repo.root),
                repository: Some(s(&repo.top)),
                branch: Some(branch),
                files: files.into_iter().take(limits::GIT_FILES).collect(),
                truncated,
            })
        };
        guarded(attempt, |state| Status { state, root: input.root.clone(), repository: None, branch: None, files: vec![], truncated: false }).await
    }

    pub async fn log(&self, roots: &[Root], input: &LogInput) -> Result<Log> {
        let attempt = async {
            let repo = self.repository(roots, &input.root).await?;
            let mut args: Vec<String> = vec![
                "log".into(),
                "-z".into(),
                "--no-show-signature".into(),
                "--no-color".into(),
                format!("--skip={}", input.skip),
                format!("--max-count={}", input.limit + 1),
                format!("--pretty=tformat:%H{FIELD}%h{FIELD}%an{FIELD}%at{FIELD}%D{FIELD}%P{FIELD}%s"),
            ];
            if repo.root != repo.top {
                args.extend(["--".into(), ".".into()]);
            }
            let result = self.run(&repo.root, &args, GIT_OUTPUT_BYTES).await?;
            if result.code != 0 {
                let lower = result.stderr.to_lowercase();
                if ["does not have any commits yet", "bad default revision", "unknown revision"].iter().any(|m| lower.contains(m)) {
                    return Ok(Log { state: State::Ready, commits: vec![], more: false });
                }
                return Err(Self::failure(&result));
            }
            let mut commits = parse_git_log(&String::from_utf8_lossy(&result.stdout));
            let more = commits.len() as u64 > input.limit;
            commits.truncate(input.limit as usize);
            Ok::<_, Failure>(Log { state: State::Ready, commits, more })
        };
        guarded(attempt, |state| Log { state, commits: vec![], more: false }).await
    }

    pub async fn commit_files(&self, roots: &[Root], input: &CommitInput) -> Result<CommitFiles> {
        let attempt = async {
            let repo = self.repository(roots, &input.root).await?;
            let first = self.parents(&repo, &input.hash).await?.into_iter().next();
            let compared: Vec<String> = match first {
                None => vec!["--root".into(), input.hash.clone()],
                Some(first) => vec![first, input.hash.clone()],
            };
            let mut args: Vec<&str> = vec!["diff-tree", "--no-commit-id", "--name-status", "-r", "-M", "-z"];
            args.extend(compared.iter().map(String::as_str));
            args.extend(["--", "."]);
            let text = self.output(&repo.root, &args).await?;
            let files: Vec<CommitFile> = parse_git_name_status(&text, &repo.top).into_iter().filter(|f| is_inside(&repo.root, Path::new(&f.path))).collect();
            let truncated = files.len() > limits::GIT_COMMIT_FILES;
            Ok::<_, Failure>(CommitFiles { state: State::Ready, files: files.into_iter().take(limits::GIT_COMMIT_FILES).collect(), truncated })
        };
        guarded(attempt, |state| CommitFiles { state, files: vec![], truncated: false }).await
    }

    pub async fn diff(&self, roots: &[Root], input: &DiffInput) -> Result<Diff> {
        let attempt = async {
            let repo = self.repository(roots, &input.root).await?;
            let path = resolve_nearest(roots, &input.path)?;
            let original = match &input.original_path {
                None => path.clone(),
                Some(original) => resolve_nearest(roots, original)?,
            };
            if !is_inside(&repo.top, &path) || !is_inside(&repo.top, &original) {
                return Err(Error::outside().into());
            }
            let first = match &input.hash {
                None => None,
                Some(hash) => self.parents(&repo, hash).await?.into_iter().next(),
            };
            let before = match (&input.hash, &first) {
                (None, _) => self.blob(&repo, "HEAD", &original).await?,
                (Some(_), None) => Blob::Missing,
                (Some(_), Some(first)) => self.blob(&repo, first, &original).await?,
            };
            let after = match &input.hash {
                None => Self::working_file(&path).await?,
                Some(hash) => self.blob(&repo, hash, &path).await?,
            };
            let too_large = matches!(before, Blob::TooLarge) || matches!(after, Blob::TooLarge);
            enum Side {
                None,
                Binary,
                Text(String),
            }
            let side = |blob: &Blob| match blob {
                Blob::Missing | Blob::TooLarge => Side::None,
                Blob::Bytes(bytes) => {
                    if bytes.iter().take(BINARY_SNIFF_BYTES).any(|&b| b == 0) {
                        Side::Binary
                    } else {
                        decode_text(bytes, false).map_or(Side::Binary, |d| Side::Text(d.content))
                    }
                }
            };
            let (a, b) = (side(&before), side(&after));
            let binary = matches!(a, Side::Binary) || matches!(b, Side::Binary);
            let shown = |side: Side| match side {
                Side::Text(text) if !binary && !too_large => Some(text),
                _ => None,
            };
            Ok::<_, Failure>(Diff { state: State::Ready, path: input.path.clone(), original: shown(a), modified: shown(b), binary, too_large })
        };
        guarded(attempt, |state| Diff { state, path: input.path.clone(), original: None, modified: None, binary: false, too_large: false }).await
    }
}

async fn guarded<T>(attempt: impl std::future::Future<Output = std::result::Result<T, Failure>>, unavailable: impl FnOnce(State) -> T) -> Result<T> {
    match attempt.await {
        Ok(value) => Ok(value),
        Err(Failure::Unavailable(state)) => Ok(unavailable(state)),
        Err(Failure::TooLarge) => Err(Error::Other("Git output was too large.".into())),
        Err(Failure::Error(error)) => Err(error),
    }
}

#[allow(dead_code)]
fn _unused(_: Reason) {
    let _ = paths::s;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status() {
        let out = "# branch.oid 0123456789abcdef0123\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 a b src/a b.ts\0\
2 R. N... 100644 100644 100644 a b R100 new.ts\0old.ts\0\
? dir/\0! junk.log\0u UU N... 1 1 1 1 a b c conflict.ts\0";
        let (branch, files) = parse_git_status(out, Path::new("/repo"));
        assert_eq!(branch.name.as_deref(), Some("main"));
        assert_eq!((branch.ahead, branch.behind), (2, 1));
        assert_eq!(branch.head.as_deref(), Some("0123456789ab"));
        assert_eq!(files.len(), 5);
        assert_eq!(files[0].relative_path, "src/a b.ts");
        assert_eq!((files[0].index, files[0].worktree), (None, Some(Change::Modified)));
        assert_eq!(files[1].original_path.as_deref(), Some("/repo/old.ts"));
        assert!(files[2].directory && files[2].relative_path == "dir");
        assert_eq!(files[3].worktree, Some(Change::Ignored));
        assert_eq!(files[4].index, Some(Change::Conflicted));
    }

    #[test]
    fn parses_log_and_name_status() {
        let f = FIELD;
        let out = format!("h1{f}h{f}Ann{f}100{f}HEAD -> main, tag: v1{f}p1 p2{f}Fix: a{f}b\0\nh2{f}i{f}Bob{f}200{f}{f}{f}Two\0");
        let commits = parse_git_log(&out);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].authored_at, 100_000);
        assert_eq!(commits[0].refs, vec!["HEAD -> main", "tag: v1"]);
        assert_eq!(commits[0].parents, vec!["p1", "p2"]);
        assert_eq!(commits[0].subject, format!("Fix: a{f}b"));
        let files = parse_git_name_status("M\0a.ts\0R090\0old.ts\0new.ts\0D\0gone.ts\0", Path::new("/r"));
        assert_eq!(files.len(), 3);
        assert_eq!(files[1].change, Change::Renamed);
        assert_eq!(files[1].original_path.as_deref(), Some("/r/old.ts"));
        assert_eq!(files[2].change, Change::Deleted);
    }
}
