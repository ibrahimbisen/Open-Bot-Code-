//! The checks of an install folder (provider-runtime-manager.ts): `verifyInstalledRuntime`, the verification record
//! that lets a later start skip the hashes (`.<version>.verified.json`), the install record of a newer release
//! (`codebot-install.json`) and the folder moves and locks of `#commitEffect`.
use crate::archive::{blocking, exec_file, is_safe_link_target};
use crate::descriptors::{self, INSTALL_RECORD, RuntimeSpec};
use crate::failure::{Failure, Result};
use crate::files;
use crate::lock::RuntimeLock;
use crate::providers::is_managed_tool_runtime;
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const VERIFICATION_RECORD_LAYOUT: u64 = 1;
const INSTALL_RECORD_LINK: &str = "link:";
const STALE_STAGING_MS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;
const DEFAULT_VERSION_OUTPUT_LIMIT: usize = 1024 * 1024;

/// Whether a provider is used here (`runsHere` of the manager).
pub type ProviderOn<'a> = &'a (dyn Fn(&str) -> bool + Send + Sync);

/// `RuntimeVerification`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub key: String,
    pub version_checked: bool,
    pub files: Vec<String>,
}

impl Verification {
    fn to_json(&self) -> Value {
        json!({ "key": self.key, "versionChecked": self.version_checked, "files": self.files })
    }
}

fn pattern(cell: &'static OnceLock<Regex>, source: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(source).expect("verify pattern"))
}

/// `unsupportedKernelReason(output)` of agent-client.ts.
pub fn unsupported_kernel_reason(output: &str) -> Option<&'static str> {
    static PAGES: OnceLock<Regex> = OnceLock::new();
    static IPV6: OnceLock<Regex> = OnceLock::new();
    if pattern(&PAGES, r"(?-u:\b)page-size\.cc(?-u:\b)|(?-u:\b)Compile-time page size does not match(?-u:\b)").is_match(output) {
        return Some("error.provider.largeMemoryPages");
    }
    if pattern(&IPV6, r"(?-u:\b)(?:AF_INET6|enforce_kernel_ipv6_support)(?-u:\b)").is_match(output) {
        return Some("error.provider.ipv6Missing");
    }
    None
}

/// `reportsMissingProcessorFeature(output, illegalInstruction)` of agent-client.ts.
pub fn reports_missing_processor_feature(output: &str, illegal_instruction: bool) -> bool {
    static BUN: OnceLock<Regex> = OnceLock::new();
    static ANY: OnceLock<Regex> = OnceLock::new();
    pattern(&BUN, r"(?i)\bthis CPU is missing \S+ support,? (?:which|that) Bun requires\b").is_match(output)
        || (illegal_instruction
            && pattern(&ANY, r"(?i)\bcompiled with \S+ enabled, but this feature is not available\b").is_match(output))
}

/// `unsupportedProcessorFailure(runtime, failure)`.
fn unsupported_processor_failure(runtime: &str, failure: Failure) -> Failure {
    let Some(stderr) = failure.stderr.clone() else { return failure };
    if is_managed_tool_runtime(runtime) {
        return failure;
    }
    if let Some(kernel) = unsupported_kernel_reason(&stderr) {
        return Failure::caused(crate::texts::text(kernel), failure);
    }
    if !failure.illegal_instruction && !reports_missing_processor_feature(&stderr, false) {
        return failure;
    }
    Failure::caused(crate::texts::text("error.provider.cpuUnsupported"), failure)
}

/// `windowsBlockedFailure(runtime, failure)`: Windows refused to start the CLI (Smart App Control, an antivirus).
fn windows_blocked_failure(runtime: &str, failure: Failure) -> Failure {
    if !cfg!(windows)
        || is_managed_tool_runtime(runtime)
        || failure.code.as_deref() != Some("UNKNOWN")
        || !failure.message.starts_with("spawn ")
    {
        return failure;
    }
    Failure::caused(crate::texts::text("error.provider.windowsBlocked"), failure)
}

/// `verifyInstalledRuntime(root, spec, lock, isProviderOn)`.
pub async fn verify_installed(root: &Path, spec: &RuntimeSpec, lock: &RuntimeLock, is_on: ProviderOn<'_>) -> Result<()> {
    let executable = root.join("bin").join(&spec.executable_name);
    let path = executable.clone();
    blocking(move || files::access(&path)).await?;
    if spec.latest {
        verify_install_record(root, spec).await?;
    } else {
        descriptors::verify(root, spec, lock).await?;
    }
    if !is_managed_tool_runtime(spec.runtime) && !is_on(spec.runtime) {
        return Ok(());
    }
    let output = match descriptors::version_file(spec.runtime) {
        Some(file) => {
            let path = root.join(file);
            blocking(move || files::read_text(&path)).await?
        }
        None => {
            let environment: Vec<(String, String)> = descriptors::version_environment(spec.runtime)
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect();
            exec_file(&executable, &["--version".to_owned()], &environment, DEFAULT_VERSION_OUTPUT_LIMIT)
                .await
                .map_err(|failure| windows_blocked_failure(spec.runtime, unsupported_processor_failure(spec.runtime, failure)))?
                .stdout
        }
    };
    if descriptors::parse_version(spec.runtime, &output)? != spec.version {
        return Err(Failure::text("error.provider.unexpectedVersion"));
    }
    Ok(())
}

/// `verificationKey(spec, lock)`.
pub fn verification_key(spec: &RuntimeSpec, lock: &RuntimeLock) -> String {
    let subject = if spec.latest {
        json!([VERIFICATION_RECORD_LAYOUT, spec.runtime, spec.target.as_str(), spec.version, spec.source(), spec.executable_name])
    } else {
        json!([VERIFICATION_RECORD_LAYOUT, spec.to_json(), lock.entry(spec.runtime)])
    };
    hex::encode(sha2::Sha256::digest(subject.to_string().as_bytes()))
}

fn version_check_required(spec: &RuntimeSpec, is_on: ProviderOn<'_>) -> bool {
    is_managed_tool_runtime(spec.runtime) || is_on(spec.runtime)
}

fn verification_covers(verification: Option<&Verification>, key: &str, version_checked: bool, files: Option<&[String]>) -> bool {
    match (verification, files) {
        (Some(verification), Some(files)) => {
            verification.key == key
                && (verification.version_checked || !version_checked)
                && verification.files.join("\n") == files.join("\n")
        }
        _ => false,
    }
}

/// `verifyRuntimeFiles(root, spec, lock, isProviderOn, before)`.
pub async fn verify_runtime_files(
    root: &Path,
    spec: &RuntimeSpec,
    lock: &RuntimeLock,
    is_on: ProviderOn<'_>,
    before: Option<Vec<String>>,
) -> Result<Option<Verification>> {
    verify_installed(root, spec, lock, is_on).await?;
    let Some(before) = before else { return Ok(None) };
    let after = fingerprint(root.to_path_buf()).await?;
    match after {
        Some(after) if after.join("\n") == before.join("\n") => Ok(Some(Verification {
            key: verification_key(spec, lock),
            version_checked: version_check_required(spec, is_on),
            files: after,
        })),
        _ => {
            tracing::info!(target: "provider-runtimes", runtime = spec.runtime, version = %spec.version, "Provider runtime files changed during the check.");
            Ok(None)
        }
    }
}

/// `verifyChangedRuntime(root, spec, lock, isProviderOn, verified)`: the full check only when the folder changed since
/// the last recorded check.
pub async fn verify_changed(
    root: &Path,
    spec: &RuntimeSpec,
    lock: &RuntimeLock,
    is_on: ProviderOn<'_>,
    verified: Option<Verification>,
) -> Result<()> {
    let record_path = record_path(root);
    let key = verification_key(spec, lock);
    let version_checked = version_check_required(spec, is_on);
    let before = fingerprint(root.to_path_buf()).await?;
    if verification_covers(verified.as_ref(), &key, version_checked, before.as_deref()) {
        if let Some(verified) = verified {
            write_record(record_path, verified).await;
        }
        return Ok(());
    }
    let saved = read_record(record_path.clone()).await;
    if verification_covers(saved.as_ref(), &key, version_checked, before.as_deref()) {
        return Ok(());
    }
    if let Some(checked) = verify_runtime_files(root, spec, lock, is_on, before).await? {
        write_record(record_path, checked).await;
    }
    Ok(())
}

async fn read_record(path: PathBuf) -> Option<Verification> {
    blocking(move || Ok(files::read_text(&path).ok().and_then(|text| parse_record(&text)))).await.ok().flatten()
}

/// `parseVerificationRecord(text)`.
fn parse_record(text: &str) -> Option<Verification> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let key = object.get("key")?.as_str()?.to_owned();
    let version_checked = object.get("versionChecked")?.as_bool()?;
    let files = object
        .get("files")?
        .as_array()?
        .iter()
        .map(|file| file.as_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()?;
    Some(Verification { key, version_checked, files })
}

/// `writeVerificationRecord(recordPath, verification)`: a staged file renamed into place; a failure leaves no record.
async fn write_record(path: PathBuf, verification: Verification) {
    let _ = blocking(move || {
        let record = format!("{}\n", verification.to_json());
        let staged = PathBuf::from(format!("{}.{}-{}", path.display(), std::process::id(), files::random_hex()));
        let written = files::write_file(&staged, record.as_bytes(), None).and_then(|()| files::rename(&staged, &path));
        if written.is_err() {
            let _ = files::rm_rf(&staged);
        }
        Ok(())
    })
    .await;
}

/// `verificationRecordPath(root)`.
pub fn record_path(root: &Path) -> PathBuf {
    let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    root.parent().unwrap_or(Path::new("")).join(format!(".{name}.verified.json"))
}

/// `runtimeFingerprint(root)`: one line per file and link (path, size, times, inode, device), sorted; `None` when the
/// folder holds anything else.
pub async fn fingerprint(root: PathBuf) -> Result<Option<Vec<String>>> {
    blocking(move || fingerprint_now(&root, "")).await
}

fn fingerprint_now(root: &Path, prefix: &str) -> Result<Option<Vec<String>>> {
    let folder = if prefix.is_empty() { root.to_path_buf() } else { files::join_relative(root, prefix) };
    let entries = std::fs::read_dir(&folder).map_err(|error| Failure::io(&error, "scandir", Some(&folder)))?;
    let mut lines = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Failure::io(&error, "scandir", Some(&folder)))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let full = files::join_relative(root, &path);
        let kind = entry.file_type().map_err(|error| Failure::io(&error, "lstat", Some(&full)))?;
        if kind.is_dir() {
            match fingerprint_now(root, &path)? {
                Some(nested) => lines.extend(nested),
                None => return Ok(None),
            }
        } else if kind.is_file() {
            let info = std::fs::symlink_metadata(&full).map_err(|error| Failure::io(&error, "lstat", Some(&full)))?;
            let (modified, changed, inode, device) = stat_fields(&info);
            lines.push([path, info.len().to_string(), modified, changed, inode, device].join("\0"));
        } else if kind.is_symlink() {
            let info = std::fs::symlink_metadata(&full).map_err(|error| Failure::io(&error, "lstat", Some(&full)))?;
            let target = std::fs::read_link(&full).map_err(|error| Failure::io(&error, "readlink", Some(&full)))?;
            let (_, changed, inode, device) = stat_fields(&info);
            lines.push([path, "link".to_owned(), target.to_string_lossy().into_owned(), changed, inode, device].join("\0"));
        } else {
            return Ok(None);
        }
    }
    lines.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(Some(lines))
}

/// `mtimeNs`, `ctimeNs` (empty on Windows), `ino` and `dev` of a bigint `lstat`.
#[cfg(unix)]
fn stat_fields(info: &std::fs::Metadata) -> (String, String, String, String) {
    use std::os::unix::fs::MetadataExt;
    let nanos = |seconds: i64, nanos: i64| (i128::from(seconds) * 1_000_000_000 + i128::from(nanos)).to_string();
    (nanos(info.mtime(), info.mtime_nsec()), nanos(info.ctime(), info.ctime_nsec()), info.ino().to_string(), info.dev().to_string())
}

#[cfg(not(unix))]
fn stat_fields(info: &std::fs::Metadata) -> (String, String, String, String) {
    let modified = info
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    (modified.to_string(), String::new(), "0".to_owned(), "0".to_owned())
}

struct InstalledFile {
    path: String,
    link: Option<String>,
}

/// `installedFiles(root)`: every file (and safe link) under the folder except the install record.
fn installed_files(root: &Path, prefix: &str) -> Result<Vec<InstalledFile>> {
    let folder = if prefix.is_empty() { root.to_path_buf() } else { files::join_relative(root, prefix) };
    let entries = std::fs::read_dir(&folder).map_err(|error| Failure::io(&error, "scandir", Some(&folder)))?;
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Failure::io(&error, "scandir", Some(&folder)))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let full = files::join_relative(root, &path);
        let kind = entry.file_type().map_err(|error| Failure::io(&error, "lstat", Some(&full)))?;
        if kind.is_dir() {
            out.extend(installed_files(root, &path)?);
        } else if kind.is_symlink() {
            let link = std::fs::read_link(&full).map_err(|error| Failure::io(&error, "readlink", Some(&full)))?;
            let link = link.to_string_lossy().into_owned();
            if !is_safe_link_target(&link) {
                return Err(Failure::text("error.provider.runtimeSpecialFile"));
            }
            out.push(InstalledFile { path, link: Some(link) });
        } else if !kind.is_file() {
            return Err(Failure::text("error.provider.runtimeSpecialFile"));
        } else if path != INSTALL_RECORD {
            out.push(InstalledFile { path, link: None });
        }
    }
    Ok(out)
}

fn file_entry(root: &Path, file: &InstalledFile) -> Result<String> {
    match &file.link {
        Some(link) => Ok(format!("{INSTALL_RECORD_LINK}{link}")),
        None => files::sha256_file(&files::join_relative(root, &file.path)),
    }
}

/// `writeInstallRecord(root, spec)`.
pub async fn write_install_record(root: &Path, spec: &RuntimeSpec) -> Result<()> {
    let root = root.to_path_buf();
    let (runtime, version, target) = (spec.runtime, spec.version.clone(), spec.target.as_str());
    blocking(move || {
        let mut recorded = Map::new();
        for file in installed_files(&root, "")? {
            recorded.insert(file.path.clone(), Value::from(file_entry(&root, &file)?));
        }
        let record = json!({ "layoutVersion": 1, "runtime": runtime, "version": version, "target": target, "files": recorded });
        files::write_file(&root.join(INSTALL_RECORD), format!("{record}\n").as_bytes(), None)
    })
    .await
}

/// `verifyInstallRecord(root, spec)`.
pub async fn verify_install_record(root: &Path, spec: &RuntimeSpec) -> Result<()> {
    let root = root.to_path_buf();
    let (runtime, version, target) = (spec.runtime, spec.version.clone(), spec.target.as_str());
    blocking(move || {
        let text = files::read_text(&root.join(INSTALL_RECORD))?;
        let record: Value = serde_json::from_str(&text).map_err(|error| Failure::named("SyntaxError", error.to_string()))?;
        let recorded = record.as_object().filter(|object| {
            object.get("layoutVersion").and_then(Value::as_f64) == Some(1.0)
                && object.get("runtime").and_then(Value::as_str) == Some(runtime)
                && object.get("version").and_then(Value::as_str) == Some(version.as_str())
                && object.get("target").and_then(Value::as_str) == Some(target)
        });
        let Some(recorded) = recorded.and_then(|object| object.get("files")).and_then(Value::as_object) else {
            return Err(Failure::text("error.provider.installRecordMismatch"));
        };
        let installed = installed_files(&root, "")?;
        if installed.len() != recorded.len() {
            return Err(Failure::text("error.provider.runtimeChecksum"));
        }
        for file in &installed {
            let Some(expected) = recorded.get(&file.path).and_then(Value::as_str) else {
                return Err(Failure::text("error.provider.runtimeChecksum"));
            };
            if file_entry(&root, file)? != expected {
                return Err(Failure::text("error.provider.runtimeChecksum"));
            }
        }
        Ok(())
    })
    .await
}

/// `renameIfVacant(from, to, waits)`: false when the destination is taken; tries again while a file is held.
pub async fn rename_if_vacant(from: &Path, to: &Path, waits: &[Duration]) -> Result<bool> {
    let mut attempt = 0;
    loop {
        let (source, target) = (from.to_path_buf(), to.to_path_buf());
        match blocking(move || files::rename(&source, &target)).await {
            Ok(()) => return Ok(true),
            Err(failure) => match failure.code.as_deref() {
                Some("ENOTEMPTY" | "EEXIST") => return Ok(false),
                Some("EPERM" | "EACCES" | "EBUSY") => {
                    let Some(wait) = waits.get(attempt) else { return Ok(false) };
                    if files::exists(to) {
                        return Ok(false);
                    }
                    tokio::time::sleep(*wait).await;
                    attempt += 1;
                }
                _ => return Err(failure),
            },
        }
    }
}

/// `renameIfPresent(from, to)`: false when there is nothing to move.
pub async fn rename_if_present(from: &Path, to: &Path) -> Result<bool> {
    let (source, target) = (from.to_path_buf(), to.to_path_buf());
    match blocking(move || files::rename(&source, &target)).await {
        Ok(()) => Ok(true),
        Err(failure) if failure.code.as_deref() == Some("ENOENT") => Ok(false),
        Err(failure) => Err(failure),
    }
}

async fn read_claim(lock: &Path) -> String {
    let path = lock.join("claim");
    blocking(move || Ok(files::read_text(&path).ok())).await.ok().flatten().map(|text| crate::versions::js_trim(&text).to_owned()).unwrap_or_default()
}

/// `holdsClaim(lock, claim)`.
pub async fn holds_claim(lock: &Path, claim: &str) -> bool {
    read_claim(lock).await == claim
}

/// `HELD_SOURCE_WAITS_MS`: the waits of `renameIfVacant` when no other waits are given.
pub const HELD_SOURCE_WAITS: [Duration; 4] =
    [Duration::from_millis(100), Duration::from_millis(200), Duration::from_millis(400), Duration::from_millis(800)];

/// `holdLock(lock, claim)`.
async fn hold_lock(lock: &Path, claim: &str) -> Result<bool> {
    let parent = lock.parent().unwrap_or(Path::new("")).to_path_buf();
    let staging = parent.join(format!(".replaced-claim-{}", files::random_hex()));
    let (folder, text) = (staging.clone(), format!("{claim}\n"));
    blocking(move || {
        files::mkdir_p(&folder)?;
        files::write_file(&folder.join("claim"), text.as_bytes(), Some(0o600))
    })
    .await?;
    if rename_if_vacant(&staging, lock, &HELD_SOURCE_WAITS).await? {
        return Ok(true);
    }
    let _ = blocking(move || files::rm_rf(&staging)).await;
    Ok(false)
}

/// `takeLock(lock)`: the claim when this process holds the lock folder; a lock left for six hours is taken over.
pub async fn take_lock(lock: &Path) -> Result<Option<String>> {
    let claim = format!("{}-{}", std::process::id(), files::random_hex());
    if hold_lock(lock, &claim).await? {
        return Ok(Some(claim));
    }
    let named = read_claim(lock).await;
    let held = files::modified_ms(lock);
    let Some(held) = held else { return Ok(None) };
    if held > files::now_ms() - STALE_STAGING_MS {
        return Ok(None);
    }
    let parent = lock.parent().unwrap_or(Path::new("")).to_path_buf();
    let aside = parent.join(format!(".replaced-claim-{}", files::random_hex()));
    if !rename_if_present(lock, &aside).await? {
        return Ok(None);
    }
    let moved = read_claim(&aside).await;
    let _ = blocking(move || files::rm_rf(&aside)).await;
    if moved != named {
        return Ok(None);
    }
    Ok(hold_lock(lock, &claim).await?.then_some(claim))
}

/// `releaseLock(lock, claim)`.
pub async fn release_lock(lock: &Path, claim: &str) {
    if !holds_claim(lock, claim).await {
        return;
    }
    let path = lock.to_path_buf();
    let _ = blocking(move || files::rm_rf(&path)).await;
}

/// `digestMatches(path, digest)`.
pub async fn digest_matches(path: &Path, digest: &descriptors::ArchiveDigest) -> Result<bool> {
    let (path, algorithm, hex) = (path.to_path_buf(), digest.algorithm, digest.hex.clone());
    blocking(move || Ok(files::digest_file(&path, algorithm)? == hex)).await
}

/// `measureTree(root).bytes` of storage-usage.ts: the sizes of the files under a folder (at most 100000 entries).
pub fn measure_tree(root: &Path) -> u64 {
    const ENTRY_LIMIT: usize = 100_000;
    let Ok(start) = std::fs::canonicalize(root) else { return 0 };
    if !std::fs::symlink_metadata(&start).is_ok_and(|info| info.is_dir()) {
        return 0;
    }
    let mut pending = vec![start];
    let (mut bytes, mut entries) = (0u64, 0usize);
    while let Some(directory) = pending.pop() {
        let Ok(children) = std::fs::read_dir(&directory) else { continue };
        let mut found = Vec::new();
        for child in children.flatten() {
            entries += 1;
            if entries > ENTRY_LIMIT {
                return bytes;
            }
            let Ok(kind) = child.file_type() else { continue };
            if kind.is_dir() {
                pending.push(child.path());
            } else if kind.is_file() {
                found.push(child.path());
            }
        }
        for file in found {
            bytes += std::fs::symlink_metadata(file).map(|info| if info.is_file() { info.len() } else { 0 }).unwrap_or(0);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_and_kernel_texts_are_found() {
        assert_eq!(unsupported_kernel_reason("x page-size.cc y"), Some("error.provider.largeMemoryPages"));
        assert_eq!(unsupported_kernel_reason("enforce_kernel_ipv6_support"), Some("error.provider.ipv6Missing"));
        assert!(reports_missing_processor_feature("error: this CPU is missing AVX2 support, which Bun requires", false));
        assert!(!reports_missing_processor_feature("compiled with avx enabled, but this feature is not available", false));
        assert!(reports_missing_processor_feature("compiled with avx enabled, but this feature is not available", true));
    }

    #[tokio::test]
    async fn install_records_and_fingerprints() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("1.0.0");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/tool"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("tool", root.join("bin/alias")).unwrap();
        let spec = RuntimeSpec {
            runtime: "pi",
            target: descriptors::Target::LinuxX64,
            version: "1.0.0".into(),
            package_version: "1.0.0".into(),
            latest: true,
            url: String::new(),
            archive_digest: None,
            download_bytes: 1,
            installed_bytes: 1,
            executable_name: "tool".into(),
        };
        write_install_record(&root, &spec).await.unwrap();
        verify_install_record(&root, &spec).await.unwrap();
        let first = fingerprint(root.clone()).await.unwrap().unwrap();
        assert_eq!(first.len(), if cfg!(unix) { 3 } else { 2 });
        std::fs::write(root.join("bin/tool"), b"y").unwrap();
        assert_eq!(verify_install_record(&root, &spec).await.unwrap_err().message, crate::texts::text("error.provider.runtimeChecksum"));
        assert_eq!(record_path(&root), folder.path().join(".1.0.0.verified.json"));
        assert_eq!(measure_tree(&root), 1 + 1 + root.join(INSTALL_RECORD).metadata().unwrap().len());
    }

    #[tokio::test]
    async fn locks_have_one_holder() {
        let folder = tempfile::tempdir().unwrap();
        let lock = folder.path().join(".locking-x");
        let claim = take_lock(&lock).await.unwrap().unwrap();
        assert!(take_lock(&lock).await.unwrap().is_none());
        assert!(holds_claim(&lock, &claim).await);
        release_lock(&lock, &claim).await;
        assert!(!lock.exists());
        assert!(!rename_if_present(&folder.path().join("none"), &folder.path().join("other")).await.unwrap());
    }
}
