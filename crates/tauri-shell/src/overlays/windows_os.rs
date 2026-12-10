//! Windows glue of the island, dock and Picture in Picture windows. Electron makes them `type: "toolbar"` tool windows
//! (WS_EX_TOOLWINDOW: no taskbar button, not in Alt+Tab) that cannot be activated while they do not want the keyboard
//! (`setFocusable(false)`: WS_EX_NOACTIVATE), shows them without activating them (`showInactive`), keeps them in the
//! topmost band (`WindowsTopmostKeeper`, src/main/windows-topmost-keeper.ts) and cuts them to the page's input region
//! (`setShape`: a window region).
#![allow(unsafe_code)]

use std::collections::HashSet;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, HRGN, RGN_OR, SetWindowRgn};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, HWND_TOPMOST, IsWindowVisible, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

use super::geometry::Rect;

const MAX_WINDOWS_ABOVE: usize = 1024;

fn extended_style(hwnd: HWND) -> u32 {
    // SAFETY: reads a style of a window handle; a stale handle gives 0.
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 }
}

fn set_extended_style(hwnd: HWND, style: u32) {
    // SAFETY: writes the style of a window handle that Tauri gave.
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
    }
}

/// `type: "toolbar"` and `skipTaskbar`: a tool window without a taskbar button.
pub fn make_tool_window(hwnd: HWND) {
    let style = (extended_style(hwnd) | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
    set_extended_style(hwnd, style);
}

/// `setFocusable`: a window that may not be activated takes no keyboard focus from a click.
pub fn set_activatable(hwnd: HWND, activatable: bool) {
    let style = extended_style(hwnd);
    let style = if activatable { style & !WS_EX_NOACTIVATE.0 } else { style | WS_EX_NOACTIVATE.0 };
    set_extended_style(hwnd, style);
}

/// `showInactive`.
pub fn show_inactive(hwnd: HWND) {
    // SAFETY: shows a window handle that Tauri gave, without activating it.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    move_top(hwnd);
}

/// `moveTop`: the top of the topmost band, not activated.
pub fn move_top(hwnd: HWND) {
    // SAFETY: z-order change of a window handle that Tauri gave.
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// `setShape`: the window takes input (and draws) only inside the rectangles, in device pixels of the window; no
/// rectangles make it whole again.
pub fn set_shape(hwnd: HWND, rects: &[Rect]) {
    // SAFETY: GDI regions are made, combined and handed to the window (which then owns the region).
    unsafe {
        if rects.is_empty() {
            SetWindowRgn(hwnd, None, true);
            return;
        }
        let region: HRGN = CreateRectRgn(0, 0, 0, 0);
        for rect in rects {
            let part = CreateRectRgn(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
            CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        if SetWindowRgn(hwnd, Some(region), true) == 0 {
            let _ = DeleteObject(region.into());
        }
    }
}

fn shown_normal_window(hwnd: HWND) -> bool {
    // SAFETY: plain queries of a window handle from the z-order.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || extended_style(hwnd) & WS_EX_TOPMOST.0 != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        let read = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        read.is_err() || cloaked == 0
    }
}

fn below_shown_normal_window(hwnd: HWND) -> bool {
    // SAFETY: walks the z-order above a window handle.
    let mut above = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    for _ in 0..MAX_WINDOWS_ABOVE {
        let Some(window) = above.filter(|window| !window.is_invalid()) else { return false };
        if shown_normal_window(window) {
            return true;
        }
        // SAFETY: as above.
        above = unsafe { GetWindow(window, GW_HWNDPREV) }.ok();
    }
    false
}

/// One check of `WindowsTopmostKeeper`: a shown window that has fallen below a normal window goes back into the
/// topmost band.
pub fn keep_topmost(hwnd: HWND) {
    if extended_style(hwnd) & WS_EX_TOPMOST.0 == 0 || below_shown_normal_window(hwnd) {
        move_top(hwnd);
    }
}

/// The GDI names (`\\.\DISPLAY1`) of the built-in panels: the paths whose output is internal (Chromium's
/// `IsInternalOutputTechnology`).
pub fn internal_display_names() -> HashSet<String> {
    let mut names = HashSet::new();
    let (mut path_count, mut mode_count) = (0u32, 0u32);
    // SAFETY: sizes first, then buffers of those sizes for the active paths.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) != ERROR_SUCCESS {
            return names;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return names;
        }
        for path in paths.iter().take(path_count as usize) {
            let technology = path.targetInfo.outputTechnology;
            if technology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                && technology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                && technology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
            {
                continue;
            }
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            let end = source.viewGdiDeviceName.iter().position(|unit| *unit == 0).unwrap_or(32);
            names.insert(String::from_utf16_lossy(&source.viewGdiDeviceName[..end]));
        }
    }
    names
}
