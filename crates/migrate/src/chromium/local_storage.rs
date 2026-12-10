//! Chromium's localStorage database (`<profile>/Local Storage/leveldb`, `components/services/storage/dom_storage/
//! local_storage_impl.cc`). Keys: `VERSION`, `META:<origin>`, `METAACCESS:<origin>`, and the items
//! `_<origin>\0<key>`. Each item key and value starts with a format byte: 0 = UTF-16 little endian, 1 = Latin-1
//! (`blink::CachedStorageArea`, `kLocalStorageDetectFormat`).
use std::collections::BTreeMap;
use std::path::Path;

use crate::js_string::JsString;
use crate::leveldb;

const FORMAT_UTF16: u8 = 0;
const FORMAT_LATIN1: u8 = 1;

#[derive(Debug, Default)]
pub struct LocalStorage {
    /// Items by origin (`codebot-app://app`, `https://example.test`, ...), keys in code unit order.
    pub origins: BTreeMap<String, BTreeMap<JsString, JsString>>,
    /// The `VERSION` value ("1" for every Chromium since 2017).
    pub version: Option<String>,
    pub used_manifest: bool,
    pub records_seen: u64,
    pub problems: Vec<String>,
}

impl LocalStorage {
    pub fn origin(&self, origin: &str) -> Option<&BTreeMap<JsString, JsString>> {
        self.origins.get(origin)
    }
}

/// Decodes a stored localStorage string (format byte, then the text).
pub fn decode_string(bytes: &[u8]) -> Result<JsString, String> {
    let (&format, rest) = bytes.split_first().ok_or("empty stored string")?;
    match format {
        FORMAT_UTF16 => {
            if rest.len() % 2 != 0 {
                return Err("UTF-16 text with an odd byte count".to_owned());
            }
            Ok(JsString(rest.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect()))
        }
        FORMAT_LATIN1 => Ok(JsString::from_latin1(rest)),
        other => Err(format!("unknown string format {other}")),
    }
}

/// Encodes a string the way Chromium stores it (Latin-1 when every code unit fits, else UTF-16).
pub fn encode_string(text: &JsString) -> Vec<u8> {
    if text.0.iter().all(|&u| u <= 0xff) {
        let mut out = Vec::with_capacity(text.len() + 1);
        out.push(FORMAT_LATIN1);
        out.extend(text.0.iter().map(|&u| u as u8));
        out
    } else {
        let mut out = Vec::with_capacity(text.len() * 2 + 1);
        out.push(FORMAT_UTF16);
        out.extend(text.utf16le_bytes());
        out
    }
}

/// Reads a `Local Storage/leveldb` folder. A missing folder gives an empty result (the app never wrote any).
pub fn read(dir: &Path) -> std::io::Result<LocalStorage> {
    if !dir.is_dir() {
        return Ok(LocalStorage { used_manifest: true, ..LocalStorage::default() });
    }
    let snapshot = leveldb::read_db(dir)?;
    let mut out = LocalStorage {
        used_manifest: snapshot.used_manifest,
        records_seen: snapshot.records_seen,
        problems: snapshot.problems,
        ..LocalStorage::default()
    };
    for (key, value) in snapshot.entries {
        if key == b"VERSION" {
            out.version = Some(String::from_utf8_lossy(&value).into_owned());
            continue;
        }
        if key.starts_with(b"META:") || key.starts_with(b"METAACCESS:") {
            continue;
        }
        let Some(rest) = key.strip_prefix(b"_") else {
            out.problems.push(format!("unknown key {:?}", String::from_utf8_lossy(&key)));
            continue;
        };
        let Some(split) = rest.iter().position(|&b| b == 0) else {
            out.problems.push(format!("item key without origin end: {:?}", String::from_utf8_lossy(rest)));
            continue;
        };
        let origin = String::from_utf8_lossy(&rest[..split]).into_owned();
        let item = match (decode_string(&rest[split + 1..]), decode_string(&value)) {
            (Ok(k), Ok(v)) => (k, v),
            (Err(e), _) | (_, Err(e)) => {
                out.problems.push(format!("{origin}: item skipped: {e}"));
                continue;
            }
        };
        out.origins.entry(origin).or_default().insert(item.0, item.1);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leveldb::log::tests::{LogWriter, batch};

    fn item_key(origin: &str, key: &JsString) -> Vec<u8> {
        let mut out = b"_".to_vec();
        out.extend_from_slice(origin.as_bytes());
        out.push(0);
        out.extend(encode_string(key));
        out
    }

    #[test]
    fn strings_round_trip_in_both_formats() {
        for text in ["", "plain", "café ÿ", "ключ 😀", "a\u{0}b"] {
            let js = JsString::from_str_units(text);
            let encoded = encode_string(&js);
            assert_eq!(decode_string(&encoded).unwrap(), js);
        }
        assert_eq!(encode_string(&JsString::from_str_units("é"))[0], FORMAT_LATIN1);
        assert_eq!(encode_string(&JsString::from_str_units("✓"))[0], FORMAT_UTF16);
        let lone = JsString(vec![0x61, 0xd800]);
        assert_eq!(decode_string(&encode_string(&lone)).unwrap(), lone);
        assert!(decode_string(&[]).is_err());
        assert!(decode_string(&[0, 1]).is_err());
        assert!(decode_string(&[7, 1]).is_err());
    }

    #[test]
    fn reads_items_by_origin_and_skips_meta_keys() {
        let dir = tempfile::tempdir().unwrap();
        let a = JsString::from_str_units("codebot:drafts");
        let b = JsString::from_str_units("ключ");
        let ops_owned = [
            (b"VERSION".to_vec(), Some(b"1".to_vec())),
            (b"META:codebot-app://app".to_vec(), Some(vec![8, 1])),
            (item_key("codebot-app://app", &a), Some(encode_string(&JsString::from_str_units("draft ✓")))),
            (item_key("https://example.test", &b), Some(encode_string(&JsString::from_str_units("v")))),
            (b"_broken".to_vec(), Some(vec![1])),
        ];
        let ops: Vec<(&[u8], Option<&[u8]>)> = ops_owned.iter().map(|(k, v)| (k.as_slice(), v.as_deref())).collect();
        let mut writer = LogWriter::new();
        writer.add(&batch(1, &ops));
        std::fs::write(dir.path().join("000003.log"), writer.data).unwrap();
        let read = read(dir.path()).unwrap();
        assert_eq!(read.version.as_deref(), Some("1"));
        assert_eq!(read.origins.len(), 2);
        assert_eq!(read.origin("codebot-app://app").unwrap().get(&a), Some(&JsString::from_str_units("draft ✓")));
        assert!(read.problems.iter().any(|p| p.contains("without origin end")));
    }

    #[test]
    fn a_missing_folder_is_empty() {
        let read = read(Path::new("/definitely/not/here")).unwrap();
        assert!(read.origins.is_empty());
    }
}
