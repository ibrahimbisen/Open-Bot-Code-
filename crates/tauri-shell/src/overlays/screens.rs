//! The displays in Electron's terms (`screen.getAllDisplays()`): logical points, one global space with the primary
//! display at the origin. macOS reads them from AppKit (`macos::displays`), with the CoreGraphics display ids that
//! Electron uses. Windows and Linux read the Tauri monitors, which are in device pixels: each display gets the logical
//! origin of its device pixels at its own scale factor (as Electron on Windows does for side-by-side displays) and
//! keeps its device origin, so a rectangle on a display converts back exactly ([`Display::to_physical`]).
// Used by the Windows and Linux hosts; macOS reads AppKit screens (`macos.rs`). Tested on every platform.
#![cfg_attr(target_os = "macos", allow(dead_code))]
use super::geometry::{Display, Point, Rect, display_id_from_name, js_round};

/// A monitor as Tauri reports it, in device pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub position: (i32, i32),
    pub size: (u32, u32),
    pub work_position: (i32, i32),
    pub work_size: (u32, u32),
    pub scale_factor: f64,
}

fn logical(value: i32, scale: f64) -> i32 {
    js_round(f64::from(value) / scale) as i32
}

fn logical_size(value: u32, scale: f64) -> i32 {
    js_round(f64::from(value) / scale) as i32
}

/// The displays of the monitors: the primary one is named by `primary_name` (else the one at the origin, else the
/// first); `internal` tells the built-in panels.
pub fn from_monitors(monitors: &[Monitor], primary_name: Option<&str>, internal: &dyn Fn(&Monitor) -> bool) -> Vec<Display> {
    let primary_index = primary_name
        .and_then(|name| monitors.iter().position(|monitor| monitor.name == name))
        .or_else(|| monitors.iter().position(|monitor| monitor.position == (0, 0)))
        .unwrap_or(0);
    monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            let scale = if monitor.scale_factor > 0.0 { monitor.scale_factor } else { 1.0 };
            let origin = (logical(monitor.position.0, scale), logical(monitor.position.1, scale));
            let work = (
                origin.0 + logical(monitor.work_position.0 - monitor.position.0, scale),
                origin.1 + logical(monitor.work_position.1 - monitor.position.1, scale),
            );
            Display {
                id: display_id_from_name(&monitor.name),
                label: monitor.name.clone(),
                bounds: Rect::new(origin.0, origin.1, logical_size(monitor.size.0, scale), logical_size(monitor.size.1, scale)),
                work_area: Rect::new(
                    work.0,
                    work.1,
                    logical_size(monitor.work_size.0, scale),
                    logical_size(monitor.work_size.1, scale),
                ),
                scale_factor: scale,
                internal: internal(monitor),
                primary: index == primary_index,
                physical_origin: monitor.position,
            }
        })
        .collect()
}

/// A device-pixel point in logical points, by the display whose device pixels hold it (else the primary display).
pub fn physical_to_logical(displays: &[Display], x: f64, y: f64) -> Point {
    let holds = |display: &&Display| {
        let device = display.to_physical(display.bounds);
        x >= f64::from(device.x)
            && y >= f64::from(device.y)
            && x < f64::from(device.x + device.width)
            && y < f64::from(device.y + device.height)
    };
    let display = displays.iter().find(holds).or_else(|| super::geometry::primary(displays));
    match display {
        Some(display) => Point {
            x: f64::from(display.bounds.x) + (x - f64::from(display.physical_origin.0)) / display.scale_factor,
            y: f64::from(display.bounds.y) + (y - f64::from(display.physical_origin.1)) / display.scale_factor,
        },
        None => Point { x, y },
    }
}

/// A device-pixel rectangle in logical points (by its top-left corner).
pub fn physical_rect_to_logical(displays: &[Display], x: i32, y: i32, width: u32, height: u32) -> Rect {
    let origin = physical_to_logical(displays, f64::from(x), f64::from(y));
    let scale = displays
        .iter()
        .find(|display| display.bounds.contains(origin))
        .map_or(1.0, |display| display.scale_factor);
    Rect::new(
        js_round(origin.x) as i32,
        js_round(origin.y) as i32,
        logical_size(width, scale),
        logical_size(height, scale),
    )
}

/// The display that holds most of `rect`, for placing it in device pixels.
pub fn display_for(displays: &[Display], rect: &Rect) -> Option<Display> {
    super::geometry::display_matching(displays, rect).cloned()
}

/// A short text that changes when the displays change (the shell then places the windows again).
pub fn signature(displays: &[Display]) -> String {
    displays
        .iter()
        .map(|display| {
            format!(
                "{}:{:?}:{:?}:{}:{}:{}",
                display.id, display.bounds, display.work_area, display.scale_factor, display.internal, display.primary
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Built-in panels on Linux: the connector names of laptop panels (Electron's `IsInternalDisplay` on X11).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn linux_internal_name(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitors() -> Vec<Monitor> {
        vec![
            Monitor {
                name: "\\\\.\\DISPLAY1".into(),
                position: (0, 0),
                size: (2880, 1800),
                work_position: (0, 0),
                work_size: (2880, 1728),
                scale_factor: 2.0,
            },
            Monitor {
                name: "\\\\.\\DISPLAY2".into(),
                position: (2880, -300),
                size: (3840, 2160),
                work_position: (2880, -300),
                work_size: (3840, 2100),
                scale_factor: 1.5,
            },
        ]
    }

    #[test]
    fn monitors_become_logical_displays() {
        let displays = from_monitors(&monitors(), None, &|monitor| monitor.name.ends_with('1'));
        assert_eq!(displays[0].bounds, Rect::new(0, 0, 1440, 900));
        assert_eq!(displays[0].work_area, Rect::new(0, 0, 1440, 864));
        assert!(displays[0].primary && displays[0].internal);
        assert_eq!(displays[1].bounds, Rect::new(1920, -200, 2560, 1440));
        assert_eq!(displays[1].work_area, Rect::new(1920, -200, 2560, 1400));
        assert!(!displays[1].primary);
        assert_eq!(displays[1].id, display_id_from_name("\\\\.\\DISPLAY2"));
        let named = from_monitors(&monitors(), Some("\\\\.\\DISPLAY2"), &|_| false);
        assert!(named[1].primary && !named[0].primary);
    }

    #[test]
    fn a_rectangle_goes_to_device_pixels_and_back() {
        let displays = from_monitors(&monitors(), None, &|_| false);
        let island = Rect::new(2893, -200, 614, 50);
        let device = displays[1].to_physical(island);
        assert_eq!(device, Rect::new(4340, -300, 921, 75));
        let back = physical_rect_to_logical(&displays, device.x, device.y, device.width as u32, device.height as u32);
        assert_eq!(back, island);
        assert_eq!(physical_to_logical(&displays, 100.0, 50.0), Point { x: 50.0, y: 25.0 });
        assert_eq!(display_for(&displays, &island).map(|display| display.id), Some(displays[1].id));
    }

    #[test]
    fn the_signature_follows_the_layout() {
        let displays = from_monitors(&monitors(), None, &|_| false);
        let mut moved = displays.clone();
        moved[1].bounds.y = 0;
        assert_ne!(signature(&displays), signature(&moved));
        assert_eq!(signature(&displays), signature(&displays.clone()));
    }

    #[test]
    fn laptop_panels_are_known_by_their_connector() {
        assert!(linux_internal_name("eDP-1"));
        assert!(linux_internal_name("LVDS1"));
        assert!(!linux_internal_name("HDMI-1"));
    }
}
