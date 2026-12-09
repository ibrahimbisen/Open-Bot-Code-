import { sourceText } from "@codebot/i18n/source";

export const REMOTE_DESKTOP_QUALITY_PARAM = "codebotQuality";
export const REMOTE_DESKTOP_STREAM_QUALITIES = ["auto", "high", "balanced", "low"] as const;

const STALL_MS = 20_000;
const FIRST_FRAME_MS = 60_000;
const RECOVERED_FRAMES = 30;
const LOWER_QUALITY_MS = 24 * 60 * 60 * 1000;

const STREAM_LIMITS = {
  maxPixels: 3840 * 2160,
  maxEdge: 4096,
  viewFloorEdge: 1920,
  balancedEdge: 1920,
  lowEdge: 1280,
  bitsPerPixel: 0.12,
  minBitrate: 6_000,
  maxBitrate: 50_000,
  balancedBitrate: 10_000,
  lowBitrate: 3_000,
  floorBitrate: 1_500,
  reducedBitrate: 4_000,
};

const AUTO_TIMING = {
  badTicks: 3,
  graceMs: 2_000,
  firstFrameMs: 10_000,
  holdMs: 45_000,
  maxHoldMs: 10 * 60 * 1000,
  failedRaiseMs: 60_000,
  settledRaiseMs: 5 * 60 * 1000,
  idleMs: 5_000,
};

const AUTO_SIGNALS = {
  minPackets: 30,
  badLoss: 0.05,
  severeLoss: 0.15,
  goodLoss: 0.01,
  freezeSeconds: 0.5,
  pliBurst: 2,
  badRttSeconds: 0.25,
  rttFactor: 3,
  goodRttMarginSeconds: 0.1,
  goodFrameShare: 0.4,
  goodShare: 0.8,
};

export interface RemoteDesktopStreamPixels {
  width: number;
  height: number;
}

export function remoteDesktopStreamWatchScript(
  serverId: string,
  switchesEncoder: boolean,
  nativePixels: RemoteDesktopStreamPixels | null = null,
): string {
  const tooSlowLowered = sourceText("error.remote.streamTooSlowLowerQuality");
  const tooSlow = sourceText("error.remote.streamTooSlow");
  const noPictureText = sourceText("error.remote.noPictureSwitchEncoder");
  const native =
    nativePixels && nativePixels.width > 0 && nativePixels.height > 0
      ? { width: Math.round(nativePixels.width), height: Math.round(nativePixels.height) }
      : { width: 1920, height: 1080 };
  return `{
const QUALITY_KEY = ${JSON.stringify(`codebot-remote-quality:${serverId}`)};
const AUTO_KEY = ${JSON.stringify(`codebot-remote-auto:${serverId}`)};
const MODES = ${JSON.stringify(REMOTE_DESKTOP_STREAM_QUALITIES)};
const QUALITY_PARAM = ${JSON.stringify(REMOTE_DESKTOP_QUALITY_PARAM)};
const NATIVE = ${JSON.stringify(native)};
const LIMITS = ${JSON.stringify(STREAM_LIMITS)};
const TIMING = ${JSON.stringify(AUTO_TIMING)};
const SIGNALS = ${JSON.stringify(AUTO_SIGNALS)};
const sessionId = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
const phone = "__codebotRemote" in window;
const requestedMode = new URLSearchParams(location.search).get(QUALITY_PARAM);
const mode = MODES.includes(requestedMode) ? requestedMode : "auto";
const even = (value) => Math.max(2, Math.round(value / 2) * 2);
const sizeFor = (edge) => {
  const longest = Math.max(NATIVE.width, NATIVE.height);
  const ratio = Math.max(1, window.devicePixelRatio || 1);
  const viewWidth = (window.innerWidth || NATIVE.width) * ratio;
  const viewHeight = (window.innerHeight || NATIVE.height) * ratio;
  const viewScale = Math.max(Math.min(viewWidth / NATIVE.width, viewHeight / NATIVE.height), LIMITS.viewFloorEdge / longest);
  let scale = Math.min(1, Math.sqrt(LIMITS.maxPixels / (NATIVE.width * NATIVE.height)), LIMITS.maxEdge / longest, viewScale);
  if (edge) scale = Math.min(scale, edge / longest);
  return { width: even(NATIVE.width * scale), height: even(NATIVE.height * scale) };
};
const bitrateFor = (size, fps) => Math.min(LIMITS.maxBitrate, Math.max(LIMITS.minBitrate, Math.round((size.width * size.height * fps * LIMITS.bitsPerPixel) / 500_000) * 500));
const top = sizeFor(0);
const topBitrate = bitrateFor(top, 60);
const PRESETS = {
  high: { size: top, fps: 60, bitrate: topBitrate },
  balanced: { size: sizeFor(LIMITS.balancedEdge), fps: 60, bitrate: Math.min(topBitrate, LIMITS.balancedBitrate) },
  low: { size: sizeFor(LIMITS.lowEdge), fps: 30, bitrate: LIMITS.lowBitrate },
};
const ladder = [];
for (const step of [
  PRESETS.high,
  { size: top, fps: 60, bitrate: Math.max(LIMITS.minBitrate, Math.round(topBitrate / 1000) * 500) },
  { size: top, fps: 30, bitrate: Math.max(LIMITS.reducedBitrate, Math.round(topBitrate / 2000) * 500) },
  { size: sizeFor(LIMITS.balancedEdge), fps: 30, bitrate: LIMITS.reducedBitrate },
  PRESETS.low,
  { size: sizeFor(LIMITS.lowEdge), fps: 30, bitrate: LIMITS.floorBitrate },
]) {
  const previous = ladder[ladder.length - 1];
  const bitrate = previous ? Math.min(previous.bitrate, step.bitrate) : step.bitrate;
  if (previous && previous.size.width === step.size.width && previous.size.height === step.size.height && previous.fps === step.fps && previous.bitrate === bitrate) continue;
  ladder.push({ size: step.size, fps: step.fps, bitrate });
}
const bottom = ladder.length - 1;
const lowLevel = Math.max(0, ladder.findIndex((step) => step.bitrate <= LIMITS.lowBitrate));
let lowered = false;
let auto = { level: 0, holdMs: TIMING.holdMs, raisedAt: 0 };
if (!phone) {
  try {
    const until = Number(localStorage.getItem(QUALITY_KEY));
    lowered = until > Date.now();
    if (until && !lowered) localStorage.removeItem(QUALITY_KEY);
  } catch {}
  try {
    const saved = JSON.parse(sessionStorage.getItem(AUTO_KEY) || "null");
    if (saved && saved.mode === mode && Number.isInteger(saved.level)) {
      auto = {
        level: Math.min(bottom, Math.max(0, saved.level)),
        holdMs: Math.min(TIMING.maxHoldMs, Math.max(TIMING.holdMs, Number(saved.holdMs) || TIMING.holdMs)),
        raisedAt: Number(saved.raisedAt) || 0,
      };
    } else if (lowered) auto.level = lowLevel;
  } catch {}
}
const current = mode === "auto" ? ladder[auto.level] : PRESETS[mode];
if (!phone) {
  try {
    const settings = JSON.parse(localStorage.getItem("mlSettings") || "{}");
    Object.assign(settings, { bitrate: current.bitrate, fps: current.fps, videoSize: "custom", videoSizeCustom: current.size });
    localStorage.setItem("mlSettings", JSON.stringify(settings));
  } catch {}
}
const saveAuto = (next) => {
  try {
    sessionStorage.setItem(AUTO_KEY, JSON.stringify(Object.assign({ mode }, next)));
  } catch {}
};
const announce = (change) => {
  if (phone || !sessionId) return;
  window.parent.postMessage({ source: "codebot-moonlight", type: "stream-quality", sessionId, mode, width: current.size.width, height: current.size.height, fps: current.fps, bitrate: current.bitrate, ...(change ? { change } : {}) }, "*");
};
let reconnecting = false;
const reconnect = (change, url) => {
  if (reconnecting) return;
  reconnecting = true;
  announce(change);
  if (url) location.replace(url);
  else location.reload();
};
const nativeFetch = window.fetch.bind(window);
let moonlightFailed = false;
window.fetch = (input, init) => {
  try {
    if (typeof input === "string" && input.endsWith("/viewer-state") && JSON.parse(init?.body ?? "{}").state === "error") moonlightFailed = true;
  } catch {}
  return nativeFetch(input, init);
};
const report = (state, message, noPicture) => {
  const payload = { source: "codebot-moonlight", type: "viewer-state", sessionId, state, ...(message ? { message } : {}), ...(noPicture ? { noPicture: true } : {}) };
  window.parent.postMessage(payload, "*");
  nativeFetch("../viewer-state", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload) }).catch(() => {});
};
let lastInputAt = Date.now();
if (!phone) {
  for (const type of ["keydown", "pointerdown", "pointermove", "wheel"]) addEventListener(type, () => { lastInputAt = Date.now(); }, { capture: true, passive: true });
  addEventListener("message", (event) => {
    const data = event.data;
    if (event.source !== window.parent || !data || data.source !== "codebot" || data.type !== "stream-quality") return;
    if (!MODES.includes(data.mode) || data.mode === mode) return;
    try {
      sessionStorage.removeItem(AUTO_KEY);
    } catch {}
    const url = new URL(location.href);
    url.searchParams.set(QUALITY_PARAM, data.mode);
    reconnect("mode", url.href);
  });
  announce();
}
const lower = (steps, now) => {
  const failedRaise = auto.raisedAt && now - auto.raisedAt < TIMING.failedRaiseMs;
  saveAuto({ level: Math.min(bottom, auto.level + steps), holdMs: failedRaise ? Math.min(TIMING.maxHoldMs, auto.holdMs * 2) : auto.holdMs, raisedAt: 0 });
  reconnect("lower");
};
const raise = (now) => {
  const settled = !auto.raisedAt || now - auto.raisedAt > TIMING.settledRaiseMs;
  saveAuto({ level: auto.level - 1, holdMs: settled ? TIMING.holdMs : auto.holdMs, raisedAt: now });
  reconnect("raise");
};
const peers = new Set();
let timer = 0;
let frames = 0;
let progress = 0;
let started = false;
let startedAt = 0;
let stalled = false;
let stalledAt = 0;
let checking = false;
let previous = null;
let baseRtt = 0;
let badTicks = [];
let healthySince = 0;
let healthyTicks = 0;
let goodTicks = 0;
const read = async () => {
  const sample = { decoded: 0, received: 0, lost: 0, freeze: 0, pli: 0, rtt: 0, video: false, connected: false };
  for (const peer of peers) {
    if (peer.connectionState === "connected") sample.connected = true;
    const stats = await peer.getStats().catch(() => null);
    if (!stats) continue;
    let pairId = "";
    stats.forEach((entry) => {
      if (entry.type === "transport" && entry.selectedCandidatePairId) pairId = entry.selectedCandidatePairId;
    });
    stats.forEach((entry) => {
      if (entry.type === "candidate-pair" && (pairId ? entry.id === pairId : entry.nominated && entry.state === "succeeded")) sample.rtt = Math.max(sample.rtt, entry.currentRoundTripTime ?? 0);
      if (entry.type !== "inbound-rtp" || entry.kind !== "video") return;
      sample.video = true;
      sample.decoded += entry.framesDecoded ?? 0;
      sample.received += entry.packetsReceived ?? 0;
      sample.lost += Math.max(0, entry.packetsLost ?? 0);
      sample.freeze += entry.totalFreezesDuration ?? 0;
      sample.pli += entry.pliCount ?? 0;
    });
  }
  return sample;
};
const judge = (sample, delta) => {
  const expected = delta.received + delta.lost;
  const loss = expected >= SIGNALS.minPackets ? delta.lost / expected : 0;
  if (sample.rtt > 0) baseRtt = baseRtt ? Math.min(baseRtt, sample.rtt) : sample.rtt;
  const laggy = sample.rtt > Math.max(SIGNALS.badRttSeconds, baseRtt * SIGNALS.rttFactor);
  const noFrames = delta.decoded === 0;
  const bad = noFrames || loss > SIGNALS.badLoss || delta.freeze >= SIGNALS.freezeSeconds || delta.pli >= SIGNALS.pliBurst || laggy;
  const severe = (noFrames && (delta.received > 0 || delta.lost > 0)) || loss > SIGNALS.severeLoss;
  const good = !bad && delta.decoded >= current.fps * SIGNALS.goodFrameShare && loss < SIGNALS.goodLoss && delta.freeze === 0 && (!sample.rtt || sample.rtt <= baseRtt + SIGNALS.goodRttMarginSeconds);
  return { bad, severe, good };
};
const adapt = (sample, delta, now) => {
  if (!started) {
    if (auto.level < lowLevel && now - progress >= TIMING.firstFrameMs && delta.received + delta.lost > 0) {
      saveAuto({ level: lowLevel, holdMs: auto.holdMs, raisedAt: 0 });
      reconnect("lower");
    }
    return;
  }
  const tick = judge(sample, delta);
  badTicks = [...badTicks, tick].slice(-TIMING.badTicks);
  if (tick.bad) {
    healthySince = 0;
    healthyTicks = 0;
    goodTicks = 0;
  } else {
    if (!healthySince) healthySince = now;
    healthyTicks += 1;
    if (tick.good) goodTicks += 1;
  }
  if (auto.level < bottom && now - startedAt >= TIMING.graceMs && badTicks.length === TIMING.badTicks && badTicks.every((entry) => entry.bad)) {
    lower(badTicks.filter((entry) => entry.severe).length >= 2 ? 2 : 1, now);
    return;
  }
  if (auto.level > 0 && healthySince && now - healthySince >= auto.holdMs && goodTicks >= healthyTicks * SIGNALS.goodShare && now - lastInputAt >= TIMING.idleMs) raise(now);
};
const check = async () => {
  for (const peer of peers) if (peer.connectionState === "closed") peers.delete(peer);
  if (!peers.size) {
    clearInterval(timer);
    timer = 0;
    return;
  }
  if (checking || reconnecting) return;
  checking = true;
  const sample = await read();
  checking = false;
  if (reconnecting) return;
  const now = Date.now();
  const active = sample.video && sample.connected && document.visibilityState === "visible";
  const delta = previous && active ? { decoded: sample.decoded - previous.decoded, received: sample.received - previous.received, lost: sample.lost - previous.lost, freeze: sample.freeze - previous.freeze, pli: sample.pli - previous.pli } : null;
  previous = active ? sample : null;
  if (sample.decoded > frames && !started) {
    started = true;
    startedAt = now;
  }
  if (sample.decoded > frames || !active) progress = now;
  frames = sample.decoded;
  if (stalled) {
    stalledAt = Math.min(stalledAt, sample.decoded);
    if (sample.decoded - stalledAt >= ${RECOVERED_FRAMES}) {
      stalled = false;
      report("connected");
    }
    return;
  }
  if (!phone && mode === "auto" && delta && !moonlightFailed) {
    adapt(sample, delta, now);
    if (reconnecting) return;
  }
  if (moonlightFailed || now - progress < (started ? ${STALL_MS} : ${FIRST_FRAME_MS})) return;
  stalled = true;
  stalledAt = sample.decoded;
  let lowerNext = false;
  if (!phone && !lowered && mode === "auto" && auto.level < lowLevel) {
    try {
      localStorage.setItem(QUALITY_KEY, String(now + ${LOWER_QUALITY_MS}));
      sessionStorage.removeItem(AUTO_KEY);
      lowerNext = true;
    } catch {}
  }
  const noPicture = !started && ${switchesEncoder};
  report("error", noPicture ? ${JSON.stringify(noPictureText)} : lowerNext ? ${JSON.stringify(tooSlowLowered)} : ${JSON.stringify(tooSlow)}, noPicture);
};
if (sessionId && window.RTCPeerConnection) {
  const Native = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends Native {
    constructor(...args) {
      super(...args);
      peers.add(this);
      progress = Date.now();
      if (!timer) timer = setInterval(() => void check(), 1000);
    }
  };
}
}
`;
}
