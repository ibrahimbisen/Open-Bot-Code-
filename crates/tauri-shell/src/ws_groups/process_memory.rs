//! `shell:process-memory`: the memory of the calling page's content process, as Electron's
//! `process.getProcessMemoryInfo()` gives it to the preload (`{ private }` in KB; the preload's `memoryMb` of the
//! hidden reload answer is `Math.round(private / 1024)`). The shim maps `process.getProcessMemoryInfo` to this channel.
//!
//! macOS: the WKWebView's content process (`_webProcessIdentifier`) and its physical footprint
//! (`proc_pid_rusage(RUSAGE_INFO_V2).ri_phys_footprint`, what Activity Monitor shows as Memory). Windows (WebView2
//! renderer of the frame, `PrivateUsage`) and Linux (WebKitGTK names no process) answer an error for now: the page
//! then gives no memory and the hidden reload keeps it.
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

pub const CHANNEL: &str = "shell:process-memory";

pub async fn answer(app: &AppHandle, label: &str) -> Result<Value, String> {
    let Some(webview) = app.get_webview(label) else { return Err("The calling page is gone.".to_owned()) };
    let private_kb = private_kb(&webview).await?;
    Ok(json!({ "private": private_kb }))
}

/// The content process of a page (macOS `_webProcessIdentifier`); `None` off macOS for now and when the page has
/// none. Also for SHELL-FEAT's `reload_main_in_new_process` (integration-health.md, WS 2026-12-10 03:15).
#[cfg(target_os = "macos")]
pub async fn content_process_id(webview: &tauri::Webview) -> Result<Option<i32>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    webview
        .with_webview(move |platform| {
            let _ = sender.send(macos::content_process(platform.inner()));
        })
        .map_err(|e| e.to_string())?;
    match tokio::time::timeout(std::time::Duration::from_secs(10), receiver).await {
        Ok(Ok(pid)) => Ok(pid),
        Ok(Err(_)) => Err("The web view gave no answer.".to_owned()),
        Err(_) => Err("The web view took more than 10 s.".to_owned()),
    }
}

#[cfg(not(target_os = "macos"))]
pub async fn content_process_id(_webview: &tauri::Webview) -> Result<Option<i32>, String> {
    Ok(None)
}

#[cfg(target_os = "macos")]
async fn private_kb(webview: &tauri::Webview) -> Result<u64, String> {
    let pid = content_process_id(webview).await?.ok_or("The page has no content process.")?;
    macos::footprint(pid).map(|bytes| bytes / 1_024)
}

#[cfg(not(target_os = "macos"))]
async fn private_kb(webview: &tauri::Webview) -> Result<u64, String> {
    content_process_id(webview).await?;
    Err("The memory of the page is not available on this system yet.".to_owned())
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    use objc2::runtime::{AnyObject, MessageReceiver};
    use objc2::{msg_send, sel};
    use std::ffi::c_void;

    /// The content process of a WKWebView (`_webProcessIdentifier`), when it has one. Runs on the main thread
    /// (`with_webview`).
    pub(super) fn content_process(web_view: *mut c_void) -> Option<i32> {
        // SAFETY: `with_webview` gives the live WKWebView of the page on the main thread.
        let view = unsafe { web_view.cast::<AnyObject>().as_ref() }?;
        let selector = sel!(_webProcessIdentifier);
        // SAFETY: `respondsToSelector:` is an NSObject method; the private selector is sent only when it answers yes.
        let responds: bool = unsafe { msg_send![view, respondsToSelector: selector] };
        if !responds {
            return None;
        }
        // SAFETY: `_webProcessIdentifier` takes no argument and returns a `pid_t`.
        let pid: i32 = unsafe { view.send_message(selector, ()) };
        (pid > 0).then_some(pid)
    }

    /// The physical footprint of process `pid`, in bytes.
    pub(super) fn footprint(pid: i32) -> Result<u64, String> {
        // SAFETY: an all-zero `rusage_info_v2` is valid (plain integers).
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a `rusage_info_v2` that lives for the call, as `RUSAGE_INFO_V2` asks.
        let result =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&raw mut info).cast::<libc::rusage_info_t>()) };
        if result == 0 { Ok(info.ri_phys_footprint) } else { Err(std::io::Error::last_os_error().to_string()) }
    }
}
