//! The stream watch of the remote desktop viewer (`src/main/remote-desktop-stream-watch.ts`): the script the remote
//! screen gateway serves at `/codebot-paste.js` (first of its parts) into Moonlight's page. It watches the decoded
//! frames of the WebRTC peers once a second; a stall (20 s, or 60 s before the first frame) reports an error to the
//! viewer, and the adaptive quality lowers the next connection for a day (`localStorage`
//! `codebot-remote-quality:<server>`, Moonlight's `mlSettings` bitrate 3000 and 30 fps); 30 new frames recover. When
//! no frame ever came and the host can switch to the software encoder, the error says so (`noPicture`).
//!
//! The script is the same text as the TypeScript one (golden test: `tests/stream_watch.rs`, recorded by
//! `tests/golden/record-stream-watch.ts`).
use crate::jsjson;
use serde_json::{Value, json};

const STALL_MS: u64 = 20_000;
const FIRST_FRAME_MS: u64 = 60_000;
const RECOVERED_FRAMES: u64 = 30;
const LOWER_QUALITY_MS: u64 = 24 * 60 * 60 * 1000;
const LOWER_BITRATE: u64 = 3_000;
const LOWER_FPS: u64 = 30;

/// `error.remote.streamTooSlowLowerQuality`.
pub const TEXT_TOO_SLOW_LOWERED: &str =
    "The connection to the host is too slow for the picture. Try again: the next connection uses a lower quality.";
/// `error.remote.streamTooSlow`.
pub const TEXT_TOO_SLOW: &str =
    "The connection to the host is too slow for the picture. Use a faster network, then try again.";
/// `error.remote.noPictureSwitchEncoder`.
pub const TEXT_NO_PICTURE: &str = "The host did not send a picture. Try again: the next connection uses a video setting that works on more computers.";

/// `remoteDesktopStreamWatchScript(serverId, switchesEncoder)`. `switches_encoder`: the gateway has one session and
/// the runtime can switch to the software encoder (`canSwitchToSoftwareEncoder`).
pub fn script(server_id: &str, switches_encoder: bool) -> String {
    let text = |value: &str| jsjson::stringify(&Value::String(value.to_owned()));
    format!(
        r#"{{
const QUALITY_KEY = {quality_key};
const sessionId = /\/sessions\/([A-Za-z0-9-]+)\/moonlight(?:\/|$)/.exec(location.pathname)?.[1];
const phone = "__codebotRemote" in window;
let lowered = false;
if (!phone) {{
  try {{
    const until = Number(localStorage.getItem(QUALITY_KEY));
    lowered = until > Date.now();
    if (until && !lowered) localStorage.removeItem(QUALITY_KEY);
    const settings = JSON.parse(localStorage.getItem("mlSettings") || "{{}}");
    if (lowered) Object.assign(settings, {lower_quality});
    else {{
      delete settings.bitrate;
      delete settings.fps;
    }}
    localStorage.setItem("mlSettings", JSON.stringify(settings));
  }} catch {{}}
}}
const nativeFetch = window.fetch.bind(window);
let moonlightFailed = false;
window.fetch = (input, init) => {{
  try {{
    if (typeof input === "string" && input.endsWith("/viewer-state") && JSON.parse(init?.body ?? "{{}}").state === "error") moonlightFailed = true;
  }} catch {{}}
  return nativeFetch(input, init);
}};
const report = (state, message, noPicture) => {{
  const payload = {{ source: "codebot-moonlight", type: "viewer-state", sessionId, state, ...(message ? {{ message }} : {{}}), ...(noPicture ? {{ noPicture: true }} : {{}}) }};
  window.parent.postMessage(payload, "*");
  nativeFetch("../viewer-state", {{ method: "POST", headers: {{ "Content-Type": "application/json" }}, body: JSON.stringify(payload) }}).catch(() => {{}});
}};
const peers = new Set();
let timer = 0;
let frames = 0;
let progress = 0;
let started = false;
let stalled = false;
let stalledAt = 0;
let checking = false;
const check = async () => {{
  for (const peer of peers) if (peer.connectionState === "closed") peers.delete(peer);
  if (!peers.size) {{
    clearInterval(timer);
    timer = 0;
    return;
  }}
  if (checking) return;
  checking = true;
  let decoded = 0;
  let video = false;
  let connected = false;
  for (const peer of peers) {{
    if (peer.connectionState === "connected") connected = true;
    const stats = await peer.getStats().catch(() => null);
    stats?.forEach((entry) => {{
      if (entry.type !== "inbound-rtp" || entry.kind !== "video") return;
      video = true;
      decoded += entry.framesDecoded ?? 0;
    }});
  }}
  checking = false;
  const now = Date.now();
  if (decoded > frames) started = true;
  if (decoded > frames || !video || !connected || document.visibilityState !== "visible") progress = now;
  frames = decoded;
  if (stalled) {{
    stalledAt = Math.min(stalledAt, decoded);
    if (decoded - stalledAt >= {recovered_frames}) {{
      stalled = false;
      report("connected");
    }}
    return;
  }}
  if (moonlightFailed || now - progress < (started ? {stall_ms} : {first_frame_ms})) return;
  stalled = true;
  stalledAt = decoded;
  let lower = false;
  if (!phone && !lowered) {{
    try {{
      localStorage.setItem(QUALITY_KEY, String(now + {lower_quality_ms}));
      lower = true;
    }} catch {{}}
  }}
  const noPicture = !started && {switches_encoder};
  report("error", noPicture ? {no_picture} : lower ? {too_slow_lowered} : {too_slow}, noPicture);
}};
if (sessionId && window.RTCPeerConnection) {{
  const Native = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends Native {{
    constructor(...args) {{
      super(...args);
      peers.add(this);
      progress = Date.now();
      if (!timer) timer = setInterval(() => void check(), 1000);
    }}
  }};
}}
}}
"#,
        quality_key = text(&format!("codebot-remote-quality:{server_id}")),
        lower_quality = jsjson::stringify(&json!({ "bitrate": LOWER_BITRATE, "fps": LOWER_FPS })),
        recovered_frames = RECOVERED_FRAMES,
        stall_ms = STALL_MS,
        first_frame_ms = FIRST_FRAME_MS,
        lower_quality_ms = LOWER_QUALITY_MS,
        switches_encoder = switches_encoder,
        no_picture = text(TEXT_NO_PICTURE),
        too_slow_lowered = text(TEXT_TOO_SLOW_LOWERED),
        too_slow = text(TEXT_TOO_SLOW),
    )
}
