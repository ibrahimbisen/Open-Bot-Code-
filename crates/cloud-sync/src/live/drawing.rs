//! The rules of `live-page-preview-renderer.ts` that do not need a web view: the one-shot page of a drawing (the
//! scheme answer and the request and navigation filters of the preview session) and the thumbnail of the capture
//! (the blank check, the 720x450 picture and the JPEG quality ladder). The native side loads the page, runs
//! [`SETTLE_SCRIPT`](super::previews::SETTLE_SCRIPT), captures it and encodes JPEG
//! ([`NativeViews`](super::view::NativeViews)).
use super::host::{LIVE_PAGE_SCHEME, random_hex};
use super::previews::{IMAGE_HEIGHT, IMAGE_WIDTH, JPEG_QUALITIES, PREVIEW_URL_LIMIT, PREVIEW_URL_PREFIX, preview_headers};
use super::view::SchemeAnswer;
use std::sync::{Mutex, PoisonError};

const BLANK_SAMPLE: (u32, u32) = (32, 20);
const BLANK_TOLERANCE: u8 = 2;

/// A captured page: `width * height` pixels, 4 bytes each (red, green, blue, alpha).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Picture {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.rgba.len() < (self.width as usize) * (self.height as usize) * 4
    }

    /// An area-average resize (Electron's `resize({ quality: "good" })`).
    pub fn resized(&self, width: u32, height: u32) -> Picture {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        let (source_width, source_height) = (f64::from(self.width), f64::from(self.height));
        let scale_x = source_width / f64::from(width);
        let scale_y = source_height / f64::from(height);
        for row in 0..height {
            let top = f64::from(row) * scale_y;
            let bottom = (top + scale_y).min(source_height);
            for column in 0..width {
                let left = f64::from(column) * scale_x;
                let right = (left + scale_x).min(source_width);
                let mut sums = [0.0f64; 4];
                let mut total = 0.0;
                let mut y = top.floor();
                while y < bottom {
                    let cover_y = (bottom.min(y + 1.0) - top.max(y)).max(0.0);
                    let mut x = left.floor();
                    while x < right {
                        let cover_x = (right.min(x + 1.0) - left.max(x)).max(0.0);
                        let weight = cover_x * cover_y;
                        let at = ((y as usize) * self.width as usize + x as usize) * 4;
                        for (channel, sum) in sums.iter_mut().enumerate() {
                            *sum += f64::from(self.rgba[at + channel]) * weight;
                        }
                        total += weight;
                        x += 1.0;
                    }
                    y += 1.0;
                }
                for sum in sums {
                    rgba.push(if total > 0.0 { (sum / total).round().clamp(0.0, 255.0) as u8 } else { 0 });
                }
            }
        }
        Picture { width, height, rgba }
    }
}

/// `isBlank`: every pixel of a 32x20 sample has the colour of the first one, give or take 2.
pub fn is_blank(picture: &Picture) -> bool {
    let sample = picture.resized(BLANK_SAMPLE.0, BLANK_SAMPLE.1);
    let first = [sample.rgba[0], sample.rgba[1], sample.rgba[2]];
    sample.rgba.chunks_exact(4).all(|pixel| (0..3).all(|channel| pixel[channel].abs_diff(first[channel]) <= BLANK_TOLERANCE))
}

/// `thumbnail`: `None` for an empty or blank capture; else the 720x450 JPEG data URL of the best quality of 80, 60 and
/// 35 that stays under the URL limit (`None` when none does). `encode` is the native JPEG encoder.
pub fn thumbnail(picture: &Picture, encode: &dyn Fn(&Picture, u8) -> Option<Vec<u8>>) -> Option<String> {
    if picture.is_empty() || is_blank(picture) {
        return None;
    }
    let small = picture.resized(IMAGE_WIDTH, IMAGE_HEIGHT);
    JPEG_QUALITIES.iter().find_map(|quality| {
        let url = format!("{PREVIEW_URL_PREFIX}{}", crate::js::base64(&encode(&small, *quality)?));
        (url.len() <= PREVIEW_URL_LIMIT).then_some(url)
    })
}

/// One drawing: its random `codebot-live://<48 hex>/` address and its page, answered once.
pub struct PreviewPage {
    url: String,
    html: Mutex<Option<String>>,
}

fn not_found() -> SchemeAnswer {
    SchemeAnswer { status: 404, headers: Vec::new(), body: Vec::new() }
}

impl PreviewPage {
    pub fn new(html: String) -> Self {
        Self { url: format!("{LIVE_PAGE_SCHEME}://{}/", random_hex(24)), html: Mutex::new(Some(html)) }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn html(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.html.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `#respond`: the page once, to a GET of its address; 404 for anything else.
    pub fn respond(&self, method: &str, url: &str) -> SchemeAnswer {
        let mut html = self.html();
        if html.is_none() || method != "GET" || url != self.url {
            return not_found();
        }
        let body = html.take().unwrap_or_default().into_bytes();
        SchemeAnswer { status: 200, headers: preview_headers(), body }
    }

    /// `#allowsRequest`: the main frame only to the page's address before it was answered; other requests only to
    /// `data:` and `blob:`.
    pub fn allows_request(&self, url: &str, main_frame: bool) -> bool {
        if main_frame {
            return url == self.url && self.html().is_some();
        }
        url.starts_with("data:") || url.starts_with("blob:")
    }

    /// `will-frame-navigate`: no main frame navigation; frames only to `blob:` and `data:`. Redirects, web views, new
    /// windows, downloads, logins and permissions are refused by the native side.
    pub fn allows_navigation(url: &str, main_frame: bool) -> bool {
        !main_frame && (url.starts_with("blob:") || url.starts_with("data:"))
    }

    /// `#close`: the page is not answered any more.
    pub fn close(&self) {
        self.html().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, paint: impl Fn(u32, u32) -> [u8; 4]) -> Picture {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend(paint(x, y));
            }
        }
        Picture { width, height, rgba }
    }

    #[test]
    fn blank_and_empty_captures_have_no_thumbnail() {
        let encode = |_: &Picture, _: u8| Some(vec![1, 2, 3]);
        assert_eq!(thumbnail(&picture(1024, 640, |_, _| [255, 255, 255, 255]), &encode), None);
        assert_eq!(thumbnail(&picture(1024, 640, |x, _| [254 + (x % 2) as u8, 255, 255, 255]), &encode), None);
        assert_eq!(thumbnail(&Picture { width: 0, height: 0, rgba: Vec::new() }, &encode), None);
        let drawn = picture(1024, 640, |x, _| if x < 512 { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
        assert_eq!(thumbnail(&drawn, &encode), Some(format!("{PREVIEW_URL_PREFIX}AQID")));
    }

    #[test]
    fn the_quality_goes_down_until_the_url_fits() {
        let drawn = picture(100, 100, |x, y| [(x * 2) as u8, (y * 2) as u8, 0, 255]);
        let tried = Mutex::new(Vec::new());
        let encode = |small: &Picture, quality: u8| {
            assert_eq!((small.width, small.height), (IMAGE_WIDTH, IMAGE_HEIGHT));
            tried.lock().unwrap().push(quality);
            Some(vec![0; if quality == 35 { 1000 } else { PREVIEW_URL_LIMIT }])
        };
        assert!(thumbnail(&drawn, &encode).is_some());
        assert_eq!(*tried.lock().unwrap(), vec![80, 60, 35]);
        let too_big = |_: &Picture, _: u8| Some(vec![0; PREVIEW_URL_LIMIT]);
        assert_eq!(thumbnail(&drawn, &too_big), None);
    }

    #[test]
    fn the_resize_averages_areas() {
        let source = picture(4, 2, |x, _| if x < 2 { [0, 0, 0, 255] } else { [200, 100, 50, 255] });
        let small = source.resized(2, 1);
        assert_eq!(small.rgba, vec![0, 0, 0, 255, 200, 100, 50, 255]);
        let half = source.resized(1, 1);
        assert_eq!(half.rgba, vec![100, 50, 25, 255]);
    }

    #[test]
    fn the_page_is_answered_once_to_its_own_address() {
        let page = PreviewPage::new("<p>x</p>".into());
        let url = page.url().to_owned();
        assert!(url.starts_with("codebot-live://") && url.len() == "codebot-live://".len() + 48 + 1);
        assert!(page.allows_request(&url, true));
        assert!(!page.allows_request("https://example.com/", true));
        assert!(!page.allows_request("https://example.com/a.png", false));
        assert!(page.allows_request("data:image/png;base64,AA", false));
        assert_eq!(page.respond("POST", &url).status, 404);
        assert_eq!(page.respond("GET", "codebot-live://other/").status, 404);
        let answer = page.respond("GET", &url);
        assert_eq!((answer.status, answer.body.as_slice()), (200, b"<p>x</p>".as_slice()));
        assert!(answer.headers.iter().any(|(name, value)| name == "Content-Security-Policy" && value.starts_with("sandbox")));
        assert_eq!(page.respond("GET", &url).status, 404);
        assert!(!page.allows_request(&url, true));
        assert!(!PreviewPage::allows_navigation("blob:x", true));
        assert!(PreviewPage::allows_navigation("blob:x", false));
        assert!(!PreviewPage::allows_navigation("https://x", false));
    }
}
