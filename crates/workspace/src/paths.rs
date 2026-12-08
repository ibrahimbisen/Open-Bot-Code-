//! Port of src/main/explorer/explorer-paths.ts and src/backend/path-containment.ts.
use crate::error::{Error, Reason, Result, is_missing_io, text};
use crate::limits;
use serde::Serialize;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Root {
    pub path: String,
    pub name: String,
}

pub fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `path.resolve` for an absolute input: removes `.` and `..` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                // Never pop the root or a prefix.
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn fold(component: &std::ffi::OsStr) -> String {
    let text = component.to_string_lossy();
    if cfg!(windows) { text.to_lowercase() } else { text.into_owned() }
}

/// `isPathInside(root, target)`: equal or below, compared by components.
pub fn is_inside(root: &Path, target: &Path) -> bool {
    let mut base = root.components();
    let mut path = target.components();
    loop {
        match (base.next(), path.next()) {
            (None, _) => return true,
            (Some(_), None) => return false,
            (Some(a), Some(b)) => {
                if fold(a.as_os_str()) != fold(b.as_os_str()) {
                    return false;
                }
            }
        }
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a.components().count() == b.components().count() && is_inside(a, b)
}

pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(path)
}

pub fn resolve_roots(folders: &[String]) -> Vec<Root> {
    let mut seen = std::collections::HashSet::new();
    let mut roots = Vec::new();
    for folder in folders.iter().take(limits::ROOTS) {
        let path = Path::new(folder);
        if !path.is_absolute() {
            continue;
        }
        let Ok(real) = real_path(path) else { continue };
        if !std::fs::metadata(&real).map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        let path = s(&real);
        let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| path.clone());
        if seen.insert(path.clone()) {
            roots.push(Root { path, name });
        }
    }
    roots
}

#[derive(Debug, Clone)]
pub struct Resolved {
    pub path: PathBuf,
    pub real: PathBuf,
}

fn lexical(input: &str) -> Result<PathBuf> {
    let path = Path::new(input);
    if input.contains('\0') || !path.is_absolute() {
        return Err(Error::outside());
    }
    Ok(normalize(path))
}

fn require_inside(roots: &[Root], real: &Path) -> Result<()> {
    if roots.iter().any(|root| is_inside(Path::new(&root.path), real)) { Ok(()) } else { Err(Error::outside()) }
}

pub fn resolve_inside(roots: &[Root], input: &str) -> Result<Resolved> {
    let path = lexical(input)?;
    match real_path(&path) {
        Ok(real) => {
            require_inside(roots, &real)?;
            Ok(Resolved { path, real })
        }
        Err(error) if is_missing_io(&error) => {
            resolve_parent(roots, &path)?;
            Err(Error::missing())
        }
        Err(error) => Err(error.into()),
    }
}

fn resolve_parent(roots: &[Root], path: &Path) -> Result<PathBuf> {
    let parent = match path.parent() {
        Some(parent) if parent != path => parent.to_path_buf(),
        _ => return Err(Error::outside()),
    };
    match real_path(&parent) {
        Ok(real) => {
            require_inside(roots, &real)?;
            Ok(real)
        }
        Err(error) if is_missing_io(&error) => {
            resolve_parent(roots, &parent)?;
            Err(Error::missing())
        }
        Err(error) => Err(error.into()),
    }
}

pub fn resolve_entry(roots: &[Root], input: &str) -> Result<Resolved> {
    let path = lexical(input)?;
    let parent = resolve_parent(roots, &path)?;
    let real = parent.join(path.file_name().unwrap_or_default());
    if roots.iter().any(|root| same_path(Path::new(&root.path), &real) || same_path(Path::new(&root.path), &path)) {
        return Err(Error::refused(Reason::Root, text::ROOT_PROTECTED));
    }
    Ok(Resolved { path, real })
}

pub struct Target {
    pub path: PathBuf,
    pub real: PathBuf,
    pub exists: bool,
}

pub fn resolve_target(roots: &[Root], input: &str) -> Result<Target> {
    match resolve_inside(roots, input) {
        Ok(r) => Ok(Target { path: r.path, real: r.real, exists: true }),
        Err(error) if error.is_refused(Reason::Missing) => {
            let path = lexical(input)?;
            let real = resolve_parent(roots, &path)?.join(path.file_name().unwrap_or_default());
            Ok(Target { path, real, exists: false })
        }
        Err(error) => Err(error),
    }
}

pub fn resolve_nearest(roots: &[Root], input: &str) -> Result<PathBuf> {
    let path = lexical(input)?;
    let mut missing_parts: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path.clone();
    loop {
        match real_path(&current) {
            Ok(real) => {
                require_inside(roots, &real)?;
                let mut out = real;
                for part in &missing_parts {
                    out.push(part);
                }
                return Ok(out);
            }
            Err(error) if is_missing_io(&error) => {}
            Err(error) => return Err(error.into()),
        }
        let parent = match current.parent() {
            Some(parent) if parent != current => parent.to_path_buf(),
            _ => return Err(Error::outside()),
        };
        missing_parts.insert(0, current.file_name().unwrap_or_default().to_owned());
        current = parent;
    }
}

const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9",
    "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7",
];

fn is_valid_entry_name(name: &str, windows: bool) -> bool {
    // JS `length` counts UTF-16 units.
    if name.is_empty() || name.encode_utf16().count() > limits::NAME {
        return false;
    }
    if name == "." || name == ".." || name.contains(['\0', '/', '\\']) {
        return false;
    }
    if !windows {
        return true;
    }
    if name.chars().any(|c| (c as u32) < 0x20) {
        return false;
    }
    if name.contains(['<', '>', ':', '"', '|', '?', '*']) || name.ends_with(['.', ' ']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_lowercase();
    let reserved = WINDOWS_RESERVED.contains(&stem.as_str()) || stem == "lpt8" || stem == "lpt9";
    !reserved
}

pub fn require_entry_name(name: &str) -> Result<&str> {
    if is_valid_entry_name(name, cfg!(windows)) { Ok(name) } else { Err(Error::refused(Reason::Name, text::INVALID_NAME)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_valid_entry_name("a.txt", false));
        assert!(!is_valid_entry_name("..", false));
        assert!(!is_valid_entry_name("a/b", false));
        assert!(!is_valid_entry_name("", false));
        assert!(is_valid_entry_name("con", false));
        assert!(!is_valid_entry_name("con.txt", true));
        assert!(!is_valid_entry_name("lpt9", true));
        assert!(!is_valid_entry_name("a.", true));
        assert!(!is_valid_entry_name(&"x".repeat(256), false));
    }

    #[test]
    fn inside() {
        assert!(is_inside(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_inside(Path::new("/a/b"), Path::new("/a/b/c")));
        assert!(!is_inside(Path::new("/a/b"), Path::new("/a/bc")));
        assert!(!is_inside(Path::new("/a/b"), Path::new("/a")));
        assert_eq!(normalize(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
    }
}
