//! Recorder (port of src/backend/browser-recorder.ts): turns the screencast frames of a tab into a WebM
//! file. The TS code captures the tab with `getDisplayMedia` in a hidden Electron window. Here a
//! hidden helper tab of the same Chrome draws each frame on a canvas and a `MediaRecorder` (VP8)
//! encodes it, so no encoder library or ffmpeg is needed. Chunks are pulled over CDP and written to a
//! file that only the user can read. Limits and messages are the TS ones.
use crate::{
    Res, err,
    screencast::Frame,
    tab::{Browser, Tab},
};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, watch};

pub const MAX_RECORDING_MS: u64 = 5 * 60 * 1_000;
pub const MAX_RECORDING_BYTES: u64 = 100 * 1024 * 1024;
pub const RECORDING_STOP_BYTES: u64 = MAX_RECORDING_BYTES - 10 * 1024 * 1024;
pub const MAX_CONCURRENT_RECORDINGS: usize = 2;
pub const MAX_AGGREGATE_RECORDING_BYTES: u64 = 200 * 1024 * 1024;
const PULL_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Requested,
    DurationLimit,
    SizeLimit,
    TabClosed,
    Error,
}

impl StopReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::DurationLimit => "duration-limit",
            Self::SizeLimit => "size-limit",
            Self::TabClosed => "tab-closed",
            Self::Error => "error",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "requested" => Self::Requested,
            "duration-limit" => Self::DurationLimit,
            "size-limit" => Self::SizeLimit,
            "tab-closed" => Self::TabClosed,
            "error" => Self::Error,
            _ => return None,
        })
    }
}

/// `BrowserRecordingArtifact`
#[derive(Clone, Debug, PartialEq)]
pub struct Artifact {
    pub path: PathBuf,
    pub bytes: u64,
    pub duration_ms: u64,
    pub stopped_reason: StopReason,
}

impl Artifact {
    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "mimeType": "video/webm", "bytes": self.bytes, "durationMs": self.duration_ms, "stoppedReason": self.stopped_reason.name()})
    }
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub max_ms: u64,
    pub max_concurrent: usize,
    pub max_aggregate_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_ms: MAX_RECORDING_MS,
            max_concurrent: MAX_CONCURRENT_RECORDINGS,
            max_aggregate_bytes: MAX_AGGREGATE_RECORDING_BYTES,
        }
    }
}

/// `recordingFrameSize`: only a custom viewport has a fixed frame size (device pixels).
pub fn recording_frame_size(mode: &str, width: f64, height: f64, scale: f64) -> Option<(u32, u32)> {
    (mode == "custom").then(|| {
        (
            (width * scale).round() as u32,
            (height * scale).round() as u32,
        )
    })
}

struct Session {
    stop: watch::Sender<Option<StopReason>>,
    done: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    artifacts: HashMap<String, Artifact>,
    errors: HashMap<String, String>,
    starting: HashSet<String>,
}

type StateHook = Arc<dyn Fn(&str, bool) + Send + Sync>;

#[derive(Clone)]
pub struct Recorder {
    root: PathBuf,
    limits: Limits,
    state: Arc<Mutex<State>>,
    on_state: StateHook,
}

const START_SCRIPT: &str = r#"(() => {
  const rec = { chunks: [], canvas: null, ctx: null, mr: null, track: null, error: null, queue: Promise.resolve(), pending: 0 };
  const read = (blob) => new Promise((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(',')[1] || '');
    reader.onerror = () => resolve('');
    reader.readAsDataURL(blob);
  });
  rec.init = (width, height) => {
    rec.canvas = document.createElement('canvas');
    rec.canvas.width = width;
    rec.canvas.height = height;
    rec.ctx = rec.canvas.getContext('2d');
    const stream = rec.canvas.captureStream(0);
    rec.track = stream.getVideoTracks()[0];
    const type = ['video/webm;codecs=vp8', 'video/webm'].find((t) => MediaRecorder.isTypeSupported(t));
    if (!type) throw new Error('This browser cannot record WebM video.');
    rec.mr = new MediaRecorder(stream, { mimeType: type, videoBitsPerSecond: 4000000 });
    rec.mr.ondataavailable = (event) => {
      if (!event.data || event.data.size === 0) return;
      rec.pending += 1;
      read(event.data).then((text) => { if (text) rec.chunks.push(text); rec.pending -= 1; });
    };
    rec.mr.onerror = (event) => { rec.error = String(event.error && event.error.message || event.error || 'recorder error'); };
    rec.mr.start(1000);
  };
  rec.frame = (data, width, height, fixed) => {
    rec.queue = rec.queue.then(async () => {
      try {
        if (!rec.mr) rec.init(fixed ? fixed[0] : Math.max(2, width - (width % 2)), fixed ? fixed[1] : Math.max(2, height - (height % 2)));
        const img = new Image();
        img.src = 'data:image/jpeg;base64,' + data;
        await img.decode();
        const w = rec.canvas.width, h = rec.canvas.height;
        const scale = Math.min(w / img.naturalWidth, h / img.naturalHeight);
        const dw = img.naturalWidth * scale, dh = img.naturalHeight * scale;
        rec.ctx.fillStyle = '#fff';
        rec.ctx.fillRect(0, 0, w, h);
        rec.ctx.drawImage(img, (w - dw) / 2, (h - dh) / 2, dw, dh);
        rec.track.requestFrame();
      } catch (error) { rec.error = String(error && error.message || error); }
    });
    return true;
  };
  rec.take = async () => { await rec.queue; const out = rec.chunks; rec.chunks = []; return { chunks: out, error: rec.error }; };
  rec.stop = async () => {
    await rec.queue;
    if (rec.mr && rec.mr.state !== 'inactive') {
      await new Promise((resolve) => { rec.mr.addEventListener('stop', () => setTimeout(resolve, 100), { once: true }); rec.mr.stop(); });
    }
    while (rec.pending > 0) await new Promise((resolve) => setTimeout(resolve, 20));
    const out = rec.chunks; rec.chunks = [];
    return { chunks: out, error: rec.error };
  };
  globalThis.__codebotRec = rec;
  return true;
})()"#;

fn iso_stamp() -> String {
    // 2026-12-08T17-13-45-123Z style stamp from the system clock (no chrono dependency).
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (secs, ms) = (d.as_secs() as i64, d.subsec_millis());
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}-{ms:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn open_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

impl Recorder {
    pub fn new(
        downloads_root: PathBuf,
        limits: Limits,
        on_state: impl Fn(&str, bool) + Send + Sync + 'static,
    ) -> Recorder {
        Recorder {
            root: downloads_root,
            limits,
            state: Arc::default(),
            on_state: Arc::new(on_state),
        }
    }

    pub fn is_recording(&self, tab_id: &str) -> bool {
        self.state.lock().unwrap().sessions.contains_key(tab_id)
    }

    fn reserve(&self, tab_id: &str) -> Res<()> {
        let mut st = self.state.lock().unwrap();
        if st.starting.contains(tab_id) || st.sessions.contains_key(tab_id) {
            return err("This browser tab already has a recording.");
        }
        if st.artifacts.contains_key(tab_id) {
            return err(
                "Retrieve the completed recording with recording_stop before starting another recording.",
            );
        }
        let active = st
            .sessions
            .keys()
            .chain(st.starting.iter())
            .collect::<HashSet<_>>()
            .len();
        if active >= self.limits.max_concurrent {
            return err(format!(
                "At most {} browser recordings can run at the same time.",
                self.limits.max_concurrent
            ));
        }
        let artifact_bytes: u64 = st.artifacts.values().map(|a| a.bytes).sum();
        if artifact_bytes + active as u64 * MAX_RECORDING_BYTES + MAX_RECORDING_BYTES
            > self.limits.max_aggregate_bytes
        {
            return err(format!(
                "Browser recordings can use up to {} bytes in total.",
                self.limits.max_aggregate_bytes
            ));
        }
        st.starting.insert(tab_id.to_string());
        Ok(())
    }

    /// Start recording `frames` of tab `tab_id`. `frame_size` fixes the video size (custom viewport).
    pub async fn start(
        &self,
        browser: &Browser,
        tab_id: &str,
        frames: broadcast::Receiver<Arc<Frame>>,
        frame_size: Option<(u32, u32)>,
    ) -> Res<()> {
        self.reserve(tab_id)?;
        let started = self.start_inner(browser, tab_id, frames, frame_size).await;
        self.state.lock().unwrap().starting.remove(tab_id);
        started
    }

    async fn start_inner(
        &self,
        browser: &Browser,
        tab_id: &str,
        frames: broadcast::Receiver<Arc<Frame>>,
        frame_size: Option<(u32, u32)>,
    ) -> Res<()> {
        std::fs::create_dir_all(&self.root)?;
        let uuid: String = {
            use rand::RngCore;
            let mut b = [0u8; 4];
            rand::rng().fill_bytes(&mut b);
            b.iter().map(|x| format!("{x:02x}")).collect()
        };
        let path = self
            .root
            .join(format!("codebot-browser-{}-{uuid}.webm", iso_stamp()));
        let file = open_new(&path)?;
        let helper = match browser.open_hidden_tab().await {
            Ok(h) => h,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return err(format!("Unable to start browser recording: {e}"));
            }
        };
        let ready = helper
            .cdp()
            .send(
                "Runtime.evaluate",
                json!({"expression": START_SCRIPT, "returnByValue": true}),
                Some(helper.session()),
            )
            .await;
        if let Err(e) = ready {
            drop(file);
            let _ = std::fs::remove_file(&path);
            let _ = helper.close().await;
            return err(format!("Unable to start browser recording: {e}"));
        }
        let (stop_tx, stop_rx) = watch::channel(None);
        let task = tokio::spawn(run(RunCtx {
            rec: self.clone(),
            tab_id: tab_id.to_string(),
            helper,
            file,
            path: path.clone(),
            frames,
            frame_size,
            stop: stop_rx,
        }));
        self.state.lock().unwrap().sessions.insert(
            tab_id.to_string(),
            Session {
                stop: stop_tx,
                done: Some(task),
            },
        );
        (self.on_state)(tab_id, true);
        Ok(())
    }

    /// `stop`: the finished recording (also when it ended by itself: limit, closed tab), or the failure.
    pub async fn stop(&self, tab_id: &str, reason: StopReason) -> Res<Artifact> {
        {
            let mut st = self.state.lock().unwrap();
            if let Some(a) = st.artifacts.remove(tab_id) {
                return Ok(a);
            }
            if let Some(e) = st.errors.remove(tab_id) {
                return err(e);
            }
        }
        let (handle, tx) = {
            let mut st = self.state.lock().unwrap();
            let Some(s) = st.sessions.get_mut(tab_id) else {
                return err("This browser tab is not being recorded.");
            };
            (s.done.take(), s.stop.clone())
        };
        tx.send_if_modified(|v| {
            if v.is_none() {
                *v = Some(reason);
                true
            } else {
                false
            }
        });
        if let Some(h) = handle {
            let _ = h.await;
        }
        let mut st = self.state.lock().unwrap();
        if let Some(a) = st.artifacts.remove(tab_id) {
            return Ok(a);
        }
        match st.errors.remove(tab_id) {
            Some(e) => err(e),
            None => err("This browser tab is not being recorded."),
        }
    }

    /// `discard`: stop, drop the file and forget any finished recording of the tab.
    pub async fn discard(&self, tab_id: &str) {
        let artifact = self.stop(tab_id, StopReason::TabClosed).await;
        if let Ok(a) = artifact {
            let _ = std::fs::remove_file(a.path);
        }
        let mut st = self.state.lock().unwrap();
        st.artifacts.remove(tab_id);
        st.errors.remove(tab_id);
    }

    /// `destroy`: discard everything (browser shutting down).
    pub async fn destroy(&self) {
        let ids: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.sessions
                .keys()
                .chain(st.artifacts.keys())
                .chain(st.errors.keys())
                .cloned()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect()
        };
        for id in ids {
            self.discard(&id).await;
        }
    }
}

struct RunCtx {
    rec: Recorder,
    tab_id: String,
    helper: Tab,
    file: std::fs::File,
    path: PathBuf,
    frames: broadcast::Receiver<Arc<Frame>>,
    frame_size: Option<(u32, u32)>,
    stop: watch::Receiver<Option<StopReason>>,
}

async fn pull(helper: &Tab, call: &str) -> Res<(Vec<Vec<u8>>, Option<String>)> {
    let r = helper
        .cdp()
        .send(
            "Runtime.evaluate",
            json!({"expression": format!("globalThis.__codebotRec.{call}()"), "awaitPromise": true, "returnByValue": true}),
            Some(helper.session()),
        )
        .await?;
    if let Some(e) = r.get("exceptionDetails") {
        return err(e["exception"]["description"]
            .as_str()
            .unwrap_or("The recorder page failed.")
            .to_string());
    }
    let v = &r["result"]["value"];
    let chunks = v["chunks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .filter_map(|c| base64::engine::general_purpose::STANDARD.decode(c).ok())
        .collect();
    Ok((chunks, v["error"].as_str().map(String::from)))
}

async fn feed(helper: &Tab, f: &Frame, fixed: Option<(u32, u32)>) -> Res<()> {
    let data = base64::engine::general_purpose::STANDARD.encode(&f.jpeg);
    let fixed = fixed.map_or("null".to_string(), |(w, h)| format!("[{w},{h}]"));
    let expr = format!(
        "globalThis.__codebotRec.frame(\"{data}\", {}, {}, {fixed})",
        f.width, f.height
    );
    helper
        .cdp()
        .send(
            "Runtime.evaluate",
            json!({"expression": expr, "returnByValue": true}),
            Some(helper.session()),
        )
        .await?;
    Ok(())
}

fn write_chunks(file: &mut std::fs::File, chunks: Vec<Vec<u8>>, bytes: &mut u64) -> Res<()> {
    for ch in chunks {
        if *bytes + ch.len() as u64 > MAX_RECORDING_BYTES {
            return err("Recorder output exceeds 100 MB.");
        }
        file.write_all(&ch)?;
        *bytes += ch.len() as u64;
    }
    Ok(())
}

async fn run(mut c: RunCtx) {
    let started = Instant::now();
    let mut file = c.file;
    let (mut bytes, mut failure) = (0u64, None::<String>);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(c.rec.limits.max_ms);
    let mut tick = tokio::time::interval(PULL_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let reason = loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break StopReason::DurationLimit,
            changed = c.stop.changed() => {
                if changed.is_err() { break StopReason::TabClosed }
                if let Some(r) = *c.stop.borrow() { break r }
            }
            f = c.frames.recv() => match f {
                Ok(f) => if let Err(e) = feed(&c.helper, &f, c.frame_size).await {
                    failure = Some(format!("Recorder failed: {e}"));
                    break StopReason::Error;
                },
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => break StopReason::TabClosed,
            },
            _ = tick.tick() => match pull(&c.helper, "take").await {
                Ok((chunks, page_error)) => {
                    if let Err(e) = write_chunks(&mut file, chunks, &mut bytes) { failure = Some(e.to_string()); break StopReason::Error }
                    if let Some(e) = page_error { failure = Some(format!("Recorder failed: {e}")); break StopReason::Error }
                    if bytes >= RECORDING_STOP_BYTES { break StopReason::SizeLimit }
                }
                Err(e) => { failure = Some(format!("Recorder failed: {e}")); break StopReason::Error }
            },
        }
    };
    // Finish the encoder and write what is left.
    if failure.is_none() {
        match pull(&c.helper, "stop").await {
            Ok((chunks, page_error)) => {
                if let Err(e) = write_chunks(&mut file, chunks, &mut bytes) {
                    failure = Some(e.to_string());
                } else if let Some(e) = page_error {
                    failure = Some(format!("Recorder failed: {e}"));
                }
            }
            Err(e) => failure = Some(format!("Recorder failed: {e}")),
        }
    }
    if failure.is_none() && bytes == 0 {
        failure = Some("Recorder produced an empty video.".into());
    }
    let synced = failure.is_none() && file.sync_all().is_ok();
    drop(file);
    let _ = c.helper.close().await;
    {
        let mut st = c.rec.state.lock().unwrap();
        st.sessions.remove(&c.tab_id);
        match failure {
            Some(e) => {
                let _ = std::fs::remove_file(&c.path);
                st.errors.insert(c.tab_id.clone(), e);
            }
            None if !synced => {
                let _ = std::fs::remove_file(&c.path);
                st.errors.insert(
                    c.tab_id.clone(),
                    "Recorder could not save the video.".into(),
                );
            }
            None => {
                st.artifacts.insert(
                    c.tab_id.clone(),
                    Artifact {
                        path: c.path.clone(),
                        bytes,
                        duration_ms: started.elapsed().as_millis() as u64,
                        stopped_reason: reason,
                    },
                );
            }
        }
    }
    (c.rec.on_state)(&c.tab_id, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_only_for_custom_viewports() {
        assert_eq!(recording_frame_size("fill", 1200.0, 800.0, 1.0), None);
        assert_eq!(
            recording_frame_size("custom", 390.0, 844.0, 3.0),
            Some((1170, 2532))
        );
    }

    #[test]
    fn stamp_looks_like_iso_with_dashes() {
        let s = iso_stamp();
        assert_eq!(s.len(), 24, "{s}");
        assert!(s.ends_with('Z') && s.starts_with("20"), "{s}");
    }

    #[test]
    fn reasons_round_trip() {
        for r in [
            StopReason::Requested,
            StopReason::DurationLimit,
            StopReason::SizeLimit,
            StopReason::TabClosed,
            StopReason::Error,
        ] {
            assert_eq!(StopReason::parse(r.name()), Some(r));
        }
    }
}
