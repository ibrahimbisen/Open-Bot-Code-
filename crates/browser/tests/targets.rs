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

/// Pixels of a PNG, read back through a canvas in the browser itself.
async fn pixels(tab: &codebot_browser::tab::Tab, png: &[u8], points: &[(u32, u32)]) -> Vec<[u8; 3]> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let pts: Vec<String> = points.iter().map(|(x, y)| format!("[{x},{y}]")).collect();
    let js = format!(
        "(async () => {{ const i = new Image(); i.src = 'data:image/png;base64,{b64}'; await i.decode(); const c = document.createElement('canvas'); c.width = i.width; c.height = i.height; const g = c.getContext('2d'); g.drawImage(i, 0, 0); return [{}].map(([x, y]) => Array.from(g.getImageData(x, y, 1, 1).data).slice(0, 3)); }})()",
        pts.join(",")
    );
    let v = tab.eval(&js).await.unwrap();
    v.as_array().unwrap().iter().map(|p| [p[0].as_u64().unwrap() as u8, p[1].as_u64().unwrap() as u8, p[2].as_u64().unwrap() as u8]).collect()
}

/// The clip is the border box + 8 px at the place where the element is on screen (TS gives Electron the view
/// rectangle; the CDP clip is in page coordinates, so the scroll offset must be added): the image shows the element
/// at the same offset whether or not the page was scrolled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn element_screenshot_shows_the_element_at_the_clip_position() {
    if chrome().is_none() {
        eprintln!("SKIP: no Chrome install found");
        return;
    }
    let (port, server) = serve().await;
    let (b, root) = launch("targets-pixels", DialogPolicy::Dismiss).await;
    let tab = b.open_tab("about:blank").await.unwrap();
    tab.navigate(&format!("http://127.0.0.1:{port}/27-shots.html"), WaitUntil::Load, Duration::from_secs(20)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let css = |s: &str| Target::Css { selector: s.into(), nth: None };
    // #a: red 120x60 box with a 3 px blue border; the image starts 8 px before the border box.
    let png = tab.screenshot_target(ImageFormat::Png, &css("#a")).await.unwrap();
    assert_eq!(png_size(&png), (142, 82));
    let px = pixels(&tab, &png, &[(2, 2), (9, 9), (30, 30), (139, 79)]).await;
    assert_eq!(px, [[255, 255, 255], [0, 0, 238], [238, 0, 0], [255, 255, 255]]);
    // #far is scrolled into view first (the page scrolls): the same layout of the image.
    let png = tab.screenshot_target(ImageFormat::Png, &css("#far")).await.unwrap();
    assert_eq!(png_size(&png), (166, 96));
    let px = pixels(&tab, &png, &[(2, 2), (9, 9), (30, 30), (160, 90)]).await;
    assert_eq!(px, [[255, 255, 255], [51, 51, 51], [0, 204, 204], [255, 255, 255]]);
    assert!(tab.eval("scrollY").await.unwrap().as_f64().unwrap() > 1000.0);
    // Scrolled and partly clipped at the viewport edge: #wide starts at x 1200 of a 1280 px viewport.
    let png = tab.screenshot_target(ImageFormat::Png, &css("#wide")).await.unwrap();
    let (w, _) = png_size(&png);
    assert!(w < 208 + 16, "clipped to the viewport: {w}");
    let px = pixels(&tab, &png, &[(2, 2), (30, 30)]).await;
    assert_eq!(px, [[255, 255, 255], [204, 0, 204]]);
    b.close().await;
    server.abort();
    let _ = std::fs::remove_dir_all(root);
}
