//! The preview capture and JPEG of a live page on macOS: WebKit's snapshot drawn into an RGBA bitmap of the
//! preview size (CoreGraphics), and AppKit's JPEG (`NSBitmapImageRep`), as Electron's `capturePage` and
//! `NativeImage.toJPEG`.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use block2::RcBlock;
use codebot_core::channels::live_pages::api::drawing::Picture;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, sel};
use objc2_app_kit::NSWindow;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use tokio::sync::oneshot;

/// The drawn size of a preview (`LIVE_PAGE_PREVIEW_WIDTH` x `_HEIGHT`).
const WIDTH: usize = 1024;
const HEIGHT: usize = 640;
/// `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`: bytes R, G, B, A.
const RGBA_INFO: u32 = 1 | (4 << 12);
/// `NSBitmapImageFileTypeJPEG`.
const JPEG_FILE_TYPE: usize = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct CgRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
    ) -> *mut c_void;
    fn CGBitmapContextCreateImage(context: *mut c_void) -> *mut c_void;
    fn CGContextDrawImage(context: *mut c_void, rect: CgRect, image: *mut c_void);
    fn CGContextRelease(context: *mut c_void);
    fn CGImageRelease(image: *mut c_void);
}

/// A CoreGraphics bitmap context over `pixels` (RGBA, `width * 4` bytes a row); null if CoreGraphics refuses.
///
/// # Safety
/// `pixels` must hold `width * height * 4` bytes and outlive the context.
unsafe fn rgba_context(pixels: &mut [u8], width: usize, height: usize) -> *mut c_void {
    // SAFETY: the caller's buffer; the color space is released after the context retains it.
    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let context =
            CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width * 4, space, RGBA_INFO);
        CGColorSpaceRelease(space);
        context
    }
}

/// The CGImage of an NSImage (owned by the image).
fn cg_image(image: &AnyObject) -> *mut c_void {
    // SAFETY: `- (CGImageRef)CGImageForProposedRect:context:hints:`; NULL and nil ask for the whole image.
    unsafe {
        msg_send![image, CGImageForProposedRect: std::ptr::null_mut::<c_void>(), context: None::<&AnyObject>, hints: None::<&AnyObject>]
    }
}

/// The image drawn into a 1024x640 RGBA bitmap.
fn picture(image: &AnyObject) -> Result<Option<Picture>, String> {
    let cg = cg_image(image);
    if cg.is_null() {
        return Ok(None);
    }
    let mut rgba = vec![0_u8; WIDTH * HEIGHT * 4];
    // SAFETY: the buffer has the context's size and lives past the context, which is released here.
    unsafe {
        let context = rgba_context(&mut rgba, WIDTH, HEIGHT);
        if context.is_null() {
            return Err("The preview bitmap could not be made.".into());
        }
        #[allow(clippy::cast_precision_loss)]
        let rect = CgRect { x: 0.0, y: 0.0, width: WIDTH as f64, height: HEIGHT as f64 };
        CGContextDrawImage(context, rect, cg);
        CGContextRelease(context);
    }
    Ok(Some(Picture { width: WIDTH as u32, height: HEIGHT as u32, rgba }))
}

fn describe(error: *mut AnyObject) -> String {
    // SAFETY: an NSError or nil from WebKit; `localizedDescription` is an NSString.
    let text: Option<Retained<NSString>> = match unsafe { error.as_ref() } {
        Some(error) => unsafe { msg_send![error, localizedDescription] },
        None => None,
    };
    text.map_or_else(|| "The preview capture failed.".to_owned(), |text| format!("The preview capture failed: {text}"))
}

/// Orders the hidden preview window in, invisible and click-through (a WKWebView in a window that was never shown
/// draws nothing), and takes a snapshot after the next screen update. Runs on the main thread (`with_webview`);
/// WebKit calls the completion handler on the main thread too.
pub(super) fn capture(
    ns_window: *mut c_void,
    web_view: *mut c_void,
    done: oneshot::Sender<Result<Option<Picture>, String>>,
) {
    let done = Mutex::new(Some(done));
    let finish = move |result: Result<Option<Picture>, String>| {
        if let Some(done) = done.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = done.send(result);
        }
    };
    // SAFETY: `with_webview` runs this on the main thread with the live NSWindow of the web view.
    if let Some(window) = unsafe { ns_window.cast::<NSWindow>().as_ref() } {
        window.setAlphaValue(0.0);
        window.setIgnoresMouseEvents(true);
        window.orderBack(None);
    }
    // SAFETY: as above, the live WKWebView.
    let Some(view) = (unsafe { web_view.cast::<AnyObject>().as_ref() }) else {
        return finish(Err("The preview view is gone.".into()));
    };
    if view.class().responds_to(sel!(_setWindowOcclusionDetectionEnabled:)) {
        // SAFETY: WebKit's `- (void)_setWindowOcclusionDetectionEnabled:(BOOL)enabled` (`WKWebViewPrivate.h`).
        unsafe {
            let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: false];
        }
    }
    let Some(class) = AnyClass::get(c"WKSnapshotConfiguration") else {
        return finish(Err("WebKit has no WKSnapshotConfiguration.".into()));
    };
    // SAFETY: `+new` of an NSObject subclass, and its BOOL property `afterScreenUpdates` (macOS 10.15 and later).
    let configuration: Retained<AnyObject> = unsafe { msg_send![class, new] };
    unsafe {
        let _: () = msg_send![&*configuration, setAfterScreenUpdates: true];
    }
    let handler = RcBlock::new(move |image: *mut AnyObject, error: *mut AnyObject| {
        // SAFETY: WebKit gives an NSImage, or nil and an NSError.
        let result = match unsafe { image.as_ref() } {
            Some(image) => picture(image),
            None => Err(describe(error)),
        };
        finish(result);
    });
    // SAFETY: `- (void)takeSnapshotWithConfiguration:completionHandler:`; WebKit copies the block.
    unsafe {
        let _: () = msg_send![view, takeSnapshotWithConfiguration: &*configuration, completionHandler: &*handler];
    }
}

/// `NativeImage.toJPEG(quality)` of an RGBA picture.
pub(super) fn jpeg(picture: &Picture, quality: u8) -> Option<Vec<u8>> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    if width == 0 || height == 0 || picture.rgba.len() != width * height * 4 {
        return None;
    }
    let mut pixels = picture.rgba.clone();
    // SAFETY: the buffer has the context's size; the context and the image are released here, the
    // NSBitmapImageRep retains its own copy of the image.
    let rep: Option<Retained<AnyObject>> = unsafe {
        let context = rgba_context(&mut pixels, width, height);
        if context.is_null() {
            return None;
        }
        let image = CGBitmapContextCreateImage(context);
        CGContextRelease(context);
        if image.is_null() {
            return None;
        }
        let class = AnyClass::get(c"NSBitmapImageRep")?;
        let allocated: Allocated<AnyObject> = msg_send![class, alloc];
        let rep: Option<Retained<AnyObject>> = msg_send![allocated, initWithCGImage: image];
        CGImageRelease(image);
        rep
    };
    let rep = rep?;
    let key = NSString::from_str("NSImageCompressionFactor");
    let factor = NSNumber::new_f64(f64::from(quality.min(100)) / 100.0);
    let factor: &AnyObject = &factor;
    let properties = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[factor]);
    // SAFETY: `- (NSData *)representationUsingType:(NSBitmapImageFileType)type properties:(NSDictionary *)props`;
    // NSData `length` and `getBytes:length:` into a buffer of that length.
    unsafe {
        let data: Option<Retained<AnyObject>> =
            msg_send![&*rep, representationUsingType: JPEG_FILE_TYPE, properties: &*properties];
        let data = data?;
        let length: usize = msg_send![&*data, length];
        let mut bytes = vec![0_u8; length];
        let _: () = msg_send![&*data, getBytes: bytes.as_mut_ptr().cast::<c_void>(), length: length];
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_jpegs_and_lower_quality_is_smaller() {
        let (width, height) = (64_u32, 40_u32);
        let rgba = (0..width * height)
            .flat_map(|at| {
                let (x, y) = (at % width, at / width);
                [(x * 4) as u8, (y * 6) as u8, ((x ^ y) * 9) as u8, 255]
            })
            .collect();
        let picture = Picture { width, height, rgba };
        let high = jpeg(&picture, 80).unwrap();
        let low = jpeg(&picture, 35).unwrap();
        assert_eq!(&high[..3], b"\xff\xd8\xff");
        assert!(low.len() < high.len(), "{} {}", low.len(), high.len());
        assert!(jpeg(&Picture { width: 2, height: 2, rgba: vec![0; 3] }, 80).is_none());
    }

    #[test]
    fn an_image_is_drawn_at_the_preview_size() {
        let picture_in = Picture { width: 8, height: 5, rgba: [10, 200, 30, 255].repeat(40) };
        let bytes = jpeg(&picture_in, 100).unwrap();
        let data_class = AnyClass::get(c"NSData").unwrap();
        let image_class = AnyClass::get(c"NSImage").unwrap();
        // SAFETY: `+dataWithBytes:length:` copies the bytes; `+alloc` and `-initWithData:` of NSImage.
        let image: Retained<AnyObject> = unsafe {
            let data: Retained<AnyObject> =
                msg_send![data_class, dataWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len()];
            let allocated: Allocated<AnyObject> = msg_send![image_class, alloc];
            let image: Option<Retained<AnyObject>> = msg_send![allocated, initWithData: &*data];
            image.unwrap()
        };
        let drawn = picture(&image).unwrap().unwrap();
        assert_eq!((drawn.width, drawn.height, drawn.rgba.len()), (1024, 640, 1024 * 640 * 4));
        let middle = (320 * 1024 + 512) * 4;
        let pixel = &drawn.rgba[middle..middle + 4];
        assert!(pixel[0].abs_diff(10) < 12 && pixel[1].abs_diff(200) < 12 && pixel[2].abs_diff(30) < 12, "{pixel:?}");
        assert_eq!(pixel[3], 255);
    }
}
