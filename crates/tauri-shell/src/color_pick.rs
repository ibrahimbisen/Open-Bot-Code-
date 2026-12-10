//! `shell_pick_color` (TAURI-COMPAT, optional): WebKit has no `EyeDropper`, so the colour picker
//! (`packages/ui/src/color-picker.tsx`) hides its eyedropper button there. With this command the shim can give the page
//! a `window.EyeDropper`: macOS shows its colour sampler (`NSColorSampler`, macOS 10.15+), and the command answers the
//! picked colour in sRGB as `"#rrggbb"`, or null when the user cancels (Escape). Windows and Linux answer "not supported
//! on this system yet". The test mode never shows the sampler (it takes the pointer).
use tauri::AppHandle;

use crate::shell;

/// The answer of one pick: the colour, or None on cancel.
type Answer = Result<Option<String>, String>;

/// `shell_pick_color` -> `"#rrggbb"` or null.
#[tauri::command]
pub async fn shell_pick_color(app: AppHandle) -> Answer {
    if shell::test_mode() {
        return Err("The colour sampler is off in the test mode.".to_owned());
    }
    pick(&app).await
}

#[cfg(target_os = "macos")]
async fn pick(app: &AppHandle) -> Answer {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || macos::sample(sender)).map_err(|error| error.to_string())?;
    receiver.await.map_err(|_| "The colour sampler ended without an answer.".to_owned())?
}

#[cfg(not(target_os = "macos"))]
async fn pick(_app: &AppHandle) -> Answer {
    Err("The colour sampler is not supported on this system yet.".to_owned())
}

/// `#rrggbb` of sRGB components from 0 to 1 (rounded; extended-range values are clamped).
pub fn hex(red: f64, green: f64, blue: f64) -> String {
    let byte = |component: f64| (component.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(red), byte(green), byte(blue))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    use std::cell::RefCell;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use tokio::sync::oneshot;

    use super::Answer;

    /// On the main thread: shows the sampler. The answer goes to `sender` when the user picks a colour or cancels.
    /// The sampler keeps itself alive while it shows (AppKit), so it is not kept here.
    pub fn sample(sender: oneshot::Sender<Answer>) {
        let Some(class) = AnyClass::get(c"NSColorSampler") else {
            let _ = sender.send(Err("This macOS has no colour sampler (NSColorSampler needs macOS 10.15).".to_owned()));
            return;
        };
        // SAFETY: `new` of an NSObject subclass, on the main thread.
        let sampler: Retained<AnyObject> = unsafe { msg_send![class, new] };
        let pending = RefCell::new(Some(sender));
        let handler = RcBlock::new(move |color: *mut AnyObject| {
            let Some(sender) = pending.borrow_mut().take() else {
                return;
            };
            // SAFETY: AppKit gives an NSColor, or nil when the user cancels.
            let picked = unsafe { color.as_ref() };
            let _ = sender.send(match picked {
                None => Ok(None),
                Some(color) => srgb_hex(color).map(Some).ok_or_else(|| "The colour has no sRGB value.".to_owned()),
            });
        });
        // SAFETY: `showSamplerWithSelectionHandler:` takes a block `void (^)(NSColor *)`; AppKit copies it.
        let () = unsafe { msg_send![&*sampler, showSamplerWithSelectionHandler: &*handler] };
    }

    /// `#rrggbb` of an NSColor in sRGB, or None when the colour has no sRGB form (a pattern colour).
    pub fn srgb_hex(color: &AnyObject) -> Option<String> {
        let space_class = AnyClass::get(c"NSColorSpace")?;
        // SAFETY: class method without arguments; answers an NSColorSpace.
        let srgb: *mut AnyObject = unsafe { msg_send![space_class, sRGBColorSpace] };
        // SAFETY: a pointer from AppKit, or null.
        let srgb = unsafe { srgb.as_ref() }?;
        // SAFETY: NSColor `colorUsingColorSpace:` answers an NSColor or nil.
        let converted: *mut AnyObject = unsafe { msg_send![color, colorUsingColorSpace: srgb] };
        // SAFETY: as above.
        let converted = unsafe { converted.as_ref() }?;
        // SAFETY: the component getters of an NSColor in an RGB colour space answer a CGFloat.
        let (red, green, blue): (f64, f64, f64) = unsafe {
            (
                msg_send![converted, redComponent],
                msg_send![converted, greenComponent],
                msg_send![converted, blueComponent],
            )
        };
        Some(super::hex(red, green, blue))
    }

    #[cfg(test)]
    mod tests {
        use block2::Block;
        use objc2::runtime::Sel;

        use super::*;

        fn class(name: &std::ffi::CStr) -> &'static AnyClass {
            AnyClass::get(name).unwrap_or_else(|| panic!("{name:?} is not loaded"))
        }

        #[test]
        fn the_appkit_messages_match_the_runtime_types() {
            type Handler = Block<dyn Fn(*mut AnyObject)>;
            class(c"NSColorSampler")
                .verify_sel::<(&Handler,), ()>(Sel::register(c"showSamplerWithSelectionHandler:"))
                .unwrap();
            class(c"NSColorSpace")
                .metaclass()
                .verify_sel::<(), *mut AnyObject>(Sel::register(c"sRGBColorSpace"))
                .unwrap();
            let color = class(c"NSColor");
            color.verify_sel::<(&AnyObject,), *mut AnyObject>(Sel::register(c"colorUsingColorSpace:")).unwrap();
            for getter in [c"redComponent", c"greenComponent", c"blueComponent"] {
                color.verify_sel::<(), f64>(Sel::register(getter)).unwrap();
            }
        }

        #[test]
        fn an_appkit_colour_becomes_its_srgb_hex() {
            let color_class = class(c"NSColor");
            // SAFETY: class methods that answer an autoreleased NSColor; kept by the Retained.
            let srgb: Retained<AnyObject> =
                unsafe { msg_send![color_class, colorWithSRGBRed: 0.2f64, green: 0.4f64, blue: 0.6f64, alpha: 1.0f64] };
            assert_eq!(srgb_hex(&srgb).as_deref(), Some("#336699"));
            // A wide-gamut colour outside sRGB: the extended components are clamped.
            // SAFETY: as above.
            let p3: Retained<AnyObject> = unsafe {
                msg_send![color_class, colorWithDisplayP3Red: 1.0f64, green: 0.0f64, blue: 0.0f64, alpha: 1.0f64]
            };
            let hex = srgb_hex(&p3).unwrap();
            assert!(hex.starts_with("#ff"), "{hex}");
            // SAFETY: as above.
            let white: Retained<AnyObject> = unsafe { msg_send![color_class, colorWithWhite: 1.0f64, alpha: 1.0f64] };
            assert_eq!(srgb_hex(&white).as_deref(), Some("#ffffff"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_become_a_lowercase_hex_colour() {
        assert_eq!(hex(0.0, 0.0, 0.0), "#000000");
        assert_eq!(hex(1.0, 1.0, 1.0), "#ffffff");
        assert_eq!(hex(0.2, 0.4, 0.6), "#336699");
        assert_eq!(hex(0.5, 0.5, 0.5), "#808080");
        // Extended-range (wide gamut) values are clamped.
        assert_eq!(hex(1.2, -0.1, 0.0), "#ff0000");
        // Not a number: no colour component, so 0 (a float to integer cast in Rust gives 0 for NaN).
        assert_eq!(hex(f64::NAN, 0.0, 0.0), "#000000");
    }
}
