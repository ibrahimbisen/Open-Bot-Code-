//! `ImageCompactor` against what the real TS `compactScreenshot` (Electron `nativeImage`, JPEG quality 85) did on the same PNGs
//! (tests/golden/record-compact.mjs, recorded in Electron 45; the PNGs are synthetic, see tests/fixtures/png).
//! JPEG bytes are NOT equal (libjpeg vs the `jpeg-encoder` crate): compared are null / not null, width and height, that the JPEG
//! decodes, the mean colour (alpha handling), and the size ratio (0.7 to 1.4; measured 0.89 to 1.16, both 4:2:0 at quality 85, the TS side may use other Huffman tables). The rest of the tap answer is compared byte for byte.

use codebot_remote::compact::compact_screenshot;
use codebot_remote::tap::{Compactor, Connection, TapShared};
use serde_json::Value;
use std::sync::Arc;

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/golden-compact.json")).unwrap()
}

fn fixture(file: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/png/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn decode(jpeg: &[u8]) -> image::RgbImage {
    image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).expect("the JPEG decodes").to_rgb8()
}

fn mean(image: &image::RgbImage) -> [f64; 3] {
    let mut sum = [0f64; 3];
    for p in image.pixels() {
        for c in 0..3 {
            sum[c] += f64::from(p[c]);
        }
    }
    let n = f64::from(image.width() * image.height());
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

#[test]
fn same_decisions_and_structure_as_the_recorded_electron_results() {
    let golden = golden();
    let files = golden["files"].as_object().unwrap();
    assert!(files.len() >= 12);
    let (mut some, mut none) = (0, 0);
    for (name, file) in files {
        let want = &golden["cases"][name];
        let png = fixture(file.as_str().unwrap());
        assert_eq!(png.len() as u64, want["pngBytes"].as_u64().unwrap(), "{name}: fixture size");
        let got = compact_screenshot(&png);
        if want["jpeg"].is_null() {
            assert!(got.is_none(), "{name}: TS leaves the PNG, Rust must too");
            none += 1;
            continue;
        }
        let jpeg = got.unwrap_or_else(|| panic!("{name}: TS made a JPEG, Rust returned none"));
        some += 1;
        let want = &want["jpeg"];
        assert_eq!(&jpeg[..2], &[0xff, 0xd8], "{name}: JPEG start marker");
        assert!(jpeg.len() < png.len(), "{name}: smaller than the PNG");
        let decoded = decode(&jpeg);
        assert_eq!(u64::from(decoded.width()), want["sof"]["width"].as_u64().unwrap(), "{name}: width");
        assert_eq!(u64::from(decoded.height()), want["sof"]["height"].as_u64().unwrap(), "{name}: height");
        let (got_mean, want_mean) = (mean(&decoded), want["mean"].as_array().unwrap());
        for c in 0..3 {
            let diff = (got_mean[c] - want_mean[c].as_f64().unwrap()).abs();
            assert!(diff < 3.0, "{name}: channel {c} mean {} vs TS {} (alpha / colour handling)", got_mean[c], want_mean[c]);
        }
        let ratio = jpeg.len() as f64 / want["bytes"].as_u64().unwrap() as f64;
        assert!((0.7..=1.4).contains(&ratio), "{name}: size {} vs TS {} (ratio {ratio:.2})", jpeg.len(), want["bytes"]);
    }
    assert!(some >= 6 && none >= 6, "recorded set shrank: {some} jpeg / {none} none");
}

#[test]
fn rejects_what_ts_rejects_without_decoding() {
    assert!(compact_screenshot(&[]).is_none());
    assert!(compact_screenshot(&[0x89, 0x50]).is_none());
    // 20000 x 20000 header (400 million pixels) is over the 120 million limit
    assert!(compact_screenshot(&fixture("too-many-pixels-header.png")).is_none());
}

fn answer_line(png: &[u8]) -> String {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    serde_json::to_string(&serde_json::json!({"ok": true, "result": {"content": [{"type": "image", "mimeType": "image/png", "data": data}, {"type": "text", "text": "shot"}], "structuredContent": {"w": 1}}})).unwrap() + "\n"
}

/// Feeds a request and an answer through the tap with the real compactor; returns the line for the client.
fn through_tap(png: &[u8]) -> String {
    let shared = TapShared::new(false, Some(Arc::new(codebot_remote::compact::ImageCompactor) as Arc<dyn Compactor>), Arc::new(|| 1000.0));
    let mut connection = Connection::new(shared);
    connection.client_chunk(b"{\"method\":\"call\",\"name\":\"screenshot\",\"args\":{\"pid\":1}}\n");
    String::from_utf8(connection.daemon_chunk(answer_line(png).as_bytes())).unwrap()
}

#[test]
fn tap_answer_matches_the_ts_tap_with_the_real_compactor() {
    use base64::Engine;
    let golden = golden();
    let noise = fixture("noise-rgb-300x250.png");
    let mut corrupt = fixture("corrupt-data.png");
    corrupt.extend(std::iter::repeat_n(0u8, 200_000));
    for (name, png) in [("noise-rgb-300x250", noise), ("corrupt-data-padded", corrupt)] {
        let want = &golden["tap"][name];
        assert_eq!(png_base64_len(&png), want["answerBase64Chars"].as_u64().unwrap() as usize, "{name}: input size");
        let line = through_tap(&png);
        let mut parsed: Value = serde_json::from_str(line.trim_end()).unwrap();
        let item = &mut parsed["result"]["content"][0];
        match want["jpeg"].as_object() {
            Some(jpeg) => {
                assert_eq!(item["mimeType"], "image/jpeg", "{name}");
                let bytes = base64::engine::general_purpose::STANDARD.decode(item["data"].as_str().unwrap()).unwrap();
                let decoded = decode(&bytes);
                assert_eq!(u64::from(decoded.width()), jpeg["decodedSize"]["width"].as_u64().unwrap());
                assert_eq!(u64::from(decoded.height()), jpeg["decodedSize"]["height"].as_u64().unwrap());
                let ratio = bytes.len() as f64 / jpeg["bytes"].as_u64().unwrap() as f64;
                assert!((0.7..=1.4).contains(&ratio), "{name}: ratio {ratio}");
                item["data"] = Value::String("<jpeg>".into());
            }
            None => {
                assert_eq!(item["mimeType"], "image/png", "{name}: stays PNG");
                assert_eq!(item["data"].as_str().unwrap(), base64::engine::general_purpose::STANDARD.encode(&png), "{name}: same PNG data");
                item["data"] = Value::String("<png>".into());
            }
        }
        // everything else in the answer, as the exact bytes TS wrote
        assert_eq!(serde_json::to_string(&parsed).unwrap() + "\n", want["line"].as_str().unwrap(), "{name}: answer line");
    }
}

fn png_base64_len(png: &[u8]) -> usize {
    png.len().div_ceil(3) * 4
}

#[test]
fn supervisor_options_use_the_image_compactor_by_default() {
    let options = codebot_remote::supervisor::Options::new(None, codebot_remote::cua::Endpoint::UnixSocket { directory: "/tmp/x".into() }, "darwin", true, "com.example.host");
    let compactor = options.compactor.expect("a compactor by default in Rust mode");
    assert!(compactor.compact(b"not a png").is_none());
    assert!(compactor.compact(&fixture("noise-rgb-300x250.png")).is_some());
}
