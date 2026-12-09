//! Port of `compactScreenshot` in `src/main/agent-image-fit.ts` (used by the action tap): a PNG screenshot becomes a JPEG
//! at quality 85, same size in pixels (no resize), and only when the JPEG is non-empty and smaller than the PNG.
//! TS used Electron `nativeImage` (`createFromBuffer`, `toJPEG(85)`); here the `image` crate does PNG decode and `jpeg-encoder`
//! does the JPEG encode: quality 85, 4:2:0 chroma (2x2 luma sampling, as Chromium's libjpeg-turbo / Skia), baseline, standard Huffman tables.
//! JPEG bytes are NOT equal to libjpeg's (different encoder); the rules and the structure (size in pixels, decodes, size within about 10%) are.
//! The 262,144 base64 character threshold lives in the tap (`tap.rs`), as in TS.

use crate::tap::Compactor;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::io::Cursor;

pub const SCREENSHOT_JPEG_QUALITY: u8 = 85;
pub const MAX_PIXELS: u64 = 120_000_000;
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

pub struct ImageCompactor;

impl Compactor for ImageCompactor {
    fn compact(&self, png: &[u8]) -> Option<Vec<u8>> {
        compact_screenshot(png)
    }
}

fn be32(bytes: &[u8], at: usize) -> u64 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as u64
}

/// `None` = leave the PNG as it is (not a PNG, too many pixels, cannot decode, empty or bigger JPEG).
pub fn compact_screenshot(png: &[u8]) -> Option<Vec<u8>> {
    if png.len() < 24 || png[..8] != PNG_SIGNATURE {
        return None;
    }
    if be32(png, 16) * be32(png, 20) > MAX_PIXELS {
        return None;
    }
    let jpeg = encode_jpeg(png)?;
    (!jpeg.is_empty() && jpeg.len() < png.len()).then_some(jpeg)
}

fn encode_jpeg(png: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(png));
    reader.set_format(image::ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > 65_535 || height > 65_535 {
        return None; // JPEG cannot hold it
    }
    let image = DynamicImage::from_decoder(decoder).ok()?;
    // JPEG has no alpha. Electron (Skia) premultiplies, so transparent pixels turn black; the recorded `alpha-rgba` and
    // `gray-alpha` cases show it. Fully opaque screenshots are unaffected.
    let mut rgba = image.to_rgba8();
    for pixel in rgba.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        if alpha != 255 {
            for channel in &mut pixel.0[..3] {
                *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    let rgb = DynamicImage::ImageRgba8(rgba).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, SCREENSHOT_JPEG_QUALITY);
    encoder.set_sampling_factor(SamplingFactor::F_2_2); // 4:2:0, explicit (the crate default switches to 4:4:4 from quality 90)
    encoder.encode(rgb.as_raw(), u16::try_from(width).ok()?, u16::try_from(height).ok()?, ColorType::Rgb).ok()?;
    Some(out)
}
