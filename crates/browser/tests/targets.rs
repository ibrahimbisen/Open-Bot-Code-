//! Targets beyond refs on a same-origin page: element screenshot, host-level params. Error texts and lookup
//! order are compared with the real TS engine in `tests/engine.rs` (goldens `engine-targets*.ts.json`).
mod common;
use codebot_browser::{
    tab::{DialogPolicy, ImageFormat, WaitUntil},
    target::Target,
};
use common::*;
use std::time::Duration;

fn png_size(b: &[u8]) -> (u32, u32) {
    let be = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    (be(16), be(20))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn element_screenshot_clips_to_the_target() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (b, root) = launch("targets", DialogPolicy::Dismiss).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(&format!("http://127.0.0.1:{port}/23-targets.html"), WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // the box is 202x62 with the border; the clip adds 8 px on each side
    let png = tab.screenshot_target(ImageFormat::Png, &Target::Css { selector: "#box".into(), nth: None }).await.unwrap();
    assert_eq!(png_size(&png), (218, 78));
    // an element far down is scrolled into view first, clipped to the viewport
    let far = tab.screenshot_target(ImageFormat::Png, &Target::Css { selector: "#far".into(), nth: None }).await.unwrap();
    let (w, h) = png_size(&far);
    assert!(w > 16 && h > 16 && h < 100, "{w}x{h}");
    let e = tab.screenshot_target(ImageFormat::Png, &Target::Css { selector: "#nothing".into(), nth: None }).await.unwrap_err();
    assert_eq!(e.to_string(), "No element matches CSS selector: #nothing");
    let e = tab.screenshot_target(ImageFormat::Png, &Target::Point { x: 3.0, y: 3.0 }).await.unwrap_err();
    assert_eq!(e.to_string(), "This operation requires an element target, not coordinates.");
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}
