//! Finds the velmd binary and the Velm web bundle.
//!
//! Order for velmd:
//! 1. `CODEBOT_VELMD_PATH` (development override). When it names a missing file that is an error: the developer asked
//!    for that binary, so another one is not used silently.
//! 2. Bundled with the app: `<resources>/bin/velmd` (the folder the app gave in `velm:configure`), the folder of the
//!    running executable (the Electron core sidecar runs from `<resources>/bin`, a Tauri `externalBin` sits next to the
//!    main executable), `<exe>/../Resources/bin/velmd` (macOS app bundle) and `<exe>/resources/bin/velmd` (Tauri
//!    resources on Windows).
//! 3. Development default: `~/Developer/.cargo-target-velm/debug/velmd`, the target folder that
//!    `~/Developer/velm-lock.sh cargo build -p velmd` writes in the Velm clone.
//!
//! The web bundle (the folder with `index.html` that `velmd --web` serves) follows the same order:
//! `CODEBOT_VELM_WEB_DIR`, then `<resources>/velm-web` and the same places next to the executable, then
//! `~/Developer/velm/web/dist` (what `scripts/build-web.sh` writes in the Velm clone). Without a bundle velmd still
//! serves the API; the status then has no `webDir`.
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::settings::Settings;

/// Where a file was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// A development override variable.
    Env,
    /// The app's own resources.
    Bundled,
    /// The development default in the home folder.
    Dev,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Found {
    pub path: PathBuf,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocateError {
    /// The override variable names a path that is not there.
    OverrideMissing { variable: &'static str, path: PathBuf },
    /// No candidate exists. The list is every place that was tried, in order.
    NotFound { searched: Vec<PathBuf> },
}

impl std::fmt::Display for LocateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OverrideMissing { variable, path } => {
                write!(f, "{variable} names {}, which is not there", path.display())
            }
            Self::NotFound { searched } => {
                let list: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
                write!(f, "velmd was not found. Searched: {}", list.join(", "))
            }
        }
    }
}

/// The name of the velmd executable on `os`.
pub fn velmd_file_name(os: &str) -> &'static str {
    if os == "windows" { "velmd.exe" } else { "velmd" }
}

/// The folder name of the web bundle inside the app's resources.
pub const WEB_FOLDER: &str = "velm-web";

/// Every place velmd is looked for after the override, in order.
pub fn velmd_candidates(settings: &Settings) -> Vec<(PathBuf, Source)> {
    let file = velmd_file_name(&settings.os);
    let mut list = Vec::new();
    if let Some(resources) = &settings.resources_dir {
        list.push((resources.join("bin").join(file), Source::Bundled));
    }
    if let Some(exe_dir) = &settings.exe_dir {
        list.push((exe_dir.join(file), Source::Bundled));
        if settings.os == "macos"
            && let Some(contents) = exe_dir.parent()
        {
            list.push((contents.join("Resources").join("bin").join(file), Source::Bundled));
        }
        list.push((exe_dir.join("resources").join("bin").join(file), Source::Bundled));
    }
    if let Some(home) = &settings.home {
        list.push((
            home.join("Developer")
                .join(".cargo-target-velm")
                .join("debug")
                .join(file),
            Source::Dev,
        ));
    }
    dedupe(list)
}

/// Every place the web bundle is looked for after the override, in order.
pub fn web_candidates(settings: &Settings) -> Vec<(PathBuf, Source)> {
    let mut list = Vec::new();
    if let Some(resources) = &settings.resources_dir {
        list.push((resources.join(WEB_FOLDER), Source::Bundled));
    }
    if let Some(exe_dir) = &settings.exe_dir {
        if let Some(parent) = exe_dir.parent() {
            list.push((parent.join(WEB_FOLDER), Source::Bundled));
            if settings.os == "macos" {
                list.push((parent.join("Resources").join(WEB_FOLDER), Source::Bundled));
            }
        }
        list.push((exe_dir.join("resources").join(WEB_FOLDER), Source::Bundled));
    }
    if let Some(home) = &settings.home {
        list.push((
            home.join("Developer").join("velm").join("web").join("dist"),
            Source::Dev,
        ));
    }
    dedupe(list)
}

fn dedupe(list: Vec<(PathBuf, Source)>) -> Vec<(PathBuf, Source)> {
    let mut out: Vec<(PathBuf, Source)> = Vec::with_capacity(list.len());
    for (path, source) in list {
        if !out.iter().any(|(p, _)| *p == path) {
            out.push((path, source));
        }
    }
    out
}

/// Finds velmd. `is_file` is `Path::is_file` outside tests.
pub fn locate_velmd(settings: &Settings, is_file: &dyn Fn(&Path) -> bool) -> Result<Found, LocateError> {
    if let Some(path) = &settings.velmd_override {
        return if is_file(path) {
            Ok(Found {
                path: path.clone(),
                source: Source::Env,
            })
        } else {
            Err(LocateError::OverrideMissing {
                variable: crate::settings::VELMD_PATH_ENV,
                path: path.clone(),
            })
        };
    }
    let candidates = velmd_candidates(settings);
    match candidates.iter().find(|(path, _)| is_file(path)) {
        Some((path, source)) => Ok(Found {
            path: path.clone(),
            source: *source,
        }),
        None => Err(LocateError::NotFound {
            searched: candidates.into_iter().map(|(p, _)| p).collect(),
        }),
    }
}

/// Finds the web bundle: `Ok(None)` when there is none (velmd then serves only the API). `is_bundle` is
/// [`is_web_bundle`] outside tests.
pub fn locate_web(settings: &Settings, is_bundle: &dyn Fn(&Path) -> bool) -> Result<Option<Found>, LocateError> {
    if let Some(path) = &settings.web_override {
        return if is_bundle(path) {
            Ok(Some(Found {
                path: path.clone(),
                source: Source::Env,
            }))
        } else {
            Err(LocateError::OverrideMissing {
                variable: crate::settings::WEB_DIR_ENV,
                path: path.clone(),
            })
        };
    }
    Ok(web_candidates(settings)
        .into_iter()
        .find(|(path, _)| is_bundle(path))
        .map(|(path, source)| Found { path, source }))
}

/// A folder that holds the web client's `index.html`.
pub fn is_web_bundle(dir: &Path) -> bool {
    dir.join("index.html").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn settings(os: &str) -> Settings {
        let mut settings = Settings::from_vars(os, &|_| None);
        settings.home = Some(PathBuf::from("/home/u"));
        settings
    }

    fn only(paths: &[PathBuf]) -> impl Fn(&Path) -> bool + use<> {
        let set: HashSet<PathBuf> = paths.iter().cloned().collect();
        move |path| set.contains(path)
    }

    #[test]
    fn the_override_wins_and_a_missing_override_is_an_error() {
        let mut s = settings("macos");
        s.velmd_override = Some(PathBuf::from("/opt/velmd"));
        let found = locate_velmd(
            &s,
            &only(&[
                PathBuf::from("/opt/velmd"),
                PathBuf::from("/home/u/Developer/.cargo-target-velm/debug/velmd"),
            ]),
        )
        .unwrap();
        assert_eq!(
            found,
            Found {
                path: PathBuf::from("/opt/velmd"),
                source: Source::Env
            }
        );
        let missing = locate_velmd(
            &s,
            &only(&[PathBuf::from("/home/u/Developer/.cargo-target-velm/debug/velmd")]),
        );
        assert_eq!(
            missing,
            Err(LocateError::OverrideMissing {
                variable: "CODEBOT_VELMD_PATH",
                path: PathBuf::from("/opt/velmd")
            })
        );
    }

    #[test]
    fn bundled_places_come_before_the_development_default() {
        let mut s = settings("macos");
        s.resources_dir = Some(PathBuf::from("/App.app/Contents/Resources"));
        s.exe_dir = Some(PathBuf::from("/App.app/Contents/MacOS"));
        assert_eq!(
            velmd_candidates(&s).into_iter().map(|(p, _)| p).collect::<Vec<_>>(),
            vec![
                PathBuf::from("/App.app/Contents/Resources/bin/velmd"),
                PathBuf::from("/App.app/Contents/MacOS/velmd"),
                PathBuf::from("/App.app/Contents/MacOS/resources/bin/velmd"),
                PathBuf::from("/home/u/Developer/.cargo-target-velm/debug/velmd"),
            ]
        );
        let dev = PathBuf::from("/home/u/Developer/.cargo-target-velm/debug/velmd");
        let bundled = PathBuf::from("/App.app/Contents/MacOS/velmd");
        assert_eq!(
            locate_velmd(&s, &only(&[dev.clone(), bundled.clone()])).unwrap(),
            Found {
                path: bundled,
                source: Source::Bundled
            }
        );
        assert_eq!(
            locate_velmd(&s, &only(std::slice::from_ref(&dev))).unwrap(),
            Found {
                path: dev,
                source: Source::Dev
            }
        );
    }

    #[test]
    fn the_electron_core_sidecar_finds_velmd_beside_itself() {
        let mut s = settings("macos");
        s.exe_dir = Some(PathBuf::from("/App.app/Contents/Resources/bin"));
        let candidates: Vec<PathBuf> = velmd_candidates(&s).into_iter().map(|(p, _)| p).collect();
        assert_eq!(candidates[0], PathBuf::from("/App.app/Contents/Resources/bin/velmd"));
        let web: Vec<PathBuf> = web_candidates(&s).into_iter().map(|(p, _)| p).collect();
        assert_eq!(web[0], PathBuf::from("/App.app/Contents/Resources/velm-web"));
    }

    #[test]
    fn windows_uses_the_exe_name_and_has_no_macos_bundle_path() {
        let mut s = settings("windows");
        s.exe_dir = Some(PathBuf::from("/Program Files/OpenBot Code"));
        let candidates: Vec<PathBuf> = velmd_candidates(&s).into_iter().map(|(p, _)| p).collect();
        assert!(candidates.iter().all(|p| p.file_name().unwrap() == "velmd.exe"));
        assert!(!candidates.iter().any(|p| p.to_string_lossy().contains("Resources")));
    }

    #[test]
    fn nothing_found_lists_every_place_tried() {
        let s = settings("macos");
        match locate_velmd(&s, &|_| false) {
            Err(LocateError::NotFound { searched }) => {
                assert_eq!(
                    searched,
                    vec![PathBuf::from("/home/u/Developer/.cargo-target-velm/debug/velmd")]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_web_bundle_is_optional_but_its_override_is_not() {
        let mut s = settings("macos");
        assert_eq!(locate_web(&s, &|_| false), Ok(None));
        let dist = PathBuf::from("/home/u/Developer/velm/web/dist");
        assert_eq!(
            locate_web(&s, &only(std::slice::from_ref(&dist))),
            Ok(Some(Found {
                path: dist,
                source: Source::Dev
            }))
        );
        s.web_override = Some(PathBuf::from("/srv/web"));
        assert!(matches!(
            locate_web(&s, &|_| false),
            Err(LocateError::OverrideMissing { .. })
        ));
    }

    #[test]
    fn a_web_bundle_needs_an_index_page() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_web_bundle(dir.path()));
        std::fs::write(dir.path().join("index.html"), "<!doctype html>").unwrap();
        assert!(is_web_bundle(dir.path()));
    }
}
