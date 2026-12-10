// The hidden Team WebRTC page in Tauri (Electron: `team-webrtc.html` with the preload `src/preload/team-webrtc.ts`).
//
// The page code `src/renderer/src/features/team/team-webrtc.ts` is unchanged: it waits for a `MessagePort` that comes
// with the window message "codebot-team-webrtc-port". Electron's preload gets that port from the main process. Here
// this file makes a `MessageChannel`, gives the page one port, and joins the other port to the shell
// (crates/tauri-shell/src/team_webrtc.rs):
//
// - shell -> page: a Tauri channel that the command `team_webrtc_port` opens; each message is one frame;
// - page -> shell: the command `team_webrtc_post` with the frame as the raw request body.
//
// The frames: `team-webrtc-frames.ts`.
import "../../../../src/renderer/src/features/team/team-webrtc";
import type { TauriGlobal } from "./tauri-global";
import { decodeFrame, encodeFrame } from "./team-webrtc-frames";

const PORT_MESSAGE = "codebot-team-webrtc-port";

/** Tauri's globals as far as this page uses them (`app.withGlobalTauri`). */
type PageTauri = {
  core: Pick<TauriGlobal["core"], "invoke"> & { Channel: NonNullable<TauriGlobal["core"]["Channel"]> };
};

/** Joins a new channel's `port1` to the shell and hands `port2` to the page code. */
export async function connectPage(tauri: PageTauri, target: Window): Promise<void> {
  const { port1, port2 } = new MessageChannel();
  let sequence = 0;
  port1.onmessage = (event: MessageEvent) => {
    const frame = encodeFrame(event.data, sequence);
    sequence += 1;
    // A failed post means the shell dropped the page; the bridge's liveness check then stops it.
    void tauri.core.invoke("team_webrtc_post", frame).catch(() => undefined);
  };
  port1.start();
  const channel = new tauri.core.Channel();
  channel.onmessage = (message) => {
    if (!(message instanceof ArrayBuffer)) return;
    const decoded = decodeFrame(message);
    if (!decoded) return;
    const transfer = decoded.data instanceof ArrayBuffer ? [decoded.data] : [];
    port1.postMessage(decoded, transfer);
  };
  await tauri.core.invoke("team_webrtc_port", { channel });
  target.postMessage(PORT_MESSAGE, "*", [port2]);
}

const tauri = typeof window === "undefined" ? undefined : window.__TAURI__;
const Channel = tauri?.core.Channel;
if (tauri && Channel) void connectPage({ core: { invoke: tauri.core.invoke, Channel } }, window);
