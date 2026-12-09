import type { RemoteViewerPermissions } from "@codebot/contracts/ipc";
import { type RemoteViewerParents, remoteViewerParentTest } from "./remote-desktop-viewer-parents";

export const REMOTE_RECORDING_LIMIT_BYTES = 512 * 1024 * 1024;

const INPUT_EVENTS = [
  "keydown",
  "keyup",
  "keypress",
  "mousedown",
  "mouseup",
  "mousemove",
  "pointerdown",
  "pointerup",
  "pointermove",
  "wheel",
  "click",
  "dblclick",
  "contextmenu",
  "touchstart",
  "touchmove",
  "touchend",
];

export function remoteDesktopViewerActionsScript(
  permissions: RemoteViewerPermissions,
  hostPlatform: "darwin" | "win32" | "linux",
  parents: RemoteViewerParents,
): string {
  return `{
const ACTIONS_PARENT = ${remoteViewerParentTest(parents)};
const PERMISSIONS = ${JSON.stringify(permissions)};
const HOST_PLATFORM = ${JSON.stringify(hostPlatform)};
const INPUT_EVENTS = ${JSON.stringify(INPUT_EVENTS)};
const RECORDING_LIMIT = ${REMOTE_RECORDING_LIMIT_BYTES};
const MIME_TYPES = ["video/webm;codecs=vp9,opus", "video/webm;codecs=vp8,opus", "video/webm;codecs=vp9", "video/webm;codecs=vp8", "video/webm"];
const actionsSessionId = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
if (actionsSessionId && !("__codebotRemote" in window)) {
  let actionsOwner = null;
  const post = (message) => {
    if (actionsOwner) window.parent.postMessage({ source: "codebot-moonlight", sessionId: actionsSessionId, ...message }, actionsOwner);
  };
  if (!PERMISSIONS.control) {
    const block = (event) => {
      if (!event.isTrusted) return;
      event.stopImmediatePropagation();
      event.preventDefault();
    };
    for (const type of INPUT_EVENTS) addEventListener(type, block, { capture: true, passive: false });
  }
  const announce = () => window.parent.postMessage({ source: "codebot-moonlight", sessionId: actionsSessionId, type: "viewer-permissions", permissions: PERMISSIONS, hostPlatform: HOST_PLATFORM }, "*");
  const press = (type, code) => document.dispatchEvent(new KeyboardEvent(type, { code, key: code === "Delete" ? "Delete" : code.replace(/(Left|Right)$/, ""), ctrlKey: true, altKey: true, bubbles: true, cancelable: true }));
  const sendPower = async (action) => {
    let ok = false;
    let status = 0;
    if (PERMISSIONS.powerActions) {
      const response = await fetch("codebot-power", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ action }) }).catch(() => null);
      ok = response?.ok === true;
      status = response?.status ?? 0;
    }
    post({ type: "remote-action-result", action, ok, status });
  };
  const sendCtrlAltDel = () => {
    const ok = PERMISSIONS.control && HOST_PLATFORM === "win32";
    if (ok) {
      const codes = ["ControlLeft", "AltLeft", "Delete"];
      for (const code of codes) press("keydown", code);
      for (const code of codes.reverse()) press("keyup", code);
    }
    post({ type: "remote-action-result", action: "ctrl-alt-del", ok, status: ok ? 200 : 403 });
  };
  let recorder = null;
  let chunks = [];
  let recordedBytes = 0;
  let startedAt = 0;
  const recordingState = (state, extra) => post({ type: "recording-state", state, ...extra });
  const finishRecording = (reason) => {
    const finished = chunks;
    const mimeType = recorder?.mimeType || "video/webm";
    const durationMs = Date.now() - startedAt;
    chunks = [];
    recordedBytes = 0;
    recorder = null;
    if (finished.length === 0) return recordingState("failed");
    post({ type: "recording-file", blob: new Blob(finished, { type: mimeType }), mimeType, durationMs, reason });
    recordingState("stopped");
  };
  const startRecording = () => {
    if (recorder) return;
    const video = document.querySelector("video");
    const stream = video?.srcObject instanceof MediaStream ? video.srcObject : video?.captureStream?.();
    if (!stream || stream.getVideoTracks().length === 0 || !window.MediaRecorder) return recordingState("failed");
    const mimeType = MIME_TYPES.find((type) => MediaRecorder.isTypeSupported(type));
    try {
      recorder = new MediaRecorder(stream, mimeType ? { mimeType, videoBitsPerSecond: 6_000_000 } : { videoBitsPerSecond: 6_000_000 });
    } catch {
      recorder = null;
      return recordingState("failed");
    }
    const active = recorder;
    let reason = "stopped";
    active.ondataavailable = (event) => {
      if (event.data.size === 0) return;
      chunks.push(event.data);
      recordedBytes += event.data.size;
      if (recordedBytes >= RECORDING_LIMIT && active.state === "recording") {
        reason = "limit";
        active.stop();
      }
    };
    active.onstop = () => finishRecording(reason);
    active.onerror = () => {
      chunks = [];
      recorder = null;
      recordingState("failed");
    };
    chunks = [];
    recordedBytes = 0;
    startedAt = Date.now();
    active.start(1000);
    recordingState("started");
  };
  const stopRecording = () => {
    if (recorder && recorder.state === "recording") recorder.stop();
  };
  addEventListener("pagehide", stopRecording);
  addEventListener("message", (event) => {
    const data = event.data;
    if (event.source !== window.parent || !data || data.source !== "codebot" || !ACTIONS_PARENT(event.origin)) return;
    actionsOwner = event.origin;
    if (data.type === "remote-hello") announce();
    else if (data.type === "remote-action" && (data.action === "lock" || data.action === "restart")) void sendPower(data.action);
    else if (data.type === "remote-action" && data.action === "ctrl-alt-del") sendCtrlAltDel();
    else if (data.type === "remote-recording") {
      if (data.action === "start") startRecording();
      else if (data.action === "stop") stopRecording();
    }
  });
  announce();
}
}
`;
}
