//! Challenge detection (CAPTCHA, bot check, block page). Port of `backend/browser-challenge.ts` and of the
//! wait loop at the end of `backend/browser-tab-operations.ts`.
//!
//! The page script is the TS script byte for byte (`challenge_script.js`; a test compares it with the TS
//! source). `describe` is checked against output of the real TS `describeChallenge`
//! (`tests/golden/challenge-describe.ts.json`). The TS code runs the script in the automation (isolated) world;
//! so does this port. Chrome's `Page.getFrameTree` ordering is the same, so the Turnstile widget lookup matches.

use crate::{Res, input::Sess, snapshot, tab::Tab};
use serde_json::{Value, json};
use std::{future::Future, time::Duration};

pub const CHALLENGE_WAIT_MS: u64 = 15_000;
pub const CHALLENGE_POLL_MS: u64 = 1_000;
pub const CHALLENGE_CLICK_WAIT_MS: u64 = 6_000;
pub const TURNSTILE_SELF_PASS_MS: u64 = 3_000;
const CHECK_TIMEOUT_MS: u64 = 1_000;
const MAX_WIDGET_FRAMES: usize = 12;
/// `SNAPSHOT_READ_RESERVE_MS` in browser-tab-operations.ts is not needed here: callers pass the remaining time.

pub const CHALLENGE_SCRIPT: &str = include_str!("challenge_script.js");

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Checkbox {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    NonInteractive,
    Interactive,
    Block,
}

impl Kind {
    fn parse(v: &Value) -> Option<Kind> {
        match v.as_str()? {
            "non-interactive" => Some(Kind::NonInteractive),
            "interactive" => Some(Kind::Interactive),
            "block" => Some(Kind::Block),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::NonInteractive => "non-interactive",
            Kind::Interactive => "interactive",
            Kind::Block => "block",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Detected {
    pub vendor: String,
    pub kind: Kind,
    pub signal: String,
    pub checkbox: Option<Checkbox>,
    pub puzzle: bool,
}

/// Reads the script result like `readChallenge`: unknown shapes give `None`.
pub fn read_challenge(v: &Value) -> Option<Detected> {
    let o = v.as_object()?;
    let kind = Kind::parse(o.get("kind")?)?;
    let vendor = o.get("vendor")?.as_str()?.to_string();
    let signal = o.get("signal")?.as_str()?.to_string();
    let checkbox = o.get("checkbox").and_then(|c| {
        let (x, y) = (c.get("x")?.as_f64()?, c.get("y")?.as_f64()?);
        (x >= 0.0 && y >= 0.0).then_some(Checkbox { x, y })
    });
    Some(Detected {
        vendor,
        kind,
        signal,
        checkbox,
        puzzle: o.get("puzzle") == Some(&json!(true)),
    })
}

/// `widgetCheckbox`: the widget must have checkbox size and sit inside the viewport.
pub fn widget_checkbox(b: [f64; 4], viewport: &Value) -> Option<Checkbox> {
    let [left, top, width, height] = b;
    let vw = viewport["width"].as_f64().unwrap_or(0.0);
    let vh = viewport["height"].as_f64().unwrap_or(0.0);
    if !(200.0..=420.0).contains(&width) || !(50.0..=100.0).contains(&height) {
        return None;
    }
    if left < 0.0 || top < 0.0 || left + width > vw || top + height > vh {
        return None;
    }
    Some(Checkbox {
        x: js_round(left + 28.0),
        y: js_round(top + height / 2.0),
    })
}

/// `Math.round` (halves go up).
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

async fn turnstile_frame_box(sess: &Sess, child_frames: &[String]) -> Option<[f64; 4]> {
    let tree = sess.call("Page.getFrameTree", json!({})).await.ok()?;
    let mut ids: Vec<String> = snapshot::frame_ids(&tree).into_iter().skip(1).collect();
    for c in child_frames {
        if !ids.contains(c) {
            ids.push(c.clone());
        }
    }
    for frame_id in ids.into_iter().take(MAX_WIDGET_FRAMES) {
        if let Some(b) = frame_box(sess, &frame_id).await {
            if b[2] > 20.0 && b[3] > 20.0 {
                return Some(b);
            }
        }
    }
    None
}

async fn frame_box(sess: &Sess, frame_id: &str) -> Option<[f64; 4]> {
    let owner = sess
        .call("DOM.getFrameOwner", json!({"frameId": frame_id}))
        .await
        .ok()?["backendNodeId"]
        .as_i64()
        .filter(|n| *n != 0)?;
    let node = sess
        .call("DOM.describeNode", json!({"backendNodeId": owner}))
        .await
        .ok()?;
    let attrs: Vec<&str> = node["node"]["attributes"]
        .as_array()?
        .iter()
        .map(|a| a.as_str().unwrap_or(""))
        .collect();
    let src = attrs
        .iter()
        .enumerate()
        .find(|(i, _)| i % 2 == 1 && attrs[i - 1] == "src")
        .map(|(_, v)| *v)
        .unwrap_or("");
    if !src.contains("challenges.cloudflare.com") {
        return None;
    }
    let model = sess
        .call("DOM.getBoxModel", json!({"backendNodeId": owner}))
        .await
        .ok()?;
    let corners: Vec<f64> = model["model"]["border"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_f64())
        .take(8)
        .collect();
    if corners.len() < 8 {
        return None;
    }
    let xs = corners.iter().step_by(2).copied();
    let ys = corners.iter().skip(1).step_by(2).copied();
    let left = xs.clone().fold(f64::INFINITY, f64::min);
    let top = ys.clone().fold(f64::INFINITY, f64::min);
    let right = xs.fold(f64::NEG_INFINITY, f64::max);
    let bottom = ys.fold(f64::NEG_INFINITY, f64::max);
    Some([left, top, right - left, bottom - top])
}

/// `detectChallenge`: only http(s) pages; any failure or a check longer than 1 s gives `None`.
pub async fn detect(tab: &Tab, child_frames: &[String]) -> Option<Detected> {
    let url = tab.url().await.ok()?;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return None;
    }
    let sess = tab.sess();
    tokio::time::timeout(
        Duration::from_millis(CHECK_TIMEOUT_MS),
        detect_in(&sess, child_frames),
    )
    .await
    .ok()?
    .ok()?
}

async fn detect_in(sess: &Sess, child_frames: &[String]) -> Res<Option<Detected>> {
    let ctx = snapshot::automation_context(&sess.cdp, sess.session.as_deref()).await?;
    let r = sess
        .call(
            "Runtime.evaluate",
            json!({"expression": CHALLENGE_SCRIPT, "contextId": ctx, "returnByValue": true}),
        )
        .await?;
    let value = &r["result"]["value"];
    let Some(mut detected) = read_challenge(value) else {
        return Ok(None);
    };
    if value["turnstileField"] != json!(true) || detected.puzzle {
        return Ok(Some(detected));
    }
    let Some(b) = turnstile_frame_box(sess, child_frames).await else {
        return Ok(if detected.signal == "turnstile-field" {
            None
        } else {
            Some(detected)
        });
    };
    detected.checkbox = widget_checkbox(b, &value["viewport"]);
    Ok(Some(detected))
}

const NEEDS_USER_NEXT: &str = "A person must pass this security check. Do not reload, click, or try to solve it. Call request_takeover so the user solves it; in a routine run, report it.";
const HTTP_SIGN_IN_NEXT: &str = "The site asks for a username and password in its own sign-in prompt, not in the page, so the page has no fields to fill. Call request_takeover: the user types them in the sign-in box of the browser. Never ask for them in chat. In a routine run, report the sign-in requirement.";

/// JSON number the way JS prints it: whole values are integers.
pub fn num(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9e15 { json!(v as i64) } else { json!(v) }
}

/// Public result (`BrowserChallenge` in contracts) as JSON.
fn challenge(vendor: &str, status: &str, waited_ms: u64, next: &str) -> Value {
    json!({"vendor": vendor, "status": status, "waitedMs": waited_ms, "next": next})
}

pub fn http_sign_in_challenge() -> Value {
    challenge("http-sign-in", "needs-user", 0, HTTP_SIGN_IN_NEXT)
}

/// `describeChallenge`. `None` is "no challenge to report".
pub fn describe(
    detected: Option<&Detected>,
    cleared_vendor: Option<&str>,
    waited_ms: u64,
    checking: bool,
    click_once: Option<Checkbox>,
    after_takeover: bool,
) -> Option<Value> {
    if let Some(d) = detected {
        if d.kind == Kind::Block {
            return Some(challenge(&d.vendor, "blocked", waited_ms, "The site's bot protection refuses this browser. Do not reload or retry; report it to the user."));
        }
        if d.kind == Kind::NonInteractive && checking {
            return Some(challenge(&d.vendor, "checking", waited_ms, "The security check is still running. Do not reload or click it; call snapshot, which waits for it."));
        }
        if after_takeover {
            return Some(challenge(&d.vendor, "blocked", waited_ms, "The user took over this tab, and the security check is still here: the site refuses this browser, often because of its network address. Do not reload, retry, or call request_takeover for it again unless the user asks. In one plain sentence, tell the user that the site blocks this browser."));
        }
        if let Some(c) = click_once {
            let mut v = challenge(&d.vendor, "click-once", waited_ms, "This check can pass with one click on its checkbox. Call click with target, then call snapshot, which waits for the check. Click it only once, and do not reload or solve a puzzle. If the check stays, call request_takeover so the user solves it; in a routine run, report it.");
            v["target"] = json!({"kind": "point", "x": num(c.x), "y": num(c.y)});
            return Some(v);
        }
        return Some(challenge(&d.vendor, "needs-user", waited_ms, NEEDS_USER_NEXT));
    }
    cleared_vendor.map(|v| {
        challenge(v, "cleared", waited_ms, "The security check passed while CodeBot waited. Continue with this snapshot.")
    })
}

/// Per-tab memory of the wait loop (TS `tab.challengeWait`, `challengeClick`, `checkOrigin`, `checkAfterTakeover`).
/// `document` is the document counter of the tab (TS `tab.documents`); a new document resets the memory.
#[derive(Default, Debug)]
pub struct TabChallenge {
    wait: Option<(u64, u64)>,
    click: Option<(u64, bool)>,
    pub check_origin: Option<String>,
    pub check_after_takeover: Option<String>,
}

/// Inputs the host gives for one snapshot read.
pub struct WaitCtx<'a> {
    pub document: u64,
    /// Time left until the caller's own deadline (None = unbounded). Polling stops when less than `reserve` remains.
    pub remaining: Option<Duration>,
    pub reserve: Duration,
    /// Tab holds a secret, is closing, or the user has control: stop waiting.
    pub stop: &'a (dyn Fn() -> bool + Sync),
    /// The tab holds an authentication secret: no challenge is described (TS `tab.secret`).
    pub secret: bool,
    pub http_sign_in: bool,
    pub url: &'a str,
}

fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default()
}

/// The wait loop and the final description. `read` takes a snapshot read and gives the detected challenge of that read
/// (TS: `read(revision)` + `result.challenge`). Returns the JSON for `snapshot.challenge` (or `None`) and the last read.
/// Time uses `tokio::time`, so tests drive it with a paused clock.
pub async fn wait_and_describe<T, F, Fut>(
    st: &mut TabChallenge,
    ctx: WaitCtx<'_>,
    mut first: (Option<Detected>, T),
    mut read: F,
) -> (Option<Value>, T)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Res<(Option<Detected>, T)>>,
{
    use tokio::time::Instant;
    let wait_started = Instant::now();
    let doc = ctx.document;
    let prior = match st.wait {
        Some((d, ms)) if d == doc => ms,
        _ => 0,
    };
    let mut waited_vendor: Option<String> = None;
    let deadline = ctx.remaining.map(|r| wait_started + r);
    let poll = Duration::from_millis(CHALLENGE_POLL_MS);

    macro_rules! wait_while {
        ($pred:expr, $budget:expr) => {{
            let started = Instant::now();
            let budget = Duration::from_millis($budget);
            let mut last_failed = false;
            loop {
                let Some(c) = first.0.as_ref().filter(|c| ($pred)(c)) else {
                    break;
                };
                if started.elapsed() >= budget
                    || deadline.is_some_and(|d| d.saturating_duration_since(Instant::now()) <= poll + ctx.reserve)
                    || (ctx.stop)()
                {
                    break;
                }
                waited_vendor = Some(c.vendor.clone());
                tokio::time::sleep(poll).await;
                if (ctx.stop)() {
                    break;
                }
                match read().await {
                    Ok(next) => {
                        last_failed = false;
                        first = next;
                    }
                    Err(_) => last_failed = true,
                }
            }
            if last_failed {
                if let Ok(next) = read().await {
                    first = next;
                }
            }
        }};
    }

    wait_while!(
        |c: &Detected| c.kind == Kind::NonInteractive,
        CHALLENGE_WAIT_MS.saturating_sub(prior)
    );
    let mut offered = matches!(st.click, Some((d, _)) if d == doc);
    if let Some((_, waited)) = st.click.as_mut().filter(|(d, _)| *d == doc) {
        if !*waited {
            *waited = true;
            wait_while!(
                |c: &Detected| c.kind != Kind::Block && !c.puzzle,
                CHALLENGE_CLICK_WAIT_MS
            );
        }
    }
    if !offered
        && first
            .0
            .as_ref()
            .is_some_and(|c| c.vendor == "turnstile" && c.checkbox.is_some())
    {
        wait_while!(
            |c: &Detected| c.vendor == "turnstile" && !c.puzzle,
            TURNSTILE_SELF_PASS_MS
        );
    }
    let (detected, value) = first;
    let elapsed = wait_started.elapsed().as_millis() as u64;
    if waited_vendor.is_some() && detected.as_ref().is_some_and(|c| c.kind == Kind::NonInteractive) {
        st.wait = Some((doc, elapsed + prior));
    }
    if ctx.secret {
        return (None, value);
    }
    let shared = match st.wait {
        Some((d, ms)) if d == doc => ms,
        _ => prior,
    };
    let checking = CHALLENGE_WAIT_MS.saturating_sub(shared) > CHALLENGE_POLL_MS;
    let origin = origin_of(ctx.url);
    if detected.is_some() {
        st.check_origin = Some(origin.clone());
    } else {
        st.check_origin = None;
    }
    if detected.is_none() || st.check_after_takeover.as_deref() != Some(origin.as_str()) {
        st.check_after_takeover = None;
    }
    let after_takeover = st.check_after_takeover.is_some();
    offered = matches!(st.click, Some((d, _)) if d == doc);
    let click_once = detected
        .as_ref()
        .and_then(|d| d.checkbox.map(|c| (d, c)))
        .filter(|(d, _)| {
            !after_takeover
                && d.kind != Kind::Block
                && !(d.kind == Kind::NonInteractive && checking)
                && !offered
        })
        .map(|(_, c)| c);
    if click_once.is_some() {
        st.click = Some((doc, false));
    }
    let out = describe(
        detected.as_ref(),
        waited_vendor.as_deref(),
        if waited_vendor.is_some() { elapsed } else { 0 },
        checking,
        click_once,
        after_takeover,
    )
    .or_else(|| ctx.http_sign_in.then(http_sign_in_challenge));
    (out, value)
}

impl TabChallenge {
    /// The user took over a tab that shows a check: a check that is still there afterwards is a block.
    pub fn note_takeover(&mut self) {
        self.check_after_takeover = self.check_origin.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn detected_from(v: &Value) -> Option<Detected> {
        if v.is_null() {
            return None;
        }
        read_challenge(v)
    }

    #[test]
    fn script_is_the_ts_script() {
        let ts = concat!(env!("CARGO_MANIFEST_DIR"), "/../../src/backend/browser-challenge.ts");
        let Ok(src) = std::fs::read_to_string(ts) else {
            eprintln!("SKIP: TS source not found");
            return;
        };
        let a = src.find("String.raw`").unwrap() + "String.raw`".len();
        let b = a + src[a..].find("`;").unwrap();
        assert_eq!(&src[a..b], CHALLENGE_SCRIPT);
    }

    #[test]
    fn describe_matches_ts_golden() {
        let g: Value = serde_json::from_str(include_str!("../tests/golden/challenge-describe.ts.json")).unwrap();
        let cases = g["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 208);
        for c in cases {
            let click = c["click"].as_object().map(|o| Checkbox {
                x: o["x"].as_f64().unwrap(),
                y: o["y"].as_f64().unwrap(),
            });
            let det = detected_from(&c["detected"]);
            let got = describe(
                det.as_ref(),
                c["cleared"].as_str(),
                c["waitedMs"].as_u64().unwrap(),
                c["checking"].as_bool().unwrap(),
                click,
                c["afterTakeover"].as_bool().unwrap(),
            );
            let want = if c["out"].is_null() { None } else { Some(c["out"].clone()) };
            assert_eq!(got, want, "case {c}");
        }
        assert_eq!(http_sign_in_challenge(), g["httpSignIn"]);
    }

    #[test]
    fn read_challenge_rejects_bad_shapes() {
        assert!(read_challenge(&json!(null)).is_none());
        assert!(read_challenge(&json!({"kind": "x", "vendor": "a", "signal": "b"})).is_none());
        assert!(read_challenge(&json!({"kind": "block", "vendor": 1, "signal": "b"})).is_none());
        let d = read_challenge(&json!({"kind": "interactive", "vendor": "v", "signal": "s", "checkbox": {"x": -1, "y": 2}, "puzzle": true})).unwrap();
        assert_eq!(d.checkbox, None);
        assert!(d.puzzle);
    }

    #[test]
    fn widget_checkbox_rules() {
        let vp = json!({"width": 1000, "height": 800});
        assert_eq!(widget_checkbox([10.0, 20.0, 300.0, 65.0], &vp), Some(Checkbox { x: 38.0, y: 53.0 }));
        assert_eq!(widget_checkbox([10.0, 20.0, 100.0, 65.0], &vp), None);
        assert_eq!(widget_checkbox([-1.0, 20.0, 300.0, 65.0], &vp), None);
        assert_eq!(widget_checkbox([800.0, 20.0, 300.0, 65.0], &vp), None);
    }

    fn det(vendor: &str, kind: Kind, checkbox: Option<Checkbox>) -> Detected {
        Detected { vendor: vendor.into(), kind, signal: "s".into(), checkbox, puzzle: false }
    }

    fn ctx<'a>(stop: &'a (dyn Fn() -> bool + Sync), doc: u64) -> WaitCtx<'a> {
        WaitCtx { document: doc, remaining: None, reserve: Duration::from_millis(500), stop, secret: false, http_sign_in: false, url: "https://example.com/a?b" }
    }

    #[tokio::test(start_paused = true)]
    async fn non_interactive_waits_until_it_clears() {
        let reads = Arc::new(Mutex::new(0u32));
        let r2 = reads.clone();
        let mut st = TabChallenge::default();
        let stop = || false;
        let (out, n) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("cloudflare", Kind::NonInteractive, None)), 0u32), || {
            let r = r2.clone();
            async move {
                let mut n = r.lock().unwrap();
                *n += 1;
                Ok((if *n < 3 { Some(det("cloudflare", Kind::NonInteractive, None)) } else { None }, *n))
            }
        })
        .await;
        assert_eq!(n, 3);
        let out = out.unwrap();
        assert_eq!(out["status"], "cleared");
        assert_eq!(out["vendor"], "cloudflare");
        assert_eq!(out["waitedMs"], 3000);
    }

    #[tokio::test(start_paused = true)]
    async fn non_interactive_gives_up_after_15_seconds_and_reports_needs_user() {
        let mut st = TabChallenge::default();
        let stop = || false;
        let start = tokio::time::Instant::now();
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("cloudflare", Kind::NonInteractive, None)), 0u32), || async {
            Ok((Some(det("cloudflare", Kind::NonInteractive, None)), 1))
        })
        .await;
        assert_eq!(start.elapsed(), Duration::from_millis(15_000));
        // Waited the whole budget, so "checking" no longer applies.
        assert_eq!(out.unwrap()["status"], "needs-user");
        // The next snapshot of the same document does not wait again.
        let before = tokio::time::Instant::now();
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("cloudflare", Kind::NonInteractive, None)), 0u32), || async {
            Ok((Some(det("cloudflare", Kind::NonInteractive, None)), 1))
        })
        .await;
        assert_eq!(before.elapsed(), Duration::ZERO);
        assert_eq!(out.unwrap()["status"], "needs-user");
    }

    #[tokio::test(start_paused = true)]
    async fn block_and_secret_and_sign_in() {
        let mut st = TabChallenge::default();
        let stop = || false;
        let t = tokio::time::Instant::now();
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("generic", Kind::Block, None)), ()), || async { Ok((None, ())) }).await;
        assert_eq!(t.elapsed(), Duration::ZERO);
        assert_eq!(out.unwrap()["status"], "blocked");
        let mut c = ctx(&stop, 2);
        c.secret = true;
        let (out, _) = wait_and_describe(&mut st, c, (Some(det("generic", Kind::Block, None)), ()), || async { Ok((None, ())) }).await;
        assert!(out.is_none());
        let mut c = ctx(&stop, 3);
        c.http_sign_in = true;
        let (out, _) = wait_and_describe(&mut st, c, (None, ()), || async { Ok((None, ())) }).await;
        assert_eq!(out.unwrap()["vendor"], "http-sign-in");
    }

    #[tokio::test(start_paused = true)]
    async fn click_once_is_offered_once_per_document_then_waits_six_seconds() {
        let mut st = TabChallenge::default();
        let stop = || false;
        let cb = Some(Checkbox { x: 40.0, y: 50.0 });
        // Interactive with a checkbox, first snapshot: offer it.
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("recaptcha", Kind::Interactive, cb)), ()), || async { Ok((None, ())) }).await;
        let out = out.unwrap();
        assert_eq!(out["status"], "click-once");
        assert_eq!(out["target"], json!({"kind": "point", "x": 40, "y": 50}));
        // Next snapshot: the check is still there; it waits up to 6 s for it to pass, then needs a person.
        let t = tokio::time::Instant::now();
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 1), (Some(det("recaptcha", Kind::Interactive, cb)), ()), || async {
            Ok((Some(det("recaptcha", Kind::Interactive, cb)), ()))
        })
        .await;
        assert_eq!(t.elapsed(), Duration::from_millis(6_000));
        assert_eq!(out.unwrap()["status"], "needs-user");
        // A takeover that leaves the check in place turns it into a block.
        st.check_origin = Some("https://example.com".into());
        st.note_takeover();
        let (out, _) = wait_and_describe(&mut st, ctx(&stop, 4), (Some(det("recaptcha", Kind::Interactive, None)), ()), || async { Ok((None, ())) }).await;
        assert_eq!(out.unwrap()["status"], "blocked");
    }

    #[tokio::test(start_paused = true)]
    async fn polling_stops_near_the_caller_deadline() {
        let mut st = TabChallenge::default();
        let stop = || false;
        let mut c = ctx(&stop, 1);
        c.remaining = Some(Duration::from_millis(3_000));
        let t = tokio::time::Instant::now();
        let _ = wait_and_describe(&mut st, c, (Some(det("cloudflare", Kind::NonInteractive, None)), ()), || async {
            Ok((Some(det("cloudflare", Kind::NonInteractive, None)), ()))
        })
        .await;
        // Polls while more than poll + reserve (1.5 s) remains: at 0 s and 1 s yes, at 2 s only 1 s is left.
        assert_eq!(t.elapsed(), Duration::from_millis(2_000));
    }
}
