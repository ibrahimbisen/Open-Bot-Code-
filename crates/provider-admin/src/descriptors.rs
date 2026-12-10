//! `provider-runtime-descriptors.ts` and `native-provider-runtime.ts`: for each managed runtime, the download of this
//! build (`spec`), how a download becomes an install folder (`stage`) and how an install folder is checked (`verify`).
use crate::archive::{assert_safe_archive, blocking, extract_archive, extract_zip_tree, reject_non_regular_files};
use crate::failure::{Failure, Result};
use crate::files;
use crate::lock::RuntimeLock;
use crate::versions;
use serde_json::{Map, Value, json};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

pub const INSTALL_RECORD: &str = "codebot-install.json";
pub const CURSOR_MANIFEST: &str = "cursor-package.json";
pub const OPENCODE_CLI_PACKAGE: &str = "@opencode/cli";
const CODEX_ARCHIVE_ROOTS: [&str; 4] = ["bin", "codex-package.json", "codex-path", "codex-resources"];
const CURSOR_ARCHIVE_ROOT: &str = "dist-package";
const KIMI_ARCHIVE_ROOT: &str = "kimi";
const NATIVE_RUNTIMES: [&str; 6] = ["pi", "muse", "devin", "copilot", "mistral", "antigravity"];

/// `RuntimeTarget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    DarwinArm64,
    DarwinX64,
    LinuxX64,
    LinuxArm64,
    Win32X64,
}

impl Target {
    pub fn as_str(self) -> &'static str {
        match self {
            Target::DarwinArm64 => "darwin-arm64",
            Target::DarwinX64 => "darwin-x64",
            Target::LinuxX64 => "linux-x64",
            Target::LinuxArm64 => "linux-arm64",
            Target::Win32X64 => "win32-x64",
        }
    }

    pub fn windows(self) -> bool {
        self == Target::Win32X64
    }

    /// `runtimeTarget(platform, architecture)`.
    pub fn of(platform: &str, architecture: &str) -> Option<Target> {
        match (platform, architecture) {
            ("darwin", "arm64") => Some(Target::DarwinArm64),
            ("darwin", "x64") => Some(Target::DarwinX64),
            ("linux", "x64") => Some(Target::LinuxX64),
            ("linux", "arm64") => Some(Target::LinuxArm64),
            ("win32", "x64") => Some(Target::Win32X64),
            _ => None,
        }
    }
}

/// `ArchiveDigest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveDigest {
    /// `"sha256"` or `"sha512"`.
    pub algorithm: &'static str,
    pub hex: String,
}

/// `RuntimeSpec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSpec {
    pub runtime: &'static str,
    pub target: Target,
    pub version: String,
    pub package_version: String,
    /// `"lock"` (the download of this build) or `"latest"` (a newer release).
    pub latest: bool,
    pub url: String,
    pub archive_digest: Option<ArchiveDigest>,
    pub download_bytes: u64,
    pub installed_bytes: u64,
    pub executable_name: String,
}

impl RuntimeSpec {
    pub fn source(&self) -> &'static str {
        if self.latest { "latest" } else { "lock" }
    }

    /// The spec as `JSON.stringify` writes it: the key order of the descriptor's `spec` (a newer release keeps it).
    pub fn to_json(&self) -> Value {
        let digest = self.archive_digest.as_ref().map_or(Value::Null, |digest| json!({ "algorithm": digest.algorithm, "hex": digest.hex }));
        let mut out = Map::new();
        out.insert("runtime".into(), Value::from(self.runtime));
        out.insert("target".into(), Value::from(self.target.as_str()));
        if NATIVE_RUNTIMES.contains(&self.runtime) {
            out.insert("source".into(), Value::from(self.source()));
            out.insert("version".into(), Value::from(self.version.clone()));
            out.insert("packageVersion".into(), Value::from(self.package_version.clone()));
        } else {
            out.insert("version".into(), Value::from(self.version.clone()));
            out.insert("packageVersion".into(), Value::from(self.package_version.clone()));
            out.insert("source".into(), Value::from(self.source()));
        }
        out.insert("url".into(), Value::from(self.url.clone()));
        out.insert("archiveDigest".into(), digest);
        out.insert("downloadBytes".into(), Value::from(self.download_bytes));
        out.insert("installedBytes".into(), Value::from(self.installed_bytes));
        out.insert("executableName".into(), Value::from(self.executable_name.clone()));
        Value::Object(out)
    }
}

/// `encodeURIComponent(text)`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn codex_tag(version: &str) -> String {
    format!("rust-v{version}")
}

fn cline_tag(version: &str) -> String {
    format!("cli-v{version}")
}

/// `cursorPackageUrl(distribution, version, artifact)`.
pub fn cursor_package_url(lock: &RuntimeLock, distribution: &str, version: &str, target: Target) -> String {
    let field = |name: &str| lock.artifact_text("cursor", target.as_str(), name);
    format!("{distribution}/{version}/{}/{}/{}", field("platformDirectory"), field("architecture"), field("asset"))
}

/// `kimiAssetName(version, target)`.
pub fn kimi_asset_name(version: &str, target: Target) -> String {
    let triple = match target {
        Target::DarwinArm64 => "aarch64-apple-darwin",
        Target::DarwinX64 => "x86_64-apple-darwin",
        Target::LinuxX64 => "x86_64-unknown-linux-gnu",
        Target::LinuxArm64 => "aarch64-unknown-linux-gnu",
        Target::Win32X64 => "x86_64-pc-windows-msvc",
    };
    format!("kimi-{version}-{triple}-onedir.{}", if target.windows() { "zip" } else { "tar.gz" })
}

/// `bunxExecutableName(target)`.
pub fn bunx_executable_name(target: Target) -> &'static str {
    if target.windows() { "bunx.exe" } else { "bunx" }
}

fn sha256_digest(hex: String) -> Option<ArchiveDigest> {
    Some(ArchiveDigest { algorithm: "sha256", hex })
}

/// `providerRuntimeDescriptor(runtime).spec(target, lock)`.
pub fn spec(runtime: &'static str, target: Target, lock: &RuntimeLock) -> RuntimeSpec {
    let t = target.as_str();
    let art = |field: &str| lock.artifact_text(runtime, t, field);
    let number = |field: &str| lock.artifact_number(runtime, t, field);
    let version = lock.text(runtime, "version");
    let npm_url = || format!("{}/{}/-/{}", lock.text(runtime, "registry"), art("package"), art("asset"));
    let (package_version, url, executable_name) = match runtime {
        "codex" => (
            version.clone(),
            format!(
                "{}/releases/download/{}/{}",
                lock.text("codex", "repository"),
                encode_uri_component(&lock.text("codex", "tag")),
                art("asset")
            ),
            if target.windows() { "codex.exe".to_owned() } else { "codex".to_owned() },
        ),
        "claude" => (lock.text("claude", "sdkVersion"), npm_url(), art("executable")),
        "opencode" | "cline" | "bun" => (version.clone(), npm_url(), art("executable")),
        "grok" => (version.clone(), format!("{}/{}", lock.text("grok", "distribution"), art("asset")), art("executable")),
        "cursor" => (version.clone(), cursor_package_url(lock, &lock.text("cursor", "distribution"), &version, target), art("executable")),
        "kimi" => (
            version.clone(),
            format!(
                "{}/releases/download/{}/{}",
                lock.text("kimi", "repository"),
                encode_uri_component(&lock.text("kimi", "tag")),
                art("asset")
            ),
            art("executable"),
        ),
        _ => (version.clone(), art("url"), art("executable")),
    };
    RuntimeSpec {
        runtime,
        target,
        version,
        package_version,
        latest: false,
        url,
        archive_digest: sha256_digest(art("assetSha256")),
        download_bytes: number("downloadBytes"),
        installed_bytes: number("installedBytes"),
        executable_name,
    }
}

/// `versionFile` of a descriptor: the file that holds the version (instead of `--version`).
pub fn version_file(runtime: &str) -> Option<&'static str> {
    (runtime == "cursor").then_some(CURSOR_MANIFEST)
}

/// `versionEnvironment` of a descriptor.
pub fn version_environment(runtime: &str) -> &'static [(&'static str, &'static str)] {
    match runtime {
        "copilot" => &[("COPILOT_AUTO_UPDATE", "false")],
        "antigravity" => &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")],
        _ => &[],
    }
}

/// `legacyExecutableNames` of a descriptor.
pub fn legacy_executable_names(runtime: &str) -> &'static [&'static str] {
    if runtime == "antigravity" { &["agy_acp_server.par", "agy_acp_server.exe"] } else { &[] }
}

/// `parseVersion(output)` of a descriptor.
pub fn parse_version(runtime: &str, output: &str) -> Result<String> {
    match runtime {
        "codex" => versions::parse_codex_version(output),
        "claude" => versions::parse_claude_version(output),
        "opencode" => versions::parse_opencode_version(output),
        "grok" => versions::parse_grok_version(output),
        "cursor" => versions::parse_cursor_manifest_version(output),
        "cline" => versions::parse_cline_version(output),
        "kimi" => versions::parse_kimi_version(output),
        "bun" => versions::parse_bun_version(output),
        "pi" => versions::parse_pi_version(output),
        "muse" => versions::parse_muse_version(output),
        "devin" => versions::parse_devin_version(output),
        "copilot" => versions::parse_copilot_version(output),
        "mistral" => versions::parse_mistral_version(output),
        _ => versions::parse_antigravity_version(output),
    }
}

/// `downloadSmallFile(url, expectedSha256)` of the stage context.
pub type SmallFiles<'a> = &'a (dyn Fn(String, Option<String>) -> Pin<Box<dyn Future<Output = Result<Vec<u8>>> + Send>> + Send + Sync);

/// `ProviderStageContext`.
pub struct StageContext<'a> {
    pub spec: &'a RuntimeSpec,
    pub downloaded_path: &'a Path,
    pub staging: &'a Path,
    pub lock: &'a RuntimeLock,
    pub download_small_file: SmallFiles<'a>,
}

/// `pinnedHash(spec, sha256)`.
fn pinned_hash(spec: &RuntimeSpec, sha256: String) -> Option<String> {
    (!spec.latest).then_some(sha256)
}

/// `layoutManifest(fields)`.
fn layout_manifest(fields: &[(&str, String)]) -> String {
    let mut object = Map::new();
    object.insert("layoutVersion".into(), Value::from(1));
    for (name, value) in fields {
        object.insert((*name).to_owned(), Value::from(value.clone()));
    }
    format!("{}\n", Value::Object(object))
}

async fn run<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    blocking(work).await
}

async fn write(path: PathBuf, data: Vec<u8>) -> Result<()> {
    run(move || files::write_file(&path, &data, None)).await
}

async fn chmod_executable(path: PathBuf) -> Result<()> {
    run(move || files::chmod(&path, 0o755)).await
}

struct NpmPackageCheck {
    name: String,
    version: String,
    archive_path_error: String,
    mismatch_error: String,
}

/// `withNpmPackage(downloadedPath, staging, expected, fill)`: the `package` folder of an npm archive, checked, given to
/// `fill`, then removed.
async fn with_npm_package<F, Fut>(downloaded: &Path, staging: &Path, expected: NpmPackageCheck, fill: F) -> Result<()>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let extracted = PathBuf::from(format!("{}.extracted", staging.display()));
    let target = extracted.clone();
    run(move || files::rm_rf(&target)).await?;
    let target = extracted.clone();
    run(move || files::mkdir_p(&target)).await?;
    let result = async {
        assert_safe_archive(downloaded, &["package"], &expected.archive_path_error, false).await?;
        extract_archive(downloaded, &extracted).await?;
        reject_non_regular_files(&extracted, false).await?;
        let package_root = extracted.join("package");
        let manifest_path = package_root.join("package.json");
        let text = run(move || files::read_text(&manifest_path)).await?;
        let manifest: Value = serde_json::from_str(&text).map_err(|error| Failure::named("SyntaxError", error.to_string()))?;
        let matches = manifest.as_object().is_some_and(|object| {
            object.get("name").and_then(Value::as_str) == Some(expected.name.as_str())
                && object.get("version").and_then(Value::as_str) == Some(expected.version.as_str())
        });
        if !matches {
            return Err(Failure::message(expected.mismatch_error.clone()));
        }
        fill(package_root).await
    }
    .await;
    let target = extracted.clone();
    let _ = run(move || files::rm_rf(&target)).await;
    result
}

/// `providerRuntimeDescriptor(spec.runtime).stage(context)`.
pub async fn stage(context: &StageContext<'_>) -> Result<()> {
    let spec = context.spec;
    match spec.runtime {
        "codex" => stage_codex(context).await,
        "claude" => stage_claude(context).await,
        "opencode" => stage_opencode(context).await,
        "grok" => stage_grok(context).await,
        "cursor" => stage_cursor(context).await,
        "cline" => stage_cline(context).await,
        "kimi" => stage_kimi(context).await,
        "bun" => stage_bun(context).await,
        _ => stage_native(context).await,
    }
}

async fn stage_codex(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let message = crate::texts::text("error.provider.codexArchivePath");
    assert_safe_archive(context.downloaded_path, &CODEX_ARCHIVE_ROOTS, &message, false).await?;
    extract_archive(context.downloaded_path, staging).await?;
    reject_non_regular_files(staging, false).await?;
    let url = format!(
        "{}/raw/{}/LICENSE",
        lock.text("codex", "repository"),
        encode_uri_component(&codex_tag(&spec.version))
    );
    let license = (context.download_small_file)(url, pinned_hash(spec, lock.text("codex", "licenseSha256"))).await?;
    write(staging.join("LICENSE"), license).await
}

async fn stage_claude(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let t = spec.target.as_str();
    let executable = lock.artifact_text("claude", t, "executable");
    let check = NpmPackageCheck {
        name: lock.artifact_text("claude", t, "package"),
        version: spec.package_version.clone(),
        archive_path_error: crate::texts::text("error.provider.claudeArchivePath"),
        mismatch_error: crate::texts::text("error.provider.claudePackageMismatch"),
    };
    with_npm_package(context.downloaded_path, staging, check, |package_root| {
        let staging = staging.to_path_buf();
        let manifest = layout_manifest(&[
            ("version", spec.version.clone()),
            ("sdkVersion", spec.package_version.clone()),
            ("target", t.to_owned()),
            ("executable", format!("bin/{executable}")),
        ]);
        let windows = spec.target.windows();
        async move {
            let bin = staging.join("bin");
            let folder = bin.clone();
            run(move || files::mkdir_p(&folder)).await?;
            let source = package_root.join(&executable);
            let target = bin.join(&executable);
            let moved = target.clone();
            let (from_root, to_root) = (package_root.join("LICENSE.md"), staging.join("LICENSE.md"));
            let manifest_path = staging.join("claude-package.json");
            let (first, second, third) = tokio::join!(
                run(move || files::rename(&source, &moved).or_else(|_| files::copy_file(&source, &moved))),
                run(move || files::copy_file(&from_root, &to_root)),
                run(move || files::write_file(&manifest_path, manifest.as_bytes(), None)),
            );
            first?;
            second?;
            third?;
            if !windows {
                chmod_executable(target).await?;
            }
            Ok(())
        }
    })
    .await
}

async fn stage_opencode(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let t = spec.target.as_str();
    let executable = lock.artifact_text("opencode", t, "executable");
    let license_package = lock.entry("opencode").get("licensePackage").cloned().unwrap_or(Value::Null);
    let license_name = license_package.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let license_version = license_package.get("version").and_then(Value::as_str).unwrap_or_default().to_owned();
    let registry = lock.text("opencode", "registry");
    let umbrella = (context.download_small_file)(
        format!("{registry}/{license_name}/-/{license_name}-{license_version}.tgz"),
        None,
    )
    .await?;
    let archive_path_error = crate::texts::text("error.provider.opencodeArchivePath");
    let mismatch_error = crate::texts::text("error.provider.opencodePackageMismatch");
    let check = NpmPackageCheck {
        name: lock.artifact_text("opencode", t, "package"),
        version: spec.package_version.clone(),
        archive_path_error: archive_path_error.clone(),
        mismatch_error: mismatch_error.clone(),
    };
    with_npm_package(context.downloaded_path, staging, check, |package_root| {
        let staging = staging.to_path_buf();
        let manifest = layout_manifest(&[
            ("version", spec.version.clone()),
            ("target", t.to_owned()),
            ("executable", format!("bin/{executable}")),
        ]);
        let windows = spec.target.windows();
        let executable = executable.clone();
        async move {
            let bin = staging.join("bin");
            let folder = bin.clone();
            run(move || files::mkdir_p(&folder)).await?;
            let source = package_root.join("bin").join(&executable);
            let target = bin.join(&executable);
            let copied = target.clone();
            let manifest_path = staging.join("opencode-package.json");
            let (first, second) = tokio::join!(
                run(move || files::copy_file(&source, &copied)),
                run(move || files::write_file(&manifest_path, manifest.as_bytes(), None)),
            );
            first?;
            second?;
            if !windows {
                chmod_executable(target).await?;
            }
            Ok(())
        }
    })
    .await?;
    let umbrella_root = PathBuf::from(format!("{}.umbrella", staging.display()));
    let umbrella_path = umbrella_root.join(format!("{license_name}.tgz"));
    let folder = umbrella_root.clone();
    run(move || files::mkdir_p(&folder)).await?;
    let result = async {
        let path = umbrella_path.clone();
        run(move || files::write_file(&path, &umbrella, Some(0o600))).await?;
        let check = NpmPackageCheck { name: license_name.clone(), version: license_version.clone(), archive_path_error, mismatch_error };
        with_npm_package(&umbrella_path, staging, check, |package_root| {
            let (from, to) = (package_root.join("LICENSE"), staging.join("LICENSE"));
            async move { run(move || files::copy_file(&from, &to)).await }
        })
        .await
    }
    .await;
    let folder = umbrella_root.clone();
    let _ = run(move || files::rm_rf(&folder)).await;
    result
}

async fn stage_grok(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let raw = lock.text("grok", "repository").replacen("github.com", "raw.githubusercontent.com", 1);
    let commit = lock.text("grok", "sourceCommit");
    let (license, notices) = tokio::join!(
        (context.download_small_file)(format!("{raw}/{commit}/LICENSE"), Some(lock.text("grok", "licenseSha256"))),
        (context.download_small_file)(format!("{raw}/{commit}/THIRD-PARTY-NOTICES"), Some(lock.text("grok", "noticesSha256"))),
    );
    let (license, notices) = (license?, notices?);
    let bin = staging.join("bin");
    let folder = bin.clone();
    run(move || files::mkdir_p(&folder)).await?;
    let executable = bin.join(&spec.executable_name);
    let (source, copied) = (context.downloaded_path.to_path_buf(), executable.clone());
    let manifest = layout_manifest(&[
        ("version", spec.version.clone()),
        ("target", spec.target.as_str().to_owned()),
        ("executable", format!("bin/{}", spec.executable_name)),
    ]);
    let (first, second, third, fourth) = tokio::join!(
        run(move || files::copy_file(&source, &copied)),
        write(staging.join("LICENSE"), license),
        write(staging.join("THIRD-PARTY-NOTICES"), notices),
        write(staging.join("grok-package.json"), manifest.into_bytes()),
    );
    first?;
    second?;
    third?;
    fourth?;
    if !spec.target.windows() {
        chmod_executable(executable).await?;
    }
    Ok(())
}

async fn stage_cursor(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let message = crate::texts::text("error.provider.cursorArchivePath");
    if spec.target.windows() {
        extract_zip_tree(context.downloaded_path, staging, &[CURSOR_ARCHIVE_ROOT], &message).await?;
    } else {
        assert_safe_archive(context.downloaded_path, &[CURSOR_ARCHIVE_ROOT], &message, false).await?;
        extract_archive(context.downloaded_path, staging).await?;
    }
    reject_non_regular_files(staging, false).await?;
    let (from, to) = (staging.join(CURSOR_ARCHIVE_ROOT), staging.join("bin"));
    run(move || files::rename(&from, &to)).await?;
    let executable = staging.join("bin").join(&spec.executable_name);
    run(move || files::access(&executable)).await?;
    let manifest = layout_manifest(&[
        ("version", spec.version.clone()),
        ("target", spec.target.as_str().to_owned()),
        ("executable", format!("bin/{}", spec.executable_name)),
        ("licenseUrl", lock.text("cursor", "licenseUrl")),
    ]);
    write(staging.join(CURSOR_MANIFEST), manifest.into_bytes()).await
}

async fn stage_cline(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let t = spec.target.as_str();
    let check = NpmPackageCheck {
        name: lock.artifact_text("cline", t, "package"),
        version: spec.package_version.clone(),
        archive_path_error: crate::texts::text("error.provider.clineArchivePath"),
        mismatch_error: crate::texts::text("error.provider.clinePackageMismatch"),
    };
    let small = context.download_small_file;
    with_npm_package(context.downloaded_path, staging, check, |package_root| {
        let staging = staging.to_path_buf();
        let url = format!(
            "{}/raw/{}/LICENSE",
            lock.text("cline", "repository"),
            encode_uri_component(&cline_tag(&spec.version))
        );
        let hash = pinned_hash(spec, lock.text("cline", "licenseSha256"));
        let manifest = layout_manifest(&[
            ("version", spec.version.clone()),
            ("target", t.to_owned()),
            ("executable", format!("bin/{}", spec.executable_name)),
        ]);
        let windows = spec.target.windows();
        let executable = staging.join("bin").join(&spec.executable_name);
        async move {
            let license = small(url, hash).await?;
            let (root, into) = (package_root.clone(), staging.clone());
            run(move || {
                for entry in files::names(&root).into_iter().filter(|entry| entry != "package.json") {
                    files::copy_tree(&root.join(&entry), &into.join(&entry))?;
                }
                Ok(())
            })
            .await?;
            let (first, second) = tokio::join!(
                write(staging.join("LICENSE"), license),
                write(staging.join("cline-package.json"), manifest.into_bytes()),
            );
            first?;
            second?;
            if !windows {
                chmod_executable(executable).await?;
            }
            Ok(())
        }
    })
    .await
}

async fn stage_kimi(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let message = crate::texts::text("error.provider.kimiArchivePath");
    if spec.target.windows() {
        extract_zip_tree(context.downloaded_path, staging, &[KIMI_ARCHIVE_ROOT], &message).await?;
    } else {
        assert_safe_archive(context.downloaded_path, &[KIMI_ARCHIVE_ROOT], &message, true).await?;
        extract_archive(context.downloaded_path, staging).await?;
    }
    reject_non_regular_files(staging, true).await?;
    let (from, to) = (staging.join(KIMI_ARCHIVE_ROOT), staging.join("bin"));
    run(move || files::rename(&from, &to)).await?;
    let executable = staging.join("bin").join(&spec.executable_name);
    run(move || files::access(&executable)).await?;
    let url = format!(
        "{}/raw/{}/LICENSE",
        lock.text("kimi", "repository"),
        encode_uri_component(&spec.version)
    );
    let license = (context.download_small_file)(url, pinned_hash(spec, lock.text("kimi", "licenseSha256"))).await?;
    write(staging.join("LICENSE"), license).await?;
    let manifest = layout_manifest(&[
        ("version", spec.version.clone()),
        ("target", spec.target.as_str().to_owned()),
        ("executable", format!("bin/{}", spec.executable_name)),
    ]);
    write(staging.join("kimi-package.json"), manifest.into_bytes()).await
}

async fn stage_bun(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging, lock) = (context.spec, context.staging, context.lock);
    let t = spec.target.as_str();
    let executable = lock.artifact_text("bun", t, "executable");
    let version = lock.text("bun", "version");
    let check = NpmPackageCheck {
        name: lock.artifact_text("bun", t, "package"),
        version: version.clone(),
        archive_path_error: crate::texts::text("error.provider.bunArchivePath"),
        mismatch_error: crate::texts::text("error.provider.bunPackageMismatch"),
    };
    let small = context.download_small_file;
    with_npm_package(context.downloaded_path, staging, check, |package_root| {
        let staging = staging.to_path_buf();
        let url = format!(
            "{}/raw/{}/LICENSE.md",
            lock.text("bun", "repository"),
            encode_uri_component(&lock.text("bun", "tag"))
        );
        let hash = Some(lock.text("bun", "licenseSha256"));
        let manifest = layout_manifest(&[
            ("version", version.clone()),
            ("target", t.to_owned()),
            ("executable", format!("bin/{executable}")),
        ]);
        let target = spec.target;
        async move {
            let license = small(url, hash).await?;
            let bin = staging.join("bin");
            let binary = bin.join(&executable);
            let folder = bin.clone();
            run(move || files::mkdir_p(&folder)).await?;
            let (source, copied) = (package_root.join("bin").join(&executable), binary.clone());
            let (first, second, third) = tokio::join!(
                run(move || files::copy_file(&source, &copied)),
                write(staging.join("LICENSE.md"), license),
                write(staging.join("bun-package.json"), manifest.into_bytes()),
            );
            first?;
            second?;
            third?;
            if !target.windows() {
                chmod_executable(binary.clone()).await?;
            }
            let bunx = bin.join(bunx_executable_name(target));
            run(move || {
                files::hard_link(&binary, &bunx).or_else(|_| {
                    files::copy_file(&binary, &bunx)?;
                    if !bunx.to_string_lossy().ends_with(".exe") {
                        files::chmod(&bunx, 0o755)?;
                    }
                    Ok(())
                })
            })
            .await
        }
    })
    .await
}

async fn stage_native(context: &StageContext<'_>) -> Result<()> {
    let (spec, staging) = (context.spec, context.staging);
    let message = crate::texts::text("error.provider.nativeArchiveInvalid");
    let downloaded = context.downloaded_path;
    let bin = staging.join("bin");
    let windows = spec.target.windows();
    let mkdir = |path: PathBuf| run(move || files::mkdir_p(&path));
    match spec.runtime {
        "muse" => {
            mkdir(bin.clone()).await?;
            let (source, target) = (downloaded.to_path_buf(), bin.join(&spec.executable_name));
            run(move || files::copy_file(&source, &target)).await?;
        }
        "copilot" | "antigravity" => {
            mkdir(bin.clone()).await?;
            if windows {
                extract_zip_tree(downloaded, &bin, &[spec.executable_name.as_str()], &message).await?;
            } else {
                assert_safe_archive(downloaded, &[spec.executable_name.as_str()], &message, false).await?;
                extract_archive(downloaded, &bin).await?;
                reject_non_regular_files(&bin, false).await?;
            }
        }
        "mistral" => {
            mkdir(bin.clone()).await?;
            let roots = [spec.executable_name.as_str(), "_internal"];
            if windows {
                extract_zip_tree(downloaded, &bin, &roots, &message).await?;
            } else {
                assert_safe_archive(downloaded, &roots, &message, true).await?;
                extract_archive(downloaded, &bin).await?;
                reject_non_regular_files(&bin, true).await?;
            }
        }
        "devin" => {
            if windows {
                extract_zip_tree(downloaded, staging, &["bin", "share"], &message).await?;
            } else {
                assert_safe_archive(downloaded, &["bin", "share"], &message, false).await?;
                extract_archive(downloaded, staging).await?;
                reject_non_regular_files(staging, false).await?;
            }
        }
        _ => {
            if windows {
                mkdir(bin.clone()).await?;
                extract_zip_tree(downloaded, &bin, &[""], &message).await?;
            } else {
                assert_safe_archive(downloaded, &["pi"], &message, false).await?;
                extract_archive(downloaded, staging).await?;
                reject_non_regular_files(&staging.join("pi"), false).await?;
                let (from, to) = (staging.join("pi"), bin.clone());
                run(move || files::rename(&from, &to)).await?;
            }
        }
    }
    if !windows {
        chmod_executable(bin.join(&spec.executable_name)).await?;
    }
    Ok(())
}

async fn hash(path: PathBuf) -> Result<String> {
    run(move || files::sha256_file(&path)).await
}

/// `providerRuntimeDescriptor(spec.runtime).verify(root, spec, lock)`.
pub async fn verify(root: &Path, spec: &RuntimeSpec, lock: &RuntimeLock) -> Result<()> {
    let t = spec.target.as_str();
    let bin = root.join("bin");
    let check = |actual: &str, expected: String, key: &str| -> Result<()> {
        if actual == expected { Ok(()) } else { Err(Failure::text(key)) }
    };
    match spec.runtime {
        "codex" => {
            let path = root.join("codex-package.json");
            let text = run(move || files::read_text(&path)).await?;
            let manifest: Value = serde_json::from_str(&text).map_err(|error| Failure::named("SyntaxError", error.to_string()))?;
            if manifest.as_object().and_then(|object| object.get("version")).and_then(Value::as_str)
                != Some(lock.text("codex", "version").as_str())
            {
                return Err(Failure::text("error.provider.codexVersionUnexpected"));
            }
            let windows = spec.target.windows();
            let host = bin.join(if windows { "codex-code-mode-host.exe" } else { "codex-code-mode-host" });
            let ripgrep = root.join("codex-path").join(if windows { "rg.exe" } else { "rg" });
            let (first, second) = tokio::join!(run(move || files::access(&host)), run(move || files::access(&ripgrep)));
            first?;
            second
        }
        "claude" | "opencode" | "bun" => {
            let (license_file, checksum, license_checksum) = match spec.runtime {
                "claude" => ("LICENSE.md", "error.provider.claudeChecksum", "error.provider.claudeLicenseChecksum"),
                "opencode" => ("LICENSE", "error.provider.opencodeChecksum", "error.provider.opencodeLicenseChecksum"),
                _ => ("LICENSE.md", "error.provider.bunChecksum", "error.provider.bunLicenseChecksum"),
            };
            let executable = bin.join(&spec.executable_name);
            check(&hash(executable.clone()).await?, lock.artifact_text(spec.runtime, t, "binarySha256"), checksum)?;
            check(&hash(root.join(license_file)).await?, lock.text(spec.runtime, "licenseSha256"), license_checksum)?;
            if spec.runtime == "bun" {
                let bunx = bin.join(bunx_executable_name(spec.target));
                let (one, two) = (executable.clone(), bunx.clone());
                let (bun_size, bunx_size) = tokio::join!(
                    run(move || std::fs::metadata(&one).map(|info| info.len()).map_err(|error| Failure::io(&error, "stat", Some(&one)))),
                    run(move || std::fs::metadata(&two).map(|info| info.len()).map_err(|error| Failure::io(&error, "stat", Some(&two)))),
                );
                if bun_size? != bunx_size? {
                    return Err(Failure::text("error.provider.bunxDamaged"));
                }
            }
            Ok(())
        }
        "grok" => {
            check(&hash(bin.join(&spec.executable_name)).await?, lock.artifact_text("grok", t, "assetSha256"), "error.provider.grokChecksum")?;
            check(&hash(root.join("LICENSE")).await?, lock.text("grok", "licenseSha256"), "error.provider.grokLicenseChecksum")?;
            check(
                &hash(root.join("THIRD-PARTY-NOTICES")).await?,
                lock.text("grok", "noticesSha256"),
                "error.provider.grokNoticesChecksum",
            )
        }
        "cursor" => {
            let expected = lock.artifact_files("cursor", t);
            let hashes = futures_all(expected.iter().map(|(name, _)| hash(bin.join(name))).collect()).await?;
            if expected.iter().zip(&hashes).any(|((_, sha256), actual)| actual != sha256) {
                return Err(Failure::text("error.provider.cursorChecksum"));
            }
            Ok(())
        }
        "cline" => {
            let (executable, bootstrap, license) = tokio::join!(
                hash(bin.join(&spec.executable_name)),
                hash(root.join("extensions").join("plugin-sandbox-bootstrap.js")),
                hash(root.join("LICENSE")),
            );
            let (executable, bootstrap, license) = (executable?, bootstrap?, license?);
            if executable != lock.artifact_text("cline", t, "binarySha256") || bootstrap != lock.artifact_text("cline", t, "bootstrapSha256") {
                return Err(Failure::text("error.provider.clineChecksum"));
            }
            check(&license, lock.text("cline", "licenseSha256"), "error.provider.clineLicenseChecksum")
        }
        "kimi" => {
            let expected = lock.artifact_files("kimi", t);
            let mut paths: Vec<PathBuf> = expected.iter().map(|(name, _)| files::join_relative(&bin, name)).collect();
            paths.push(root.join("LICENSE"));
            let hashes = futures_all(paths.into_iter().map(hash).collect()).await?;
            if expected.iter().zip(&hashes).any(|((_, sha256), actual)| actual != sha256) {
                return Err(Failure::text("error.provider.kimiChecksum"));
            }
            check(&hashes[expected.len()], lock.text("kimi", "licenseSha256"), "error.provider.kimiLicenseChecksum")?;
            reject_non_regular_files(&bin, true).await
        }
        _ => {
            for (path, expected) in lock.artifact_files(spec.runtime, t) {
                if hash(files::join_relative(root, &path)).await? != expected {
                    return Err(Failure::text("error.provider.nativeChecksum"));
                }
            }
            Ok(())
        }
    }
}

/// `Effect.forEach(..., { concurrency: "unbounded" })`: all results in order, or the first failure in order.
async fn futures_all<T>(work: Vec<impl Future<Output = Result<T>>>) -> Result<Vec<T>> {
    let mut handles = Vec::new();
    for future in work {
        handles.push(future);
    }
    let mut results = Vec::new();
    for result in join_all(handles).await {
        results.push(result?);
    }
    Ok(results)
}

pub async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut pinned: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = pinned.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (index, future) in pinned.iter_mut().enumerate() {
            if outputs[index].is_none() {
                match future.as_mut().poll(context) {
                    std::task::Poll::Ready(output) => outputs[index] = Some(output),
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    outputs.into_iter().map(|output| output.expect("every future finished")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_follow_the_lock() {
        let lock = RuntimeLock::bundled();
        let codex = spec("codex", Target::DarwinArm64, lock);
        assert_eq!(codex.executable_name, "codex");
        assert!(codex.url.starts_with("https://github.com/openai/codex/releases/download/rust-v"), "{}", codex.url);
        let keys: Vec<String> = codex.to_json().as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys[..4], ["runtime", "target", "version", "packageVersion"]);
        let pi = spec("pi", Target::LinuxX64, lock).to_json();
        let keys: Vec<&String> = pi.as_object().unwrap().keys().collect();
        assert_eq!(keys[..4], ["runtime", "target", "source", "version"]);
        let claude = spec("claude", Target::Win32X64, lock);
        assert_eq!(claude.package_version, lock.text("claude", "sdkVersion"));
        assert_eq!(encode_uri_component("rust-v0.1.0+a/b c"), "rust-v0.1.0%2Ba%2Fb%20c");
        assert_eq!(kimi_asset_name("1.2.3", Target::Win32X64), "kimi-1.2.3-x86_64-pc-windows-msvc-onedir.zip");
    }
}
