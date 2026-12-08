//! Port of src/main/explorer/explorer-file-kinds.ts.
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Svg,
    Pdf,
    Audio,
    Video,
}

impl PreviewKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewKind::Image => "image",
            PreviewKind::Svg => "svg",
            PreviewKind::Pdf => "pdf",
            PreviewKind::Audio => "audio",
            PreviewKind::Video => "video",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PreviewType {
    pub kind: PreviewKind,
    pub mime: &'static str,
}

fn extension(name: &str) -> String {
    // Node `extname`: last dot, but not a leading dot, empty for a trailing dot.
    let base = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match base.rfind('.') {
        Some(0) | None => String::new(),
        Some(i) if i == base.len() - 1 => String::new(),
        Some(i) => base[i..].to_lowercase(),
    }
}

pub fn preview_type_for_name(name: &str) -> Option<PreviewType> {
    use PreviewKind::*;
    let (kind, mime) = match extension(name).as_str() {
        ".png" => (Image, "image/png"),
        ".apng" => (Image, "image/apng"),
        ".jpg" | ".jpeg" | ".jfif" => (Image, "image/jpeg"),
        ".gif" => (Image, "image/gif"),
        ".webp" => (Image, "image/webp"),
        ".avif" => (Image, "image/avif"),
        ".bmp" => (Image, "image/bmp"),
        ".ico" => (Image, "image/x-icon"),
        ".svg" => (Svg, "image/svg+xml"),
        ".pdf" => (Pdf, "application/pdf"),
        ".mp3" => (Audio, "audio/mpeg"),
        ".m4a" => (Audio, "audio/mp4"),
        ".wav" => (Audio, "audio/wav"),
        ".aac" => (Audio, "audio/aac"),
        ".ogg" | ".oga" | ".opus" => (Audio, "audio/ogg"),
        ".flac" => (Audio, "audio/flac"),
        ".mp4" | ".m4v" => (Video, "video/mp4"),
        ".mov" => (Video, "video/quicktime"),
        ".webm" => (Video, "video/webm"),
        _ => return None,
    };
    Some(PreviewType { kind, mime })
}

pub fn text_mime_type_for_name(name: &str) -> &'static str {
    match extension(name).as_str() {
        ".md" | ".markdown" => "text/markdown",
        ".json" => "application/json",
        ".csv" => "text/csv",
        ".tsv" => "text/tab-separated-values",
        ".html" | ".htm" => "text/html",
        ".css" => "text/css",
        ".xml" => "application/xml",
        _ => "text/plain",
    }
}
