//! The export zip against fflate's `Zip` + `ZipPassThrough` output recorded from the TS (`tools/transfer-fixtures.ts`),
//! and `writeZipEffect`'s part file, rename and gone files.
use std::io;

use codebot_instance_transfer::zip::{ZipEntry, ZipStream, dos_time, write_zip};
use serde_json::Value;

fn bytes(base64: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in base64.bytes().filter(|byte| *byte != b'=') {
        let value = ALPHABET.iter().position(|known| *known == byte).expect("base64") as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

#[test]
fn export_zips_are_written_like_fflate() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/transfer-zips.json")).expect("fixture");
    assert_eq!(cases.len(), 9);
    for (index, case) in cases.iter().enumerate() {
        let time = case["time"].as_i64().expect("time");
        let mut zip = ZipStream::new(Vec::new(), Box::new(move || time));
        for entry in case["entries"].as_array().expect("entries") {
            let data = bytes(entry["data"].as_str().unwrap_or(""));
            zip.add(entry["name"].as_str().unwrap_or(""), &data, entry["executable"].as_bool()).expect("add");
        }
        let written = zip.finish().expect("finish");
        assert!(written == bytes(case["zip"].as_str().unwrap_or("")), "zip {index}");
    }
}

#[test]
fn dates_outside_the_zip_range_fail() {
    assert_eq!(dos_time(315_532_800_000 - 1), None);
    assert!(dos_time(315_532_800_000).is_some());
    assert_eq!(dos_time(4_102_444_800_000), None);
    let mut zip = ZipStream::new(Vec::new(), Box::new(|| 0));
    assert!(zip.add("a", b"a", None).is_err());
}

#[test]
fn the_zip_is_written_through_a_part_file() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("codebot-transfer.zip");
    let entries = vec![
        ZipEntry { name: "a.txt".to_owned(), read: Box::new(|| Ok(b"a".to_vec())), executable: None },
        ZipEntry {
            name: "gone.txt".to_owned(),
            read: Box::new(|| Err(io::Error::from(io::ErrorKind::NotFound))),
            executable: Some(false),
        },
    ];
    let gone = write_zip(&path, entries, Box::new(|| 1_772_359_679_500)).expect("written");
    assert_eq!(gone, 1);
    let mut expected = ZipStream::new(Vec::new(), Box::new(|| 1_772_359_679_500));
    expected.add("a.txt", b"a", None).expect("add");
    assert_eq!(std::fs::read(&path).expect("zip"), expected.finish().expect("finish"));
    assert!(!folder.path().join("codebot-transfer.zip.part").exists());

    let failed = folder.path().join("failed.zip");
    let entries = vec![ZipEntry {
        name: "bad.txt".to_owned(),
        read: Box::new(|| Err(io::Error::from(io::ErrorKind::PermissionDenied))),
        executable: None,
    }];
    assert!(write_zip(&failed, entries, Box::new(|| 1_772_359_679_500)).is_err());
    assert!(!failed.exists());
    assert!(!folder.path().join("failed.zip.part").exists());
}
