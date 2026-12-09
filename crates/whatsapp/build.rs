//! Compiles `proto/WAProto.proto` (from Baileys, MIT) with protox (pure Rust, no `protoc` needed) and prost.
//!
//! The file says `proto3`, but 23 of its enums do not start with 0, which proto3 compilers refuse
//! (protobufjs, which Baileys uses, does not check). Each such enum gets a `<NAME>_CODEBOT_UNSET = 0` value
//! first. That changes no wire format: enums are varints and the new value is never sent.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=proto/WAProto.proto");
    let source = std::fs::read_to_string("proto/WAProto.proto").expect("proto/WAProto.proto");
    let patched = zero_first_enums(&source);
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let dir = out.join("proto-src");
    std::fs::create_dir_all(&dir).expect("proto-src");
    std::fs::write(dir.join("WAProto.proto"), patched).expect("write patched proto");
    let fds = protox::compile(["WAProto.proto"], [&dir]).expect("WAProto.proto compiles");
    prost_build::Config::new()
        .compile_fds(fds)
        .expect("prost generates the WAProto types");
}

fn zero_first_enums(source: &str) -> String {
    let mut out = String::with_capacity(source.len() + 4096);
    let mut rest = source;
    while let Some(at) = find_enum(rest) {
        let (before, from_enum) = rest.split_at(at);
        out.push_str(before);
        let open = from_enum.find('{').expect("enum body");
        let close = from_enum.find('}').expect("enum end");
        let name = from_enum["enum".len()..open].trim();
        let body = &from_enum[open + 1..close];
        out.push_str(&from_enum[..=open]);
        let first_value = body
            .split(';')
            .map(str::trim)
            .find(|entry| entry.contains('='))
            .and_then(|entry| entry.split('=').nth(1))
            .map(|value| value.trim().to_string());
        if first_value.as_deref() != Some("0") {
            let upper = name.to_ascii_uppercase();
            out.push_str(&format!("\n    {upper}_CODEBOT_UNSET = 0;"));
        }
        out.push_str(body);
        out.push('}');
        rest = &from_enum[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The byte offset of the next `enum Name {` declaration (at a word start).
fn find_enum(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(found) = text[start..].find("enum ") {
        let at = start + found;
        let word_start = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
        if word_start {
            let after = &text[at + 5..];
            let name_end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            if name_end > 0 && after[name_end..].trim_start().starts_with('{') {
                return Some(at);
            }
        }
        start = at + 5;
    }
    None
}
