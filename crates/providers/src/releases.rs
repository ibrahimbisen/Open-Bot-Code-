//! Runtime release verification. Ports the digest forms used by
//! `src/main/provider-runtime-releases.ts` (`sha256:<hex>` from GitHub assets, bare sha256 hex
//! from manifests, npm `sha512-<base64>` integrity) and `provider-runtime-blocklist.json`.
//! Network fetching of release metadata stays in the TS main process for now.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};
use tokio::io::AsyncReadExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveDigest {
    pub algorithm: Algorithm,
    pub hex: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("The runtime archive digest is not valid.")]
    InvalidDigest,
    #[error("The downloaded runtime does not match its digest (expected {expected}, got {actual}).")]
    Mismatch { expected: String, actual: String },
    #[error("The downloaded runtime has size {actual}, expected {expected}.")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("Could not read the runtime file: {0}")]
    Io(#[from] std::io::Error),
    #[error("The runtime blocklist is not valid: {0}")]
    Blocklist(String),
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// GitHub asset digest: `sha256:<64 hex>`.
pub fn parse_github_digest(text: &str) -> Result<ArchiveDigest, ReleaseError> {
    match text.strip_prefix("sha256:") {
        Some(hex) if is_hex(hex, 64) => Ok(ArchiveDigest { algorithm: Algorithm::Sha256, hex: hex.into() }),
        _ => Err(ReleaseError::InvalidDigest),
    }
}

pub fn parse_sha256_hex(text: &str) -> Result<ArchiveDigest, ReleaseError> {
    if is_hex(text, 64) { Ok(ArchiveDigest { algorithm: Algorithm::Sha256, hex: text.into() }) } else { Err(ReleaseError::InvalidDigest) }
}

/// npm `dist.integrity`: `sha512-<88 base64 chars>`. Returns the digest as hex.
pub fn parse_npm_integrity(text: &str) -> Result<ArchiveDigest, ReleaseError> {
    let encoded = text.strip_prefix("sha512-").ok_or(ReleaseError::InvalidDigest)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| ReleaseError::InvalidDigest)?;
    if bytes.len() != 64 || encoded.len() != 88 {
        return Err(ReleaseError::InvalidDigest);
    }
    Ok(ArchiveDigest { algorithm: Algorithm::Sha512, hex: hex(&bytes) })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Streams the file through the hash. Optionally checks the byte size first.
pub async fn verify_file(path: &Path, expected: &ArchiveDigest, size: Option<u64>) -> Result<(), ReleaseError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        total += read as u64;
        match expected.algorithm {
            Algorithm::Sha256 => sha256.update(&buffer[..read]),
            Algorithm::Sha512 => sha512.update(&buffer[..read]),
        }
    }
    if let Some(size) = size
        && size != total
    {
        return Err(ReleaseError::SizeMismatch { expected: size, actual: total });
    }
    let actual = match expected.algorithm {
        Algorithm::Sha256 => hex(&sha256.finalize()),
        Algorithm::Sha512 => hex(&sha512.finalize()),
    };
    if actual == expected.hex { Ok(()) } else { Err(ReleaseError::Mismatch { expected: expected.hex.clone(), actual }) }
}

#[derive(Debug, Deserialize)]
struct BlocklistFile {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    blocked: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct Blocklist {
    blocked: HashMap<String, Vec<String>>,
}

impl Blocklist {
    pub fn parse(json: &str) -> Result<Blocklist, ReleaseError> {
        let file: BlocklistFile = serde_json::from_str(json).map_err(|e| ReleaseError::Blocklist(e.to_string()))?;
        if file.schema_version != 1 {
            return Err(ReleaseError::Blocklist(format!("unknown schemaVersion {}", file.schema_version)));
        }
        Ok(Blocklist { blocked: file.blocked })
    }

    pub fn is_blocked(&self, provider: &str, version: &str) -> bool {
        self.blocked.get(provider).is_some_and(|versions| versions.iter().any(|v| v == version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn verifies_and_rejects() {
        let dir = std::env::temp_dir().join(format!("wp3-rel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bin");
        std::fs::write(&file, b"abc").unwrap();
        let good = parse_github_digest("sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap();
        verify_file(&file, &good, Some(3)).await.unwrap();
        assert!(matches!(verify_file(&file, &good, Some(4)).await, Err(ReleaseError::SizeMismatch { .. })));
        let bad = parse_sha256_hex(&"0".repeat(64)).unwrap();
        assert!(matches!(verify_file(&file, &bad, None).await, Err(ReleaseError::Mismatch { .. })));
        let sha512 = Sha512::digest(b"abc");
        let integrity = format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(sha512));
        verify_file(&file, &parse_npm_integrity(&integrity).unwrap(), None).await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn digest_forms_are_strict() {
        assert!(parse_github_digest("sha256:ABC").is_err());
        assert!(parse_github_digest("md5:00").is_err());
        assert!(parse_npm_integrity("sha512-AAAA").is_err());
    }

    #[test]
    fn blocklist_matches_repo_file() {
        let list = Blocklist::parse(include_str!("../../../provider-runtime-blocklist.json")).unwrap();
        assert!(list.is_blocked("opencode", "2.3.1"));
        assert!(list.is_blocked("mistral", "3.1.5"));
        assert!(!list.is_blocked("codex", "1.0.0"));
        assert!(Blocklist::parse("{\"schemaVersion\":2,\"blocked\":{}}").is_err());
    }
}
