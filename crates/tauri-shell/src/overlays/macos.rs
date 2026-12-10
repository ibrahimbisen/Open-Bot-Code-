//! macOS glue of the island, dock and Picture in Picture windows, ported from the Electron window options and
//! `src/main/mac-panel-activation.ts`, `mac-haptic-feedback.ts` and Chromium's mouse forwarding.
//!
//! Electron makes the island and dock windows `type: "panel"`: an NSPanel that does not activate the app
//! (NSWindowStyleMaskNonactivatingPanel, `_setPreventsActivation:`), floats in every Space and over full-screen apps
//! (CanJoinAllSpaces, FullScreenAuxiliary), is hidden in Mission Control (Transient) and from window switchers
//! (subrole AXFloatingWindow). Tao makes an NSWindow subclass (`TaoWindow`); the shell turns it into
//! [`OverlayPanel`], an NSPanel subclass without instance variables, as `tauri-nspanel` does. NSPanel has no instance
//! variables of its own, so the object keeps its memory (and Tao's instance variables) and only its class changes;
//! the change is made only when the sizes say it is safe. Before Tauri destroys such a window it gets its own class
//! back ([`forget`]): the class it had was the key-value observing subclass that AppKit made for WebKit's observers
//! (`NSKVONotifying_TaoWindow`), and WebKit could not take its `contentLayoutRect` observer off a window of another
//! class (NSRangeException, which aborts the shell).
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSHapticFeedbackManager,
    NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime, NSHapticFeedbackPerformer, NSPanel, NSResponder, NSScreen,
    NSStatusWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSNumber, NSObject, NSPoint, NSProcessInfo, NSRect, NSSize, NSString};
use serde_json::{Value, json};

use super::geometry::{Display, Point, Rect, js_round};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

define_class!(
    /// The class of the island and dock windows: an NSPanel that becomes the key window only while its page wants
    /// the keyboard ([`set_key_allowed`]) and never the main window.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CodebotOverlayPanel"]
    struct OverlayPanel;

    impl OverlayPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            key_allowed(std::ptr::from_ref(self) as usize)
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }
    }
);

thread_local! {
    static KEY_ALLOWED: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
    static FORWARDED: RefCell<Vec<Forwarded>> = const { RefCell::new(Vec::new()) };
    static MONITORS: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
    /// The class each window had before [`make_panel`] changed it, by window address.
    static OWN_CLASS: RefCell<HashMap<usize, &'static AnyClass>> = RefCell::new(HashMap::new());
}

struct Forwarded {
    window: Retained<NSWindow>,
    inside: bool,
}

fn key_allowed(window: usize) -> bool {
    KEY_ALLOWED.with(|allowed| allowed.borrow().contains(&window))
}

/// The window level (`setAlwaysOnTop(true, level)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// `"status"`: the island, above the menu bar.
    Status,
    /// `"floating"`: the dock and Picture in Picture.
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowOptions {
    /// `type: "panel"` with `preventPanelActivation` and `hidePanelFromWindowSwitchers`.
    pub panel: bool,
    pub level: Level,
    /// `setVisibleOnAllWorkspaces(true, { visibleOnFullScreen })`.
    pub full_screen: bool,
    /// `setHiddenInMissionControl(true)`.
    pub hidden_in_mission_control: bool,
    /// `keepPanelThroughAppHide`: the window stays when the app is hidden.
    pub keep_through_app_hide: bool,
    pub shadow: bool,
}

fn main_thread() -> Result<MainThreadMarker, String> {
    MainThreadMarker::new().ok_or_else(|| "AppKit windows can only change on the main thread.".to_owned())
}

/// The NSWindow behind a Tauri window handle.
///
/// # Safety
/// `ns_window` must be a live NSWindow, and the call must be on the main thread.
unsafe fn window<'a>(ns_window: *mut c_void) -> Option<&'a NSWindow> {
    // SAFETY: the caller passes the pointer Tauri gives for a live window.
    unsafe { ns_window.cast::<NSWindow>().as_ref() }
}

fn object(window: &NSWindow) -> &AnyObject {
    window.as_ref()
}

/// Applies the Electron window options to a new window.
pub fn configure(ns_window: *mut c_void, options: WindowOptions) -> Result<(), String> {
    main_thread()?;
    // SAFETY: called on the main thread with the handle of a window that Tauri just made.
    let Some(window) = (unsafe { window(ns_window) }) else { return Err("The window has no NSWindow.".into()) };
    if options.panel {
        make_panel(window)?;
    }
    window.setHidesOnDeactivate(false);
    window.setHasShadow(options.shadow);
    window.setExcludedFromWindowsMenu(true);
    window.setLevel(match options.level {
        Level::Status => NSStatusWindowLevel,
        Level::Floating => NSFloatingWindowLevel,
    });
    let mut behavior = window.collectionBehavior();
    behavior.remove(NSWindowCollectionBehavior::MoveToActiveSpace);
    behavior.insert(NSWindowCollectionBehavior::CanJoinAllSpaces);
    behavior.set(NSWindowCollectionBehavior::FullScreenAuxiliary, options.full_screen);
    behavior.set(NSWindowCollectionBehavior::Transient, options.hidden_in_mission_control);
    window.setCollectionBehavior(behavior);
    if options.keep_through_app_hide {
        window.setCanHide(false);
    }
    Ok(())
}

/// Whether `class` is `ancestor` or one of its subclasses.
fn inherits(class: &AnyClass, ancestor: &AnyClass) -> bool {
    let mut current = Some(class);
    while let Some(candidate) = current {
        if std::ptr::eq(candidate, ancestor) {
            return true;
        }
        current = candidate.superclass();
    }
    false
}

fn make_panel(window: &NSWindow) -> Result<(), String> {
    let current = object(window).class();
    let panel = OverlayPanel::class();
    if !inherits(current, NSPanel::class()) {
        if panel.instance_size() > current.instance_size() {
            return Err(format!(
                "{} is smaller than NSPanel; the window stays a normal window.",
                current.name().to_string_lossy()
            ));
        }
        // `AnyObject::set_class` asserts equal sizes, but TaoWindow is larger than NSPanel: it keeps Tao's instance
        // variables after NSWindow's. The runtime call is the one tauri-nspanel makes.
        OWN_CLASS.with(|classes| classes.borrow_mut().insert(std::ptr::from_ref(window) as usize, current));
        // SAFETY: OverlayPanel adds no instance variables to NSPanel and NSPanel adds none to NSWindow, so every
        // variable the new class reads lies inside the object (at least as large, checked above). Tao's own
        // variables stay where they are and Tao reads them at TaoWindow's offsets, which are still in the object;
        // they are plain flags without anything to drop.
        unsafe {
            objc2::ffi::object_setClass(std::ptr::from_ref(object(window)).cast_mut(), panel);
        }
    }
    window.setStyleMask(window.styleMask() | NSWindowStyleMask::NonactivatingPanel);
    if object(window).class().responds_to(sel!(_setPreventsActivation:)) {
        // SAFETY: the window answers to this selector (checked above); it takes one BOOL.
        unsafe {
            let _: () = msg_send![window, _setPreventsActivation: true];
        }
    } else {
        tracing::warn!("The panel window has no _setPreventsActivation: method.");
    }
    let subrole = NSString::from_str("AXFloatingWindow");
    // SAFETY: NSWindow conforms to NSAccessibility; setAccessibilitySubrole: takes an NSString.
    unsafe {
        let _: () = msg_send![window, setAccessibilitySubrole: &*subrole];
    }
    Ok(())
}

/// `setFocusable`: whether the panel may become the key window.
pub fn set_key_allowed(ns_window: *mut c_void, allowed: bool) {
    KEY_ALLOWED.with(|keys| {
        let mut keys = keys.borrow_mut();
        if allowed {
            keys.insert(ns_window as usize);
        } else {
            keys.remove(&(ns_window as usize));
        }
    });
}

/// The window is about to be destroyed: give it back the class it had before [`make_panel`] (see the module doc),
/// forget its flags and stop forwarding to it.
pub fn forget(ns_window: *mut c_void) {
    restore_class(ns_window);
    set_key_allowed(ns_window, false);
    FORWARDED.with(|targets| targets.borrow_mut().retain(|target| Retained::as_ptr(&target.window).cast::<c_void>() != ns_window.cast_const()));
}

fn restore_class(ns_window: *mut c_void) {
    let Some(own) = OWN_CLASS.with(|classes| classes.borrow_mut().remove(&(ns_window as usize))) else { return };
    if main_thread().is_err() {
        tracing::warn!("The panel window keeps its panel class: not on the main thread.");
        return;
    }
    // SAFETY: main thread, live window handle from Tauri (the window is not destroyed yet).
    let Some(window) = (unsafe { window(ns_window) }) else { return };
    let current = object(window).class();
    if !std::ptr::eq(current, OverlayPanel::class()) {
        // Observers added after the change made their own observing subclass of the panel class: that class must
        // stay so that they can be taken off.
        tracing::warn!(class = %current.name().to_string_lossy(), "The panel window keeps its class.");
        return;
    }
    // SAFETY: `own` is the class the object had when Tao made it (recorded in `make_panel`); the object was
    // allocated with that class's size and its instance variables never moved.
    unsafe {
        objc2::ffi::object_setClass(std::ptr::from_ref(object(window)).cast_mut(), own);
    }
}

/// Rendering test mode only: WebKit stops checking whether the window is covered (`_setWindowOcclusionDetectionEnabled:`,
/// as `test_render` does for the app windows), so the page counts as visible while the screen is locked.
pub fn keep_painting(web_view: *mut c_void) {
    if main_thread().is_err() {
        return;
    }
    // SAFETY: main thread; `web_view` is the live WKWebView that Tauri gives to `with_webview`.
    let Some(view) = (unsafe { web_view.cast::<AnyObject>().as_ref() }) else { return };
    if view.class().responds_to(sel!(_setWindowOcclusionDetectionEnabled:)) {
        // SAFETY: WebKit's `- (void)_setWindowOcclusionDetectionEnabled:(BOOL)enabled` (`WKWebViewPrivate.h`).
        unsafe {
            let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: false];
        }
    }
}

/// `showInactive` and `moveTop`: in front of the other windows of its level, without activating the app.
pub fn order_front(ns_window: *mut c_void) {
    if main_thread().is_err() {
        return;
    }
    // SAFETY: main thread, live window handle from Tauri.
    if let Some(window) = unsafe { window(ns_window) } {
        window.orderFrontRegardless();
    }
}

/// `focus` of a panel: the key window, without activating the app (the panel does not activate).
pub fn make_key(ns_window: *mut c_void) {
    if main_thread().is_err() {
        return;
    }
    // SAFETY: main thread, live window handle from Tauri.
    if let Some(window) = unsafe { window(ns_window) } {
        window.makeKeyAndOrderFront(None);
    }
}

fn primary_height(mtm: MainThreadMarker) -> f64 {
    NSScreen::screens(mtm).firstObject().map_or(0.0, |screen| screen.frame().size.height)
}

fn to_cocoa(rect: Rect, primary_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(f64::from(rect.x), primary_height - f64::from(rect.y) - f64::from(rect.height)),
        NSSize::new(f64::from(rect.width), f64::from(rect.height)),
    )
}

fn from_cocoa(rect: NSRect, primary_height: f64) -> Rect {
    Rect::new(
        js_round(rect.origin.x) as i32,
        js_round(primary_height - rect.origin.y - rect.size.height) as i32,
        js_round(rect.size.width) as i32,
        js_round(rect.size.height) as i32,
    )
}

/// `setBounds`: the frame in Electron's coordinates (top-left origin on the primary display), on any display.
pub fn set_frame(ns_window: *mut c_void, rect: Rect) {
    let Ok(mtm) = main_thread() else { return };
    // SAFETY: main thread, live window handle from Tauri.
    if let Some(window) = unsafe { window(ns_window) } {
        window.setFrame_display(to_cocoa(rect, primary_height(mtm)), true);
    }
}

/// `getBounds`.
pub fn frame(ns_window: *mut c_void) -> Option<Rect> {
    let mtm = main_thread().ok()?;
    // SAFETY: main thread, live window handle from Tauri.
    let window = unsafe { window(ns_window) }?;
    Some(from_cocoa(window.frame(), primary_height(mtm)))
}

/// `screen.getAllDisplays()`: AppKit screens with their CoreGraphics ids, the built-in flag and the work area.
pub fn displays() -> Vec<Display> {
    let Ok(mtm) = main_thread() else { return Vec::new() };
    let height = primary_height(mtm);
    // SAFETY: plain CoreGraphics queries.
    let main_id = unsafe { CGMainDisplayID() };
    NSScreen::screens(mtm)
        .iter()
        .map(|screen| {
            let description = screen.deviceDescription();
            let id = description
                .objectForKey(&NSString::from_str("NSScreenNumber"))
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map_or(0, |number| number.unsignedIntValue());
            // SAFETY: plain CoreGraphics query.
            let internal = unsafe { CGDisplayIsBuiltin(id) } != 0;
            let bounds = from_cocoa(screen.frame(), height);
            Display {
                id: u64::from(id),
                label: screen.localizedName().to_string(),
                bounds,
                work_area: from_cocoa(screen.visibleFrame(), height),
                scale_factor: screen.backingScaleFactor(),
                internal,
                primary: id == main_id,
                physical_origin: (bounds.x, bounds.y),
            }
        })
        .collect()
}

/// `screen.getCursorScreenPoint()`.
pub fn cursor() -> Point {
    let Ok(mtm) = main_thread() else { return Point::default() };
    let location = NSEvent::mouseLocation();
    Point { x: location.x, y: primary_height(mtm) - location.y }
}

/// One alignment tap of the trackpad (`performAlignment` taps twice, 40 ms apart).
pub fn haptic_tap() {
    if main_thread().is_err() {
        return;
    }
    NSHapticFeedbackManager::defaultPerformer()
        .performFeedbackPattern_performanceTime(NSHapticFeedbackPattern::Alignment, NSHapticFeedbackPerformanceTime::Now);
}

/// `setIgnoreMouseEvents(through, { forward: true })`: while the window lets the pointer through, its page still
/// gets the mouse moves over it (and one move when the pointer leaves), so it can take the pointer back.
pub fn forward_pointer(ns_window: *mut c_void, forward: bool) {
    if main_thread().is_err() {
        return;
    }
    let pointer = ns_window.cast_const();
    FORWARDED.with(|targets| {
        let mut targets = targets.borrow_mut();
        let known = targets.iter().any(|target| Retained::as_ptr(&target.window).cast::<c_void>() == pointer);
        if forward && !known {
            // SAFETY: a live NSWindow from Tauri, retained so it outlives the entry.
            if let Some(window) = unsafe { Retained::retain(ns_window.cast::<NSWindow>()) } {
                targets.push(Forwarded { window, inside: false });
            }
        } else if !forward {
            targets.retain(|target| Retained::as_ptr(&target.window).cast::<c_void>() != pointer);
        }
    });
    install_monitors();
}

fn install_monitors() {
    if MONITORS.with(|monitors| !monitors.borrow().is_empty()) {
        return;
    }
    let global = RcBlock::new(|_event: NonNull<NSEvent>| forward_moves());
    let local = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        forward_moves();
        event.as_ptr()
    });
    let mask = NSEventMask::MouseMoved | NSEventMask::LeftMouseDragged | NSEventMask::RightMouseDragged;
    let mut installed = Vec::new();
    if let Some(monitor) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global) {
        installed.push(monitor);
    }
    // SAFETY: the handler returns the event it was given.
    if let Some(monitor) = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) } {
        installed.push(monitor);
    }
    MONITORS.with(|monitors| *monitors.borrow_mut() = installed);
}

fn forward_moves() {
    let location = NSEvent::mouseLocation();
    FORWARDED.with(|targets| {
        for target in targets.borrow_mut().iter_mut() {
            let window = &*target.window;
            if !window.isVisible() || !window.ignoresMouseEvents() {
                target.inside = false;
                continue;
            }
            let frame = window.frame();
            let inside = location.x >= frame.origin.x
                && location.y >= frame.origin.y
                && location.x < frame.origin.x + frame.size.width
                && location.y < frame.origin.y + frame.size.height;
            if inside || target.inside {
                send_move(window, location);
            }
            target.inside = inside;
        }
    });
}

fn web_view(window: &NSWindow) -> Option<Retained<NSView>> {
    let class = AnyClass::get(c"WKWebView")?;
    let mut pending: Vec<Retained<NSView>> = window.contentView().into_iter().collect();
    while let Some(view) = pending.pop() {
        if view.isKindOfClass(class) {
            return Some(view);
        }
        pending.extend(view.subviews().iter());
    }
    None
}

fn send_move(window: &NSWindow, screen_point: NSPoint) {
    let Some(view) = web_view(window) else { return };
    let frame = window.frame();
    let local = NSPoint::new(screen_point.x - frame.origin.x, screen_point.y - frame.origin.y);
    let time = NSProcessInfo::processInfo().systemUptime();
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::MouseMoved,
        local,
        NSEventModifierFlags::empty(),
        time,
        window.windowNumber(),
        None,
        0,
        0,
        0.0,
    );
    if let Some(event) = event {
        // SAFETY: WKWebView is an NSResponder; mouseMoved: takes an NSEvent.
        unsafe {
            let _: () = msg_send![&*view, mouseMoved: &*event];
        }
    }
}

/// The native state of a window, for the test report: class, level, style, Spaces behaviour, transparency, pointer
/// and focus rules, and the frame in Electron's coordinates.
pub fn report(ns_window: *mut c_void) -> Value {
    let Ok(mtm) = main_thread() else { return Value::Null };
    // SAFETY: main thread, live window handle from Tauri.
    let Some(window) = (unsafe { window(ns_window) }) else { return Value::Null };
    let behavior = window.collectionBehavior();
    let style = window.styleMask();
    json!({
        "class": object(window).class().name().to_string_lossy(),
        "isPanel": inherits(object(window).class(), NSPanel::class()),
        "windowNumber": window.windowNumber(),
        "level": window.level(),
        "styleMask": style.0,
        "nonactivatingPanel": style.contains(NSWindowStyleMask::NonactivatingPanel),
        "collectionBehavior": behavior.0,
        "canJoinAllSpaces": behavior.contains(NSWindowCollectionBehavior::CanJoinAllSpaces),
        "fullScreenAuxiliary": behavior.contains(NSWindowCollectionBehavior::FullScreenAuxiliary),
        "transient": behavior.contains(NSWindowCollectionBehavior::Transient),
        "opaque": window.isOpaque(),
        "hasShadow": window.hasShadow(),
        "ignoresMouseEvents": window.ignoresMouseEvents(),
        "canBecomeKey": window.canBecomeKeyWindow(),
        "canBecomeMain": window.canBecomeMainWindow(),
        "isKey": window.isKeyWindow(),
        "hidesOnDeactivate": window.hidesOnDeactivate(),
        "canHide": window.canHide(),
        "visible": window.isVisible(),
        "frame": from_cocoa(window.frame(), primary_height(mtm)).to_json(),
    })
}

// TEMP-DIAG (ISLAND-DOCK): log every Objective-C exception with the Rust stack before it is thrown.
pub fn log_exceptions() {
    unsafe extern "C" {
        fn objc_setExceptionPreprocessor(
            preprocessor: extern "C" fn(*mut AnyObject) -> *mut AnyObject,
        ) -> *mut c_void;
    }
    extern "C" fn preprocess(exception: *mut AnyObject) -> *mut AnyObject {
        // SAFETY: the runtime passes a live NSException.
        unsafe {
            if let Some(exception) = exception.as_ref() {
                let name: Option<Retained<NSString>> = msg_send![exception, name];
                let reason: Option<Retained<NSString>> = msg_send![exception, reason];
                eprintln!("[objc-exception] {:?}: {:?}", name.map(|n| n.to_string()), reason.map(|r| r.to_string()));
                eprintln!("{}", std::backtrace::Backtrace::force_capture());
            }
        }
        exception
    }
    // SAFETY: installs a plain C function.
    unsafe {
        objc_setExceptionPreprocessor(preprocess);
    }
}
