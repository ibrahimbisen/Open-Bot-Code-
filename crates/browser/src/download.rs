//! Chrome-for-Testing downloader with SHA-256 pinning. Google publishes no hashes, so the
//! pin is a constant recorded in this repo (trust on first download, then verified forever).
use crate::{Res, err};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub struct Pin {
    pub platform: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    /// Executable path relative to the extracted directory.
    pub exe: &'static str,
}

pub const VERSION: &str = "158.0.8127.107";

pub fn pin_for_host() -> Res<Pin> {
    pin_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// The pin for an OS and CPU (`std::env::consts` names). There is no Chrome for Testing build for Linux arm64 or for
/// macOS x86_64 in the pinned list; those hosts use an installed browser (`find_system_chrome`).
pub fn pin_for(os: &str, arch: &str) -> Res<Pin> {
    match (os, arch) {
        ("macos", "aarch64") => Ok(Pin {
            platform: "mac-arm64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/mac-arm64/chrome-mac-arm64.zip",
            sha256: "e4d6b2ed13ff288fc7500bb6e7398a20c173e74457f8514c0fb930811952f300",
            exe: "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        }),
        // Hashes recorded on 2026-12-09 from the published zips (a zip's SHA-256 does not depend on the host that
        // computes it); the extracted layout was read from the archive listing. Never run on Windows or Linux yet.
        ("windows", _) => Ok(Pin {
            platform: "win64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/win64/chrome-win64.zip",
            sha256: "d0a7815ae8a34213d3ebf1a212f012b19465d85d2d1518158e3fe27126214337",
            exe: "chrome-win64/chrome.exe",
        }),
        ("linux", "x86_64") => Ok(Pin {
            platform: "linux64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/linux64/chrome-linux64.zip",
            sha256: "6cd5523dce2a8fe69e1578f36602afcee2ddda3d89ca8030abe25d60929353f7",
            exe: "chrome-linux64/chrome",
        }),
        (os, arch) => err(format!("no pin for {os}/{arch}")),
    }
}

/// Download (if not cached), verify hash, extract. Returns the executable path.
pub fn ensure_chrome(root: &Path, record: bool) -> Res<PathBuf> {
    let pin = pin_for_host()?;
    let dir = root.join(VERSION).join(pin.platform);
    let exe = dir.join(pin.exe);
    if exe.exists() {
        return Ok(exe);
    }
    if pin.sha256 == "UNRECORDED" && !record {
        return err(format!(
            "no recorded SHA-256 for {}: run fetch --record on that platform first",
            pin.platform
        ));
    }
    let zip_path = root.join(format!("{}-{}.zip.part", VERSION, pin.platform));
    fs::create_dir_all(root)?;
    let resp = ureq::get(pin.url).call()?;
    let mut reader = resp.into_body().into_reader();
    let mut file = fs::File::create(&zip_path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    let got: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if record {
        println!("sha256 {} {}", pin.platform, got);
    } else if got != pin.sha256 {
        fs::remove_file(&zip_path).ok();
        return err(format!("hash mismatch: expected {}, got {got}", pin.sha256));
    }
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    zip::ZipArchive::new(fs::File::open(&zip_path)?)?.extract(&dir)?;
    fs::remove_file(&zip_path).ok();
    if !exe.exists() {
        return err("extracted archive has no executable");
    }
    Ok(exe)
}

/// Cached install only (never downloads).
pub fn find_chrome(root: &Path) -> Option<PathBuf> {
    let pin = pin_for_host().ok()?;
    let exe = root.join(VERSION).join(pin.platform).join(pin.exe);
    exe.exists().then_some(exe)
}

/// Chrome-family browsers that are already installed, in the order to try them (never downloads). Used when the
/// pinned Chrome for Testing is not there, or has no build for this CPU (Linux arm64). `env` reads an environment
/// variable; the paths are built with the separator of `os` so the list can be checked on any host.
pub fn system_chrome_candidates(os: &str, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let var = |name: &str| env(name).filter(|v| !v.is_empty());
    let mut out: Vec<String> = vec![];
    match os {
        "macos" => {
            let apps = ["Google Chrome", "Chromium", "Microsoft Edge"];
            let mut roots = vec!["/Applications".to_string()];
            if let Some(home) = var("HOME") {
                roots.push(format!("{}/Applications", home.trim_end_matches('/')));
            }
            for root in roots {
                for app in apps {
                    out.push(format!("{root}/{app}.app/Contents/MacOS/{app}"));
                }
            }
        }
        "windows" => {
            // Edge ships with Windows, so it is the usual find; Chrome comes per machine or per user.
            let chrome = r"Google\Chrome\Application\chrome.exe";
            let chromium = r"Chromium\Application\chrome.exe";
            let edge = r"Microsoft\Edge\Application\msedge.exe";
            for (name, rel) in [("PROGRAMFILES", chrome), ("PROGRAMFILES(X86)", chrome), ("LOCALAPPDATA", chrome), ("LOCALAPPDATA", chromium), ("PROGRAMFILES(X86)", edge), ("PROGRAMFILES", edge)] {
                if let Some(base) = var(name) {
                    out.push(format!("{}\\{rel}", base.trim_end_matches('\\')));
                }
            }
        }
        // Linux and the other unixes: names on PATH, then the vendor folders. Snap and Flatpak builds are left out on
        // purpose: their confinement cannot use a profile folder outside their own area.
        _ => {
            let names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome", "microsoft-edge", "microsoft-edge-stable"];
            for dir in var("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty()) {
                for name in names {
                    out.push(format!("{}/{name}", dir.trim_end_matches('/')));
                }
            }
            out.extend(["/opt/google/chrome/chrome", "/opt/microsoft/msedge/msedge"].map(String::from));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.into_iter().filter(|p| seen.insert(p.clone())).map(PathBuf::from).collect()
}

/// The first installed browser of `system_chrome_candidates` for this machine.
pub fn find_system_chrome() -> Option<PathBuf> {
    system_chrome_candidates(std::env::consts::OS, &|name| std::env::var(name).ok()).into_iter().find(|p| p.is_file())
}

/// The browser to start: the pinned download when it is installed, else (only when `allow_system`) an installed one.
pub fn find_chrome_or_system(root: &Path, allow_system: bool) -> Option<PathBuf> {
    find_chrome(root).or_else(|| allow_system.then(find_system_chrome).flatten())
}

/// Which browser to start (decided before anything is downloaded or started).
#[derive(Debug, PartialEq)]
pub enum Choice {
    /// Start this program.
    Use(PathBuf),
    /// Download the pinned Chrome for Testing, then start it.
    Download,
    /// `chromePath` was given but is not a file.
    ExplicitMissing(PathBuf),
    /// Nothing usable and no permission to download.
    Missing,
}

/// The rules of the host `launch`, in order: an explicit `chromePath` always wins; then the pinned install; then an installed
/// Chrome, Chromium or Edge when `system` is allowed (no download of 200 MB where a browser already exists); then a download
/// when asked for and this platform has a pin.
pub fn choose_browser(explicit: Option<&Path>, pinned: Option<PathBuf>, download: bool, pin_exists: bool, system: Option<PathBuf>) -> Choice {
    if let Some(path) = explicit {
        return if path.is_file() { Choice::Use(path.into()) } else { Choice::ExplicitMissing(path.into()) };
    }
    if let Some(exe) = pinned {
        return Choice::Use(exe);
    }
    if let Some(exe) = system {
        return Choice::Use(exe);
    }
    if download && pin_exists {
        return Choice::Download;
    }
    Choice::Missing
}

/// Where the pinned Chrome for Testing lives when the caller names no folder: `CODEBOT_CHROME_ROOT`, else the app data folder
/// of the app (`CODEBOT_USER_DATA`, or the Electron `appData` of this OS plus `CodeBot`) plus `chrome-for-testing`. The same folder
/// the TS side passes as `chromeRoot` (`browser-signals.ts`).
pub fn default_root(os: &str, env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let var = |name: &str| env(name).filter(|v| !v.is_empty());
    if let Some(root) = var("CODEBOT_CHROME_ROOT") {
        return PathBuf::from(root);
    }
    if let Some(data) = var("CODEBOT_USER_DATA") {
        return PathBuf::from(data).join("chrome-for-testing");
    }
    let app_data = match os {
        "windows" => var("APPDATA").or_else(|| var("USERPROFILE").map(|home| format!("{}\\AppData\\Roaming", home.trim_end_matches('\\')))),
        "macos" => var("HOME").map(|home| format!("{}/Library/Application Support", home.trim_end_matches('/'))),
        _ => var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|home| format!("{}/.config", home.trim_end_matches('/')))),
    };
    let sep = if os == "windows" { "\\" } else { "/" };
    match app_data {
        Some(base) => PathBuf::from(format!("{}{sep}CodeBot{sep}chrome-for-testing", base.trim_end_matches(sep))),
        None => std::env::temp_dir().join("CodeBot").join("chrome-for-testing"),
    }
}

pub fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
    }
    fn texts(v: Vec<PathBuf>) -> Vec<String> {
        v.into_iter().map(|p| p.display().to_string()).collect()
    }

    #[test]
    fn every_pinned_platform_has_a_recorded_hash_and_the_same_version() {
        let mut hashes = vec![];
        for (os, arch, platform, exe) in [
            ("macos", "aarch64", "mac-arm64", "Google Chrome for Testing"),
            ("windows", "x86_64", "win64", "chrome.exe"),
            ("windows", "aarch64", "win64", "chrome.exe"),
            ("linux", "x86_64", "linux64", "chrome-linux64/chrome"),
        ] {
            let pin = pin_for(os, arch).unwrap();
            assert_eq!(pin.platform, platform);
            assert!(pin.exe.ends_with(exe), "{os}: {}", pin.exe);
            assert!(pin.sha256.len() == 64 && pin.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{os}: {}", pin.sha256);
            assert!(pin.url.contains(&format!("/{VERSION}/{platform}/")), "{}", pin.url);
            hashes.push(pin.sha256);
        }
        hashes.dedup();
        assert_eq!(hashes.len(), 3, "mac, win64 (shared by both CPUs) and linux64 differ");
        assert!(pin_for("linux", "aarch64").is_err() && pin_for("macos", "x86_64").is_err());
    }

    #[test]
    fn windows_candidates_follow_the_environment() {
        let e = env(&[("PROGRAMFILES", r"C:\Program Files"), ("PROGRAMFILES(X86)", r"C:\Program Files (x86)\"), ("LOCALAPPDATA", r"C:\Users\a\AppData\Local")]);
        assert_eq!(
            texts(system_chrome_candidates("windows", &e)),
            [
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                r"C:\Users\a\AppData\Local\Google\Chrome\Application\chrome.exe",
                r"C:\Users\a\AppData\Local\Chromium\Application\chrome.exe",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            ]
        );
        // Missing variables just drop their entries.
        assert_eq!(system_chrome_candidates("windows", &env(&[])).len(), 0);
        assert_eq!(system_chrome_candidates("windows", &env(&[("PROGRAMFILES", "")])).len(), 0);
    }

    #[test]
    fn linux_candidates_search_path_then_vendor_folders() {
        let c = texts(system_chrome_candidates("linux", &env(&[("PATH", "/usr/local/bin::/usr/bin/")])));
        assert_eq!(c[0], "/usr/local/bin/google-chrome");
        assert!(c.contains(&"/usr/bin/chromium".to_string()) && c.contains(&"/usr/bin/microsoft-edge".to_string()));
        assert_eq!(&c[c.len() - 2..], ["/opt/google/chrome/chrome", "/opt/microsoft/msedge/msedge"]);
        assert!(!c.iter().any(|p| p.contains("snap")));
        // No PATH: only the vendor folders; a repeated PATH entry is listed once.
        assert_eq!(texts(system_chrome_candidates("linux", &env(&[]))).len(), 2);
        let twice = texts(system_chrome_candidates("linux", &env(&[("PATH", "/usr/bin:/usr/bin")])));
        assert_eq!(twice.iter().filter(|p| *p == "/usr/bin/chromium").count(), 1);
    }

    #[test]
    fn macos_candidates_look_in_both_applications_folders() {
        let c = texts(system_chrome_candidates("macos", &env(&[("HOME", "/Users/a")])));
        assert_eq!(c[0], "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        assert_eq!(c[3], "/Users/a/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        assert_eq!(c.len(), 6);
        assert_eq!(system_chrome_candidates("macos", &env(&[])).len(), 3);
    }

    #[test]
    fn the_choice_follows_the_rules_in_order() {
        let (pinned, system) = (Some(PathBuf::from("/pinned/chrome")), Some(PathBuf::from("/usr/bin/chromium")));
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        // explicit path first, only when it is a file
        assert_eq!(choose_browser(Some(&here), pinned.clone(), true, true, system.clone()), Choice::Use(here.clone()));
        let gone = PathBuf::from("/nonexistent/chrome");
        assert_eq!(choose_browser(Some(&gone), pinned.clone(), true, true, system.clone()), Choice::ExplicitMissing(gone));
        // then the pinned install, then an installed browser (no download where one exists), then a download
        assert_eq!(choose_browser(None, pinned.clone(), true, true, system.clone()), Choice::Use("/pinned/chrome".into()));
        assert_eq!(choose_browser(None, None, true, true, system.clone()), Choice::Use("/usr/bin/chromium".into()));
        assert_eq!(choose_browser(None, None, true, true, None), Choice::Download);
        assert_eq!(choose_browser(None, None, true, false, None), Choice::Missing, "no pin for this platform");
        assert_eq!(choose_browser(None, None, false, true, None), Choice::Missing, "no permission to download");
        assert_eq!(choose_browser(None, None, false, false, system), Choice::Use("/usr/bin/chromium".into()));
    }

    #[test]
    fn the_default_root_is_the_app_data_folder_of_each_system() {
        let e = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
        };
        let shown = |p: PathBuf| p.display().to_string();
        assert_eq!(
            shown(default_root("macos", &e(&[("HOME", "/Users/a/")]))),
            "/Users/a/Library/Application Support/CodeBot/chrome-for-testing"
        );
        assert_eq!(shown(default_root("linux", &e(&[("HOME", "/home/a")]))), "/home/a/.config/CodeBot/chrome-for-testing");
        assert_eq!(
            shown(default_root("linux", &e(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/cfg")]))),
            "/cfg/CodeBot/chrome-for-testing"
        );
        assert_eq!(
            shown(default_root("windows", &e(&[("APPDATA", r"C:\Users\a\AppData\Roaming")]))),
            r"C:\Users\a\AppData\Roaming\CodeBot\chrome-for-testing"
        );
        assert_eq!(
            shown(default_root("windows", &e(&[("USERPROFILE", r"C:\Users\a")]))),
            r"C:\Users\a\AppData\Roaming\CodeBot\chrome-for-testing"
        );
        // The app's own folder and the explicit override win, in that order.
        assert_eq!(shown(default_root("macos", &e(&[("HOME", "/h"), ("CODEBOT_USER_DATA", "/data")]))), "/data/chrome-for-testing");
        assert_eq!(
            shown(default_root("linux", &e(&[("CODEBOT_USER_DATA", "/data"), ("CODEBOT_CHROME_ROOT", "/opt/chrome-root")]))),
            "/opt/chrome-root"
        );
        // Nothing known: a folder under the temp dir.
        assert_eq!(default_root("linux", &e(&[])), std::env::temp_dir().join("CodeBot").join("chrome-for-testing"));
    }

    #[test]
    fn the_pinned_install_wins_and_system_browsers_need_permission() {
        let nowhere = Path::new("/nonexistent/obc-chrome-root");
        assert_eq!(find_chrome_or_system(nowhere, false), None);
        // With permission the answer is whatever this machine has (possibly nothing), never an error.
        let found = find_chrome_or_system(nowhere, true);
        assert_eq!(found, find_system_chrome());
    }
}
