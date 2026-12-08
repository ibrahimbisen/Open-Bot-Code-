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
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(Pin {
            platform: "mac-arm64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/mac-arm64/chrome-mac-arm64.zip",
            sha256: "e4d6b2ed13ff288fc7500bb6e7398a20c173e74457f8514c0fb930811952f300",
            exe: "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        }),
        // Untested on this Mac; hashes must be recorded with `fetch --record` on those hosts.
        ("windows", _) => Ok(Pin {
            platform: "win64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/win64/chrome-win64.zip",
            sha256: "UNRECORDED",
            exe: "chrome-win64/chrome.exe",
        }),
        ("linux", "x86_64") => Ok(Pin {
            platform: "linux64",
            url: "https://storage.googleapis.com/chrome-for-testing-public/158.0.8127.107/linux64/chrome-linux64.zip",
            sha256: "UNRECORDED",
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
