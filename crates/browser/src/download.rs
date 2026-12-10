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
    let got = fetch_zip(pin.url, &root.join(format!("{}-{}.zip.part", VERSION, pin.platform)), &dir, &|_, _| {}, &|got| {
        if record || got == pin.sha256 { Ok(()) } else { err(format!("hash mismatch: expected {}, got {got}", pin.sha256)) }
    })?;
    if record {
        println!("sha256 {} {}", pin.platform, got);
    }
    if !exe.exists() {
        return err("extracted archive has no executable");
    }
    Ok(exe)
}

/// Download `url` to `part`, hash it, let `check` accept the SHA-256 (hex), then extract it into `dir` (replaced).
/// `progress(received, total)` follows the download. Returns the hash.
fn fetch_zip(url: &str, part: &Path, dir: &Path, progress: &dyn Fn(u64, Option<u64>), check: &dyn Fn(&str) -> Res<()>) -> Res<String> {
    if let Some(parent) = part.parent() {
        fs::create_dir_all(parent)?;
    }
    let resp = ureq::get(url).call()?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let mut reader = resp.into_body().into_reader();
    let mut file = fs::File::create(part)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut received = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        received += n as u64;
        progress(received, total);
    }
    file.sync_all()?;
    drop(file);
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if let Err(e) = check(&got) {
        fs::remove_file(part).ok();
        return Err(e);
    }
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let extracted = zip::ZipArchive::new(fs::File::open(part)?).and_then(|mut z| z.extract(dir));
    fs::remove_file(part).ok();
    if let Err(e) = extracted {
        let _ = fs::remove_dir_all(dir);
        return Err(e.into());
    }
    Ok(got)
}

/// Cached install only (never downloads).
pub fn find_chrome(root: &Path) -> Option<PathBuf> {
    let pin = pin_for_host().ok()?;
    let exe = root.join(VERSION).join(pin.platform).join(pin.exe);
    exe.exists().then_some(exe)
}

/// Chrome Headless Shell of the pinned Chrome for Testing release: the browser the app downloads (once, after the person
/// agreed) when no Chromium browser is installed. About half the download of the full Chrome for Testing, no window
/// code, and less memory per page; it runs headless only, which is all the agents' browser needs.
pub struct ShellPin {
    pub platform: &'static str,
    pub url: &'static str,
    /// SHA-256 of the zip, once recorded in this repo (`fetch --record`). Until then the download trusts HTTPS and the
    /// hash of the first download is kept next to the install, and a later download must match it.
    pub sha256: Option<&'static str>,
    /// Executable path relative to the extracted directory.
    pub exe: &'static str,
}

/// The Headless Shell pin for an OS and CPU (`std::env::consts` names). Linux arm64 has no build.
pub fn shell_pin_for(os: &str, arch: &str) -> Res<ShellPin> {
    macro_rules! pin {
        ($platform:literal, $exe:literal) => {
            ShellPin {
                platform: $platform,
                url: concat!("https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/", $platform, "/chrome-headless-shell-", $platform, ".zip"),
                sha256: None,
                exe: concat!("chrome-headless-shell-", $platform, "/", $exe),
            }
        };
    }
    match (os, arch) {
        ("macos", "aarch64") => Ok(pin!("mac-arm64", "chrome-headless-shell")),
        ("macos", "x86_64") => Ok(pin!("mac-x64", "chrome-headless-shell")),
        ("windows", "x86") => Ok(pin!("win32", "chrome-headless-shell.exe")),
        ("windows", _) => Ok(pin!("win64", "chrome-headless-shell.exe")),
        ("linux", "x86_64") => Ok(pin!("linux64", "chrome-headless-shell")),
        (os, arch) => err(format!("Chrome Headless Shell has no build for {os}/{arch}.")),
    }
}

fn shell_dir(root: &Path, pin: &ShellPin) -> PathBuf {
    root.join(VERSION).join(format!("headless-shell-{}", pin.platform))
}

/// The downloaded Headless Shell under `root`, if it is there (never downloads).
pub fn find_headless_shell(root: &Path) -> Option<PathBuf> {
    let pin = shell_pin_for(std::env::consts::OS, std::env::consts::ARCH).ok()?;
    let exe = shell_dir(root, &pin).join(pin.exe);
    exe.is_file().then_some(exe)
}

/// The browser already downloaded under `root`: the Headless Shell, else a pinned Chrome for Testing (older installs
/// and the test machines).
pub fn find_downloaded(root: &Path) -> Option<PathBuf> {
    find_headless_shell(root).or_else(|| find_chrome(root))
}

/// Download and unpack the Headless Shell under `root` (only call this after the person agreed). Returns its program.
pub fn ensure_headless_shell(root: &Path, progress: &dyn Fn(u64, Option<u64>)) -> Res<PathBuf> {
    let pin = shell_pin_for(std::env::consts::OS, std::env::consts::ARCH)?;
    let dir = shell_dir(root, &pin);
    let exe = dir.join(pin.exe);
    if exe.is_file() {
        return Ok(exe);
    }
    let kept = root.join(VERSION).join(format!("headless-shell-{}.sha256", pin.platform));
    let expected = pin.sha256.map(String::from).or_else(|| fs::read_to_string(&kept).ok().map(|t| t.trim().to_string()));
    let part = root.join(VERSION).join(format!("headless-shell-{}.zip.part", pin.platform));
    let got = fetch_zip(pin.url, &part, &dir, progress, &|got| match &expected {
        Some(want) if want != got => err(format!("The download of Chrome Headless Shell is not the expected file (SHA-256 {got}, expected {want}).")),
        _ => Ok(()),
    })?;
    if pin.sha256.is_none() {
        fs::write(&kept, format!("{got}\n"))?;
    }
    if !exe.is_file() {
        let _ = fs::remove_dir_all(&dir);
        return err("The downloaded Chrome Headless Shell has no program in it.");
    }
    Ok(exe)
}

/// The installed Chromium browsers the agents' browser can use (each with its own profile folder, never the person's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BrowserKind {
    Brave,
    Chrome,
    Edge,
    Chromium,
}

impl BrowserKind {
    /// `brave`, `chrome`, `edge`, `chromium` (also `google-chrome`, `microsoft-edge`, `msedge`), any case.
    pub fn parse(name: &str) -> Option<BrowserKind> {
        match name.trim().to_ascii_lowercase().as_str() {
            "brave" => Some(BrowserKind::Brave),
            "chrome" | "google-chrome" => Some(BrowserKind::Chrome),
            "edge" | "msedge" | "microsoft-edge" => Some(BrowserKind::Edge),
            "chromium" => Some(BrowserKind::Chromium),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BrowserKind::Brave => "brave",
            BrowserKind::Chrome => "chrome",
            BrowserKind::Edge => "edge",
            BrowserKind::Chromium => "chromium",
        }
    }
}

/// The default order (manager decision 2026-12-09): Brave, then Chrome, then Edge, then Chromium.
pub const DEFAULT_ORDER: [BrowserKind; 4] = [BrowserKind::Brave, BrowserKind::Chrome, BrowserKind::Edge, BrowserKind::Chromium];

/// An order from a setting text (`"brave,chrome,edge,chromium"`, any separators): unknown names are skipped, repeats
/// count once, and an empty result is the default order.
pub fn parse_order(text: &str) -> Vec<BrowserKind> {
    let mut out: Vec<BrowserKind> = vec![];
    for kind in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter_map(BrowserKind::parse) {
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    if out.is_empty() { DEFAULT_ORDER.to_vec() } else { out }
}

/// Where `kind` is installed on `os`, in the order to try (never downloads). `env` reads an environment variable; the
/// paths are built with the separator of `os`, so every list can be checked on any host.
pub fn browser_candidates(os: &str, kind: BrowserKind, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let var = |name: &str| env(name).filter(|v| !v.is_empty());
    let mut out: Vec<String> = vec![];
    match os {
        "macos" => {
            let app = match kind {
                BrowserKind::Brave => "Brave Browser",
                BrowserKind::Chrome => "Google Chrome",
                BrowserKind::Edge => "Microsoft Edge",
                BrowserKind::Chromium => "Chromium",
            };
            let mut roots = vec!["/Applications".to_string()];
            if let Some(home) = var("HOME") {
                roots.push(format!("{}/Applications", home.trim_end_matches('/')));
            }
            for root in roots {
                out.push(format!("{root}/{app}.app/Contents/MacOS/{app}"));
            }
        }
        "windows" => {
            // Per machine (Program Files, both views) and per user (Local AppData).
            let rel = match kind {
                BrowserKind::Brave => r"BraveSoftware\Brave-Browser\Application\brave.exe",
                BrowserKind::Chrome => r"Google\Chrome\Application\chrome.exe",
                BrowserKind::Edge => r"Microsoft\Edge\Application\msedge.exe",
                BrowserKind::Chromium => r"Chromium\Application\chrome.exe",
            };
            for name in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
                if let Some(base) = var(name) {
                    out.push(format!("{}\\{rel}", base.trim_end_matches('\\')));
                }
            }
        }
        // Linux and the other unixes: names on PATH, then the vendor folders. Snap and Flatpak builds are left out (see
        // `confined_launcher`): their confinement cannot use a profile folder outside their own area.
        _ => {
            let (names, folders): (&[&str], &[&str]) = match kind {
                BrowserKind::Brave => (&["brave-browser", "brave-browser-stable", "brave"], &["/opt/brave.com/brave/brave"]),
                BrowserKind::Chrome => (&["google-chrome", "google-chrome-stable", "chrome"], &["/opt/google/chrome/chrome"]),
                BrowserKind::Edge => (&["microsoft-edge", "microsoft-edge-stable"], &["/opt/microsoft/msedge/msedge"]),
                BrowserKind::Chromium => (&["chromium", "chromium-browser"], &[]),
            };
            for dir in var("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty()) {
                for name in names {
                    out.push(format!("{}/{name}", dir.trim_end_matches('/')));
                }
            }
            out.extend(folders.iter().map(|f| f.to_string()));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.into_iter().filter(|p| seen.insert(p.clone())).map(PathBuf::from).collect()
}

/// Every candidate of `order` on `os`, kind by kind.
pub fn installed_candidates(os: &str, order: &[BrowserKind], env: &dyn Fn(&str) -> Option<String>) -> Vec<(BrowserKind, PathBuf)> {
    order.iter().flat_map(|&kind| browser_candidates(os, kind, env).into_iter().map(move |p| (kind, p))).collect()
}

/// The Chromium browsers of the old (default-order) list, paths only.
pub fn system_chrome_candidates(os: &str, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    installed_candidates(os, &DEFAULT_ORDER, env).into_iter().map(|(_, p)| p).collect()
}

/// A Snap or Flatpak launcher (Linux): the program it starts cannot use a profile folder outside its own area, so it
/// is not used. Seen through the real path (`/snap/...`, `.../flatpak/...`) or a launcher script that runs `snap`.
pub fn confined_launcher(path: &Path) -> bool {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = real.to_string_lossy();
    if text.starts_with("/snap/") || text.contains("/flatpak/") {
        return true;
    }
    let mut head = [0u8; 1024];
    let n = fs::File::open(&real).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..n]);
    head.starts_with("#!") && (head.contains("/snap/bin/") || head.contains("snap run") || head.contains("flatpak run"))
}

/// The first installed browser of `order` on this machine.
pub fn find_installed(order: &[BrowserKind]) -> Option<(BrowserKind, PathBuf)> {
    let linux_like = !matches!(std::env::consts::OS, "macos" | "windows");
    installed_candidates(std::env::consts::OS, order, &|name| std::env::var(name).ok())
        .into_iter()
        .find(|(_, p)| p.is_file() && !(linux_like && confined_launcher(p)))
}

/// The first installed browser of the default order.
pub fn find_system_chrome() -> Option<PathBuf> {
    find_installed(&DEFAULT_ORDER).map(|(_, p)| p)
}

/// The browser to start: the downloaded one when it is installed, else (only when `allow_system`) an installed one.
pub fn find_chrome_or_system(root: &Path, allow_system: bool) -> Option<PathBuf> {
    find_downloaded(root).or_else(|| allow_system.then(find_system_chrome).flatten())
}

/// The start of the error text when no browser can be started (the host answers it with code `NO_BROWSER`).
/// False when `CODEBOT_BROWSER_SYSTEM` is `0`, `false` or `off` (tests, e2e): no installed browser is used, whatever
/// `launch` asks.
pub fn system_browsers_allowed(env: &dyn Fn(&str) -> Option<String>) -> bool {
    !env("CODEBOT_BROWSER_SYSTEM").is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off"))
}

pub const NO_BROWSER: &str = "No browser for the agents was found";

/// Which browser to start (decided before anything is downloaded or started).
#[derive(Debug, PartialEq)]
pub enum Choice {
    /// Start this program.
    Use(PathBuf),
    /// Download Chrome Headless Shell (the caller agreed), then start it.
    Download,
    /// `chromePath` was given but is not a file.
    ExplicitMissing(PathBuf),
    /// Nothing usable and no permission to download.
    Missing,
}

/// The rules of the host `launch`, in order: an explicit `chromePath` always wins; then an installed browser (`system`:
/// Brave, Chrome, Edge, Chromium in the configured order, when the caller allows installed browsers); then the browser
/// downloaded earlier under the app's folder (`downloaded`); then a download, only when the caller says the person
/// agreed (`download`) and this platform has a build.
pub fn choose_browser(explicit: Option<&Path>, system: Option<PathBuf>, downloaded: Option<PathBuf>, download: bool, can_download: bool) -> Choice {
    if let Some(path) = explicit {
        return if path.is_file() { Choice::Use(path.into()) } else { Choice::ExplicitMissing(path.into()) };
    }
    if let Some(exe) = system {
        return Choice::Use(exe);
    }
    if let Some(exe) = downloaded {
        return Choice::Use(exe);
    }
    if download && can_download {
        return Choice::Download;
    }
    Choice::Missing
}

/// Default profile folders of the person's own browsers on `os` (Chrome, Brave, Edge, Chromium, plus Chrome Beta, Dev and
/// Canary). The agents' browser never starts with one of these, or a folder inside one.
pub fn personal_profile_roots(os: &str, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let var = |name: &str| env(name).filter(|v| !v.is_empty());
    let mut out = vec![];
    match os {
        "macos" => {
            if let Some(home) = var("HOME") {
                let base = format!("{}/Library/Application Support", home.trim_end_matches('/'));
                for dir in ["Google/Chrome", "Google/Chrome Beta", "Google/Chrome Dev", "Google/Chrome Canary", "BraveSoftware/Brave-Browser", "BraveSoftware/Brave-Browser-Beta", "BraveSoftware/Brave-Browser-Nightly", "Microsoft Edge", "Microsoft Edge Beta", "Microsoft Edge Dev", "Chromium"] {
                    out.push(format!("{base}/{dir}"));
                }
            }
        }
        "windows" => {
            if let Some(local) = var("LOCALAPPDATA") {
                let base = local.trim_end_matches('\\').to_string();
                for dir in [r"Google\Chrome\User Data", r"Google\Chrome Beta\User Data", r"Google\Chrome SxS\User Data", r"BraveSoftware\Brave-Browser\User Data", r"Microsoft\Edge\User Data", r"Microsoft\Edge Beta\User Data", r"Chromium\User Data"] {
                    out.push(format!("{base}\\{dir}"));
                }
            }
        }
        _ => {
            let config = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| format!("{}/.config", h.trim_end_matches('/'))));
            if let Some(config) = config {
                for dir in ["google-chrome", "google-chrome-beta", "google-chrome-unstable", "BraveSoftware/Brave-Browser", "microsoft-edge", "microsoft-edge-beta", "chromium"] {
                    out.push(format!("{}/{dir}", config.trim_end_matches('/')));
                }
            }
        }
    }
    out.into_iter().map(PathBuf::from).collect()
}

/// `path` with links resolved as far as it exists (a folder that is not made yet keeps its remaining parts).
fn real_path(path: &Path) -> PathBuf {
    let mut rest = vec![];
    let mut at = path;
    loop {
        if let Ok(real) = fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |acc: PathBuf, part| acc.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// True when `profile` is (or is inside) one of the person's own browser profiles. Compared without case on macOS and
/// Windows (their usual file systems ignore it); the real path is used where the folder exists.
pub fn is_personal_profile(os: &str, profile: &Path, env: &dyn Fn(&str) -> Option<String>) -> bool {
    let norm = |p: &Path| -> String {
        let real = real_path(p);
        let text = real.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/').to_string();
        if os == "linux" { text } else { text.to_lowercase() }
    };
    let target = norm(profile);
    personal_profile_roots(os, env).iter().any(|root| {
        let root = norm(root);
        target == root || target.starts_with(&format!("{root}/"))
    })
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
    fn windows_candidates_follow_the_environment_and_the_order() {
        let e = env(&[("PROGRAMFILES", r"C:\Program Files"), ("PROGRAMFILES(X86)", r"C:\Program Files (x86)\"), ("LOCALAPPDATA", r"C:\Users\a\AppData\Local")]);
        assert_eq!(
            texts(system_chrome_candidates("windows", &e)),
            [
                r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"C:\Users\a\AppData\Local\BraveSoftware\Brave-Browser\Application\brave.exe",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                r"C:\Users\a\AppData\Local\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Users\a\AppData\Local\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\Chromium\Application\chrome.exe",
                r"C:\Program Files (x86)\Chromium\Application\chrome.exe",
                r"C:\Users\a\AppData\Local\Chromium\Application\chrome.exe",
            ]
        );
        // Another order from the setting: Edge first, Brave left out.
        let kinds: Vec<_> = installed_candidates("windows", &parse_order("edge, chrome"), &e).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, [BrowserKind::Edge, BrowserKind::Edge, BrowserKind::Edge, BrowserKind::Chrome, BrowserKind::Chrome, BrowserKind::Chrome]);
        // Missing variables just drop their entries.
        assert_eq!(system_chrome_candidates("windows", &env(&[])).len(), 0);
        assert_eq!(system_chrome_candidates("windows", &env(&[("PROGRAMFILES", "")])).len(), 0);
    }

    #[test]
    fn linux_candidates_search_path_then_vendor_folders_brave_first() {
        let c = texts(system_chrome_candidates("linux", &env(&[("PATH", "/usr/local/bin::/usr/bin/")])));
        assert_eq!(c[0], "/usr/local/bin/brave-browser");
        let at = |p: &str| c.iter().position(|x| x == p).unwrap_or_else(|| panic!("{p} missing"));
        assert!(at("/opt/brave.com/brave/brave") < at("/usr/local/bin/google-chrome"));
        assert!(at("/opt/google/chrome/chrome") < at("/usr/local/bin/microsoft-edge"));
        assert!(at("/opt/microsoft/msedge/msedge") < at("/usr/local/bin/chromium"));
        assert!(c.contains(&"/usr/bin/chromium-browser".to_string()));
        assert!(!c.iter().any(|p| p.contains("snap")));
        // No PATH: only the vendor folders; a repeated PATH entry is listed once.
        assert_eq!(texts(system_chrome_candidates("linux", &env(&[]))), ["/opt/brave.com/brave/brave", "/opt/google/chrome/chrome", "/opt/microsoft/msedge/msedge"]);
        let twice = texts(system_chrome_candidates("linux", &env(&[("PATH", "/usr/bin:/usr/bin")])));
        assert_eq!(twice.iter().filter(|p| *p == "/usr/bin/chromium").count(), 1);
    }

    #[test]
    fn macos_candidates_look_in_both_applications_folders_brave_first() {
        let c = texts(system_chrome_candidates("macos", &env(&[("HOME", "/Users/a")])));
        assert_eq!(
            c,
            [
                "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                "/Users/a/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Users/a/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "/Users/a/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
                "/Users/a/Applications/Chromium.app/Contents/MacOS/Chromium",
            ]
        );
        assert_eq!(system_chrome_candidates("macos", &env(&[])).len(), 4);
    }

    #[test]
    fn the_switch_for_installed_browsers_is_read_like_the_app_reads_it() {
        assert!(system_browsers_allowed(&|_| None));
        for off in ["0", "false", " OFF "] {
            assert!(!system_browsers_allowed(&|_| Some(off.to_owned())), "{off}");
        }
        assert!(system_browsers_allowed(&|_| Some("1".to_owned())));
    }

    #[test]
    fn the_order_setting_is_read_leniently() {
        assert_eq!(parse_order(""), DEFAULT_ORDER);
        assert_eq!(parse_order("nonsense"), DEFAULT_ORDER);
        assert_eq!(parse_order("Chrome;brave chrome , MSEDGE"), [BrowserKind::Chrome, BrowserKind::Brave, BrowserKind::Edge]);
        for kind in DEFAULT_ORDER {
            assert_eq!(BrowserKind::parse(kind.name()), Some(kind));
        }
    }

    #[test]
    fn the_choice_follows_the_rules_in_order() {
        let (system, downloaded) = (Some(PathBuf::from("/usr/bin/brave-browser")), Some(PathBuf::from("/data/headless-shell")));
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        // explicit path first, only when it is a file
        assert_eq!(choose_browser(Some(&here), system.clone(), downloaded.clone(), true, true), Choice::Use(here.clone()));
        let gone = PathBuf::from("/nonexistent/chrome");
        assert_eq!(choose_browser(Some(&gone), system.clone(), downloaded.clone(), true, true), Choice::ExplicitMissing(gone));
        // then an installed browser, then the one downloaded before, then a download (only with consent and a build)
        assert_eq!(choose_browser(None, system.clone(), downloaded.clone(), true, true), Choice::Use("/usr/bin/brave-browser".into()));
        assert_eq!(choose_browser(None, None, downloaded.clone(), true, true), Choice::Use("/data/headless-shell".into()));
        assert_eq!(choose_browser(None, None, None, true, true), Choice::Download);
        assert_eq!(choose_browser(None, None, None, true, false), Choice::Missing, "no build for this platform");
        assert_eq!(choose_browser(None, None, None, false, true), Choice::Missing, "no consent to download");
    }

    #[test]
    fn every_headless_shell_platform_has_a_url_of_the_pinned_release() {
        for (os, arch, platform, exe) in [
            ("macos", "aarch64", "mac-arm64", "chrome-headless-shell"),
            ("macos", "x86_64", "mac-x64", "chrome-headless-shell"),
            ("windows", "x86_64", "win64", "chrome-headless-shell.exe"),
            ("windows", "aarch64", "win64", "chrome-headless-shell.exe"),
            ("windows", "x86", "win32", "chrome-headless-shell.exe"),
            ("linux", "x86_64", "linux64", "chrome-headless-shell"),
        ] {
            let pin = shell_pin_for(os, arch).unwrap();
            assert_eq!(pin.platform, platform);
            assert_eq!(pin.url, format!("https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{platform}/chrome-headless-shell-{platform}.zip"));
            assert_eq!(pin.exe, format!("chrome-headless-shell-{platform}/{exe}"));
            if let Some(hash) = pin.sha256 {
                assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "{os}: {hash}");
            }
        }
        assert!(shell_pin_for("linux", "aarch64").is_err());
    }

    #[test]
    fn the_downloaded_browser_is_found_under_the_root_only() {
        let root = std::env::temp_dir().join(format!("obc-shell-{}", std::process::id()));
        assert_eq!(find_downloaded(&root), None);
        if let Ok(pin) = shell_pin_for(std::env::consts::OS, std::env::consts::ARCH) {
            let exe = shell_dir(&root, &pin).join(pin.exe);
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, b"").unwrap();
            assert_eq!(find_headless_shell(&root), Some(exe.clone()));
            assert_eq!(find_downloaded(&root), Some(exe));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_profile_of_the_persons_own_browser_is_recognised() {
        let mac = env(&[("HOME", "/Users/a")]);
        assert!(is_personal_profile("macos", Path::new("/Users/a/Library/Application Support/Google/Chrome"), &mac));
        assert!(is_personal_profile("macos", Path::new("/Users/a/Library/Application Support/BraveSoftware/Brave-Browser/Default/"), &mac));
        assert!(is_personal_profile("macos", Path::new("/users/A/library/application support/microsoft edge"), &mac));
        assert!(!is_personal_profile("macos", Path::new("/Users/a/Library/Application Support/CodeBot/browser-profiles/agent-1"), &mac));
        assert!(!is_personal_profile("macos", Path::new("/Users/a/Library/Application Support/Google/Chrome-for-agents"), &mac));
        let win = env(&[("LOCALAPPDATA", r"C:\Users\a\AppData\Local")]);
        assert!(is_personal_profile("windows", Path::new(r"C:\Users\a\AppData\Local\Google\Chrome\User Data"), &win));
        assert!(is_personal_profile("windows", Path::new(r"c:\users\a\appdata\local\BraveSoftware\Brave-Browser\User Data\Profile 1"), &win));
        assert!(!is_personal_profile("windows", Path::new(r"C:\Users\a\AppData\Roaming\CodeBot\profile"), &win));
        let linux = env(&[("HOME", "/home/a")]);
        assert!(is_personal_profile("linux", Path::new("/home/a/.config/google-chrome"), &linux));
        assert!(is_personal_profile("linux", Path::new("/home/a/.config/chromium/Default"), &linux));
        assert!(!is_personal_profile("linux", Path::new("/home/a/.config/Chromium"), &linux), "Linux names are case sensitive");
        assert!(!is_personal_profile("linux", Path::new("/home/a/.config/CodeBot/browser"), &linux));
    }

    #[test]
    fn snap_and_flatpak_launchers_are_recognised() {
        let dir = std::env::temp_dir().join(format!("obc-launchers-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let snap = dir.join("chromium-browser");
        fs::write(&snap, "#!/bin/sh\nexec /snap/bin/chromium \"$@\"\n").unwrap();
        let wrapper = dir.join("google-chrome");
        fs::write(&wrapper, "#!/bin/bash\nexec -a \"$0\" /opt/google/chrome/chrome \"$@\"\n").unwrap();
        assert!(confined_launcher(&snap));
        assert!(!confined_launcher(&wrapper));
        assert!(!confined_launcher(&dir.join("missing")));
        let _ = fs::remove_dir_all(&dir);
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
    fn the_downloaded_install_wins_and_system_browsers_need_permission() {
        let nowhere = Path::new("/nonexistent/obc-chrome-root");
        assert_eq!(find_chrome_or_system(nowhere, false), None);
        // With permission the answer is whatever this machine has (possibly nothing), never an error. Detection only:
        // no browser of this machine is started by any test.
        let found = find_chrome_or_system(nowhere, true);
        assert_eq!(found, find_system_chrome());
    }
}
