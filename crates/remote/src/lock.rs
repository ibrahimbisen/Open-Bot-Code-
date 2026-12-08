//! Runtime lock and hash checks for the packaged remote desktop runtime (`remoteDesktop` in native-runtime.lock.json).
//! The lock pins archive digests per target; the unpacked tree is checked file by file against a digest map.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct LockFile {
    #[serde(rename = "remoteDesktop")]
    remote_desktop: RemoteDesktopLock,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseArtifact {
    pub asset: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktopLock {
    pub recipe_version: u32,
    pub targets: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub release_artifacts: BTreeMap<String, ReleaseArtifact>,
}

pub fn parse_lock(json: &str) -> Result<RemoteDesktopLock, serde_json::Error> {
    Ok(serde_json::from_str::<LockFile>(json)?.remote_desktop)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "problem", rename_all = "kebab-case")]
pub enum LockProblem {
    UnknownTarget { target: String },
    Missing { path: String },
    Mismatch { path: String, expected: String, actual: String },
}

impl RemoteDesktopLock {
    /// Files the target must contain (relative to the runtime root).
    pub fn files_for(&self, target: &str) -> Option<&[String]> {
        self.targets.get(target).map(Vec::as_slice)
    }

    /// Checks that every file named by the lock for `target` exists under `root`.
    pub fn check_present(&self, target: &str, root: &Path) -> Vec<LockProblem> {
        let Some(files) = self.files_for(target) else {
            return vec![LockProblem::UnknownTarget { target: target.to_string() }];
        };
        files.iter().filter(|f| !root.join(f).is_file()).map(|f| LockProblem::Missing { path: f.clone() }).collect()
    }

    /// Checks the downloaded archive digest of `target`.
    pub fn check_archive(&self, target: &str, archive: &Path) -> Vec<LockProblem> {
        let Some(artifact) = self.release_artifacts.get(target) else {
            return vec![LockProblem::UnknownTarget { target: target.to_string() }];
        };
        verify_files(Path::new(""), &BTreeMap::from([(archive.to_string_lossy().into_owned(), artifact.sha256.clone())]))
    }
}

/// Compares `root/<path>` digests with `expected` (lowercase hex). Absolute paths in the map are used as they are.
pub fn verify_files(root: &Path, expected: &BTreeMap<String, String>) -> Vec<LockProblem> {
    let mut problems = vec![];
    for (path, want) in expected {
        match sha256_file(&root.join(path)) {
            Err(_) => problems.push(LockProblem::Missing { path: path.clone() }),
            Ok(actual) if !actual.eq_ignore_ascii_case(want) => {
                problems.push(LockProblem::Mismatch { path: path.clone(), expected: want.to_lowercase(), actual })
            }
            Ok(_) => {}
        }
    }
    problems
}

/// Runtime root per platform (`resolveRemoteDesktopRuntime`): the three executables, or `None` when a file is missing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePaths {
    pub sunshine: String,
    pub moonlight_web_server: String,
    pub moonlight_streamer: String,
}

pub fn runtime_paths(root: &Path, platform: &str) -> RuntimePaths {
    let suffix = if platform == "win32" { ".exe" } else { "" };
    let sunshine = if platform == "darwin" {
        root.join("Sunshine.app").join("Contents").join("MacOS").join("Sunshine")
    } else {
        root.join(format!("sunshine{suffix}"))
    };
    RuntimePaths {
        sunshine: sunshine.to_string_lossy().into_owned(),
        moonlight_web_server: root.join(format!("web-server{suffix}")).to_string_lossy().into_owned(),
        moonlight_streamer: root.join(format!("streamer{suffix}")).to_string_lossy().into_owned(),
    }
}

pub fn resolve_runtime(root_base: &Path, override_root: Option<&Path>, platform: &str, architecture: &str) -> Option<RuntimePaths> {
    let archs: &[&str] = if platform == "win32" { &["x64"] } else { &["arm64", "x64"] };
    if !archs.contains(&architecture) {
        return None;
    }
    let root = override_root.map(Path::to_path_buf).unwrap_or_else(|| root_base.join(platform).join(architecture));
    let paths = runtime_paths(&root, platform);
    [&paths.sunshine, &paths.moonlight_web_server, &paths.moonlight_streamer]
        .iter()
        .all(|p| Path::new(p).exists())
        .then_some(paths)
}
