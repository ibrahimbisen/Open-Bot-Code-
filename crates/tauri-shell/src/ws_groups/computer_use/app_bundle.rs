//! The application that the permission help shows and drags (`computer-use-permission-app.ts`, and the `bundleIcon`
//! of `application-services.ts`): the `.app` bundle around the running binary (macOS only), its name, and its icon as
//! a 32x32 PNG data URL.
//!
//! The icon: Electron reads `Contents/Resources/<name>.icns` with `nativeImage` (the app icon when that is empty) and
//! resizes it to 32x32. Here the PNG pictures of the `.icns` file (every icon since macOS 10.7 has them) are read
//! without AppKit: the smallest one of at least 32 pixels, shrunk to 32x32 by area average, written as a PNG.
use base64::Engine;
use std::path::{Path, PathBuf};

/// The size of the icon (`resize({ width: 32, height: 32 })`).
pub const ICON_SIZE: u32 = 32;

/// `applicationBundlePath(executablePath, platform)`: macOS only, the nearest parent folder named `*.app`.
pub fn bundle_path(executable: &Path, macos: bool) -> Option<PathBuf> {
    if !macos {
        return None;
    }
    let mut directory = executable.parent()?;
    while let Some(parent) = directory.parent() {
        if directory.to_string_lossy().ends_with(".app") {
            return Some(directory.to_path_buf());
        }
        directory = parent;
    }
    None
}

/// `applicationBundleName`: the folder name without `.app`.
pub fn bundle_name(bundle: &Path) -> String {
    let name = bundle.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    name.strip_suffix(".app").map(str::to_owned).unwrap_or(name)
}

/// `applicationIconName`: `<name>.icns` (any case) when there, else the first `.icns`.
pub fn icon_name(bundle: &Path, resources: &[String]) -> Option<String> {
    let icons: Vec<&String> = resources.iter().filter(|name| name.ends_with(".icns")).collect();
    let preferred = format!("{}.icns", bundle_name(bundle).to_lowercase());
    icons.iter().find(|name| name.to_lowercase() == preferred).or(icons.first()).map(|name| (*name).clone())
}

/// The names in `Contents/Resources` (`readdir(...).catch(() => [])`, in name order as Node's `readdir` on macOS).
pub fn resource_names(bundle: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(bundle.join("Contents").join("Resources")) else { return Vec::new() };
    let mut names: Vec<String> =
        entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// An RGBA picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The PNG pictures of an `.icns` file (`icns` header, then entries of a 4-byte type and a 4-byte big-endian length
/// that counts its 8-byte head).
pub fn icns_pngs(data: &[u8]) -> Vec<&[u8]> {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 8 || &data[..4] != b"icns" {
        return Vec::new();
    }
    let end = (u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize).min(data.len());
    let mut pictures = Vec::new();
    let mut at = 8;
    while at + 8 <= end {
        let length = u32::from_be_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        if length < 8 || at + length > end {
            break;
        }
        let body = &data[at + 8..at + length];
        if body.starts_with(PNG) {
            pictures.push(body);
        }
        at += length;
    }
    pictures
}

/// The icon of an `.icns` file at 32x32: the smallest PNG picture of at least 32 pixels (else the largest), shrunk.
pub fn icns_icon(data: &[u8], decode: &dyn Fn(&[u8]) -> Option<Rgba>) -> Option<Rgba> {
    let mut pictures: Vec<Rgba> = icns_pngs(data).into_iter().filter_map(decode).filter(|p| p.width > 0).collect();
    pictures.sort_by_key(|picture| picture.width);
    let index =
        pictures.iter().position(|picture| picture.width >= ICON_SIZE).unwrap_or(pictures.len().checked_sub(1)?);
    Some(shrink(&pictures[index], ICON_SIZE, ICON_SIZE))
}

/// Resizes by area average (each target pixel is the alpha-weighted mean of the source pixels it covers).
pub fn shrink(source: &Rgba, width: u32, height: u32) -> Rgba {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let (sx, sy) = (f64::from(source.width) / f64::from(width), f64::from(source.height) / f64::from(height));
    for y in 0..height {
        for x in 0..width {
            let (x0, x1) = (f64::from(x) * sx, f64::from(x + 1) * sx);
            let (y0, y1) = (f64::from(y) * sy, f64::from(y + 1) * sy);
            let mut sum = [0f64; 4];
            let mut area = 0f64;
            let mut row = y0.floor() as u32;
            while f64::from(row) < y1 && row < source.height {
                let cover_y = (y1.min(f64::from(row + 1)) - y0.max(f64::from(row))).max(0.0);
                let mut column = x0.floor() as u32;
                while f64::from(column) < x1 && column < source.width {
                    let cover = cover_y * (x1.min(f64::from(column + 1)) - x0.max(f64::from(column))).max(0.0);
                    let at = ((row * source.width + column) * 4) as usize;
                    let alpha = f64::from(source.pixels[at + 3]) / 255.0;
                    for channel in 0..3 {
                        sum[channel] += f64::from(source.pixels[at + channel]) * alpha * cover;
                    }
                    sum[3] += alpha * cover;
                    area += cover;
                    column += 1;
                }
                row += 1;
            }
            let at = ((y * width + x) * 4) as usize;
            if area > 0.0 && sum[3] > 0.0 {
                for channel in 0..3 {
                    pixels[at + channel] = (sum[channel] / sum[3]).round().clamp(0.0, 255.0) as u8;
                }
                pixels[at + 3] = (sum[3] / area * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Rgba { width, height, pixels }
}

/// `nativeImage.toDataURL()`: a PNG data URL.
pub fn data_url(picture: &Rgba) -> String {
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png(picture)))
}

/// An RGBA PNG with stored (uncompressed) deflate blocks: no compression crate, and 4 KB for a 32x32 icon.
pub fn png(picture: &Rgba) -> Vec<u8> {
    let stride = (picture.width * 4) as usize;
    let mut raw = Vec::with_capacity((stride + 1) * picture.height as usize);
    for row in picture.pixels.chunks(stride.max(1)).take(picture.height as usize) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xffff).peekable();
    if blocks.peek().is_none() {
        zlib.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        zlib.push(u8::from(blocks.peek().is_none()));
        let length = block.len() as u16;
        zlib.extend_from_slice(&length.to_le_bytes());
        zlib.extend_from_slice(&(!length).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&picture.width.to_be_bytes());
    header.extend_from_slice(&picture.height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, no interlace
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_path_walks_up_to_the_app_on_macos_only() {
        let exe = Path::new("/Applications/OpenBot Code.app/Contents/MacOS/OpenBot Code");
        assert_eq!(bundle_path(exe, true), Some(PathBuf::from("/Applications/OpenBot Code.app")));
        assert_eq!(bundle_path(exe, false), None);
        // A development binary has no bundle: the "no application" errors.
        assert_eq!(bundle_path(Path::new("/repo/target/debug/codebot-tauri-shell"), true), None);
        assert_eq!(bundle_path(Path::new("/x.app"), true), None, "the root's child is not walked past the root");
        let nested = Path::new("/A.app/Contents/Frameworks/B.app/Contents/MacOS/b");
        assert_eq!(bundle_path(nested, true), Some(PathBuf::from("/A.app/Contents/Frameworks/B.app")));
    }

    #[test]
    fn bundle_name_drops_the_app_suffix() {
        assert_eq!(bundle_name(Path::new("/Applications/OpenBot Code.app")), "OpenBot Code");
        assert_eq!(bundle_name(Path::new("/opt/Sunshine")), "Sunshine");
        assert_eq!(bundle_name(Path::new("/x/a.app.app")), "a.app");
    }

    #[test]
    fn icon_name_prefers_the_bundle_name() {
        let bundle = Path::new("/Applications/OpenBot Code.app");
        let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            icon_name(bundle, &names(&["a.icns", "OpenBot Code.ICNS", "openbot code.icns"])).as_deref(),
            Some("openbot code.icns")
        );
        assert_eq!(
            icon_name(bundle, &names(&["Info.plist", "electron.icns", "x.icns"])).as_deref(),
            Some("electron.icns")
        );
        assert_eq!(icon_name(bundle, &names(&["Info.plist"])), None);
        assert_eq!(icon_name(bundle, &[]), None);
    }

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Rgba {
        Rgba { width, height, pixels: rgba.repeat((width * height) as usize) }
    }

    fn decode(bytes: &[u8]) -> Option<Rgba> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().ok()?;
        let mut pixels = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut pixels).ok()?;
        (info.color_type == png::ColorType::Rgba).then(|| Rgba { width: info.width, height: info.height, pixels })
    }

    fn icns(entries: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let body: Vec<u8> = entries
            .iter()
            .flat_map(|(kind, data)| {
                let mut entry = kind.to_vec();
                entry.extend_from_slice(&((data.len() + 8) as u32).to_be_bytes());
                entry.extend_from_slice(data);
                entry
            })
            .collect();
        let mut file = b"icns".to_vec();
        file.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        file.extend(body);
        file
    }

    #[test]
    fn png_round_trips_through_a_real_decoder() {
        let mut picture = solid(5, 3, [10, 20, 30, 255]);
        picture.pixels[4..8].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(decode(&png(&picture)), Some(picture));
        let big = solid(200, 120, [200, 100, 50, 128]); // more than one stored block
        assert_eq!(decode(&png(&big)), Some(big));
        assert!(data_url(&solid(1, 1, [0, 0, 0, 0])).starts_with("data:image/png;base64,iVBORw0KGgo"));
    }

    #[test]
    fn shrink_averages_and_keeps_transparent_edges() {
        let mut half = solid(64, 64, [255, 0, 0, 255]);
        for row in 0..64 {
            for column in 32..64 {
                let at = (row * 64 + column) * 4;
                half.pixels[at..at + 4].copy_from_slice(&[0, 0, 255, 0]);
            }
        }
        let small = shrink(&half, 32, 32);
        assert_eq!(&small.pixels[..4], &[255, 0, 0, 255]);
        assert_eq!(&small.pixels[31 * 4..32 * 4], &[0, 0, 0, 0], "a fully clear pixel stays clear");
        let mixed = shrink(&solid(2, 1, [100, 100, 100, 255]), 1, 1);
        assert_eq!(mixed.pixels, vec![100, 100, 100, 255]);
        let up = shrink(&solid(16, 16, [9, 8, 7, 255]), 32, 32);
        assert_eq!(&up.pixels[..4], &[9, 8, 7, 255]);
    }

    #[test]
    fn icns_icon_takes_the_smallest_png_of_at_least_32() {
        let file = icns(&[
            (b"TOC ", vec![0; 8]),
            (b"icp4", png(&solid(16, 16, [1, 1, 1, 255]))),
            (b"ic07", png(&solid(128, 128, [3, 3, 3, 255]))),
            (b"icp6", png(&solid(64, 64, [2, 2, 2, 255]))),
            (b"is32", vec![7; 100]), // an old RGB picture: not PNG, skipped
        ]);
        assert_eq!(icns_pngs(&file).len(), 3);
        let icon = icns_icon(&file, &decode).unwrap();
        assert_eq!((icon.width, icon.height), (32, 32));
        assert_eq!(&icon.pixels[..4], &[2, 2, 2, 255]);
        let small_only = icns(&[(b"icp4", png(&solid(16, 16, [1, 1, 1, 255])))]);
        assert_eq!(&icns_icon(&small_only, &decode).unwrap().pixels[..4], &[1, 1, 1, 255]);
        assert_eq!(icns_icon(&icns(&[(b"is32", vec![7; 100])]), &decode), None, "no PNG: the app icon is used");
        assert_eq!(icns_icon(b"not an icns", &decode), None);
        let mut cut = file.clone();
        cut.truncate(30);
        assert!(icns_pngs(&cut).is_empty(), "a cut entry is not read past the end");
    }

    #[test]
    fn resource_names_are_sorted_and_missing_folders_give_none() {
        let dir = tempfile::tempdir().unwrap();
        let resources = dir.path().join("A.app/Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        for name in ["b.icns", "a.icns", "Info.plist"] {
            std::fs::write(resources.join(name), b"").unwrap();
        }
        assert_eq!(resource_names(&dir.path().join("A.app")), vec!["Info.plist", "a.icns", "b.icns"]);
        assert!(resource_names(&dir.path().join("B.app")).is_empty());
    }
}
