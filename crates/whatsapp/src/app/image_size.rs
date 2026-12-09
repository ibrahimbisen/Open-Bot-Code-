//! Port of `src/backend/image-size.ts`: the width and height of a PNG, WebP or JPEG file from its first 256 KiB.
use std::io::Read;
use std::path::Path;

const HEADER_BYTES: usize = 256 * 1024;

/// `imageSize`: reads the start of the file (blocking; call it off the async workers).
pub fn image_size(path: &Path) -> std::io::Result<Option<(u32, u32)>> {
    let file = std::fs::File::open(path)?;
    let mut buffer = Vec::with_capacity(HEADER_BYTES);
    file.take(HEADER_BYTES as u64).read_to_end(&mut buffer)?;
    Ok(image_size_of_bytes(&buffer))
}

/// `imageSizeOfBytes`.
pub fn image_size_of_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    let data = &bytes[..bytes.len().min(HEADER_BYTES)];
    header_size(data).filter(|(width, height)| *width > 0 && *height > 0)
}

fn u16_be(data: &[u8], at: usize) -> u32 {
    u32::from(u16::from_be_bytes([data[at], data[at + 1]]))
}

fn u16_le(data: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([data[at], data[at + 1]]))
}

fn u24_le(data: &[u8], at: usize) -> u32 {
    u32::from(data[at]) | (u32::from(data[at + 1]) << 8) | (u32::from(data[at + 2]) << 16)
}

fn header_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() >= 24 && data[..4] == [0x89, 0x50, 0x4e, 0x47] && &data[12..16] == b"IHDR" {
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return Some((width, height));
    }
    if data.len() >= 30 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return webp_size(data);
    }
    if data.len() >= 4 && data[0] == 0xff && data[1] == 0xd8 {
        return jpeg_size(data);
    }
    None
}

fn webp_size(data: &[u8]) -> Option<(u32, u32)> {
    match &data[12..16] {
        b"VP8 " => Some((u16_le(data, 26) & 0x3fff, u16_le(data, 28) & 0x3fff)),
        b"VP8L" => {
            let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((u24_le(data, 24) + 1, u24_le(data, 27) + 1)),
        _ => None,
    }
}

fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut offset = 2usize;
    while offset + 9 <= data.len() {
        if data[offset] != 0xff {
            return None;
        }
        let marker = data[offset + 1];
        if marker == 0xff {
            offset += 1;
        } else if marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
            offset += 2;
        } else if (0xc0..=0xcf).contains(&marker) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc {
            return Some((u16_be(data, offset + 7), u16_be(data, offset + 5)));
        } else {
            offset += 2 + u16_be(data, offset + 2) as usize;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_webp_and_jpeg_headers() {
        let mut png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        png.extend(b"IHDR");
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(image_size_of_bytes(&png), Some((640, 480)));

        let mut vp8x = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        vp8x.resize(30, 0);
        vp8x[24..27].copy_from_slice(&[0x7f, 0x02, 0x00]); // 639 + 1
        vp8x[27..30].copy_from_slice(&[0xdf, 0x01, 0x00]); // 479 + 1
        assert_eq!(image_size_of_bytes(&vp8x), Some((640, 480)));

        let mut vp8l = b"RIFF\0\0\0\0WEBPVP8L".to_vec();
        vp8l.resize(30, 0);
        let bits: u32 = 639 | (479 << 14);
        vp8l[21..25].copy_from_slice(&bits.to_le_bytes());
        assert_eq!(image_size_of_bytes(&vp8l), Some((640, 480)));

        // SOI, an APP0 segment of 16 bytes, then SOF0 with height 480 and width 640.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
        jpeg.extend([0u8; 14]);
        jpeg.extend([0xff, 0xc0, 0x00, 0x11, 0x08, 0x01, 0xe0, 0x02, 0x80, 0x03]);
        assert_eq!(image_size_of_bytes(&jpeg), Some((640, 480)));

        // A DHT segment (0xc4) is skipped, not read as a frame.
        let mut dht = vec![0xff, 0xd8, 0xff, 0xc4, 0x00, 0x04, 0x00, 0x00];
        dht.extend([0xff, 0xc2, 0x00, 0x11, 0x08, 0x00, 0x10, 0x00, 0x20, 0x03]);
        assert_eq!(image_size_of_bytes(&dht), Some((32, 16)));

        assert_eq!(image_size_of_bytes(b"GIF89a"), None);
        let mut zero = png.clone();
        zero[16..20].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(image_size_of_bytes(&zero), None, "a zero width is no size");
    }
}
