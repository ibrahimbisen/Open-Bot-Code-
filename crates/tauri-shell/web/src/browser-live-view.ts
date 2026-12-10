// The live view of the agents' browser in a Tauri page: the shell sends `browser:live-view-event` to each page on the
// page's own Tauri channel (command `browser_frames`, crates/tauri-shell/src/browser.rs), so a frame's JPEG comes as
// bytes (the preload wants `image: Uint8Array`) and in order with the other live view events.
//
// A message: `CBF1`, the header length (u32, little-endian), the header (JSON), then the frame's bytes (none for the other
// events). The header of a frame is `{type: "frame", tabId, sequence, width, height}`; any other header is the event.

import { type DynamicRecord, isDynamicRecord } from "../../../../packages/contracts/src/runtime-values";

/** `IPC_ENDPOINTS.browser.liveViewEvent`. */
export const LIVE_VIEW_EVENT = "browser:live-view-event";
/** `IPC_ENDPOINTS.browser.startLiveView`: its call waits until the page's channel is open. */
export const START_LIVE_VIEW = "browser:start-live-view";

const MAGIC = [0x43, 0x42, 0x46, 0x31];
const HEADER_START = 8;

/** The event of one message (the preload's `decodeBrowserLiveViewEvent` checks it), or `null` for other bytes. */
export function decodeLiveViewMessage(data: ArrayBuffer): DynamicRecord | null {
  const bytes = new Uint8Array(data);
  if (bytes.length < HEADER_START || MAGIC.some((byte, index) => bytes[index] !== byte)) return null;
  const length = new DataView(data).getUint32(4, true);
  const end = HEADER_START + length;
  if (end > bytes.length) return null;
  let header: unknown;
  try {
    header = JSON.parse(new TextDecoder().decode(bytes.subarray(HEADER_START, end)));
  } catch {
    return null;
  }
  if (!isDynamicRecord(header)) return null;
  return header.type === "frame" ? { ...header, image: bytes.subarray(end) } : { ...header };
}

/** Tauri's `Channel` class as the global API has it (`app.withGlobalTauri`). */
export interface TauriChannel {
  onmessage: (message: unknown) => void;
}

export interface LiveViewTauri {
  core: {
    invoke: (cmd: string, args?: unknown) => Promise<unknown>;
    Channel?: new () => TauriChannel;
  };
}

/**
 * Opens the page's channel once (again after a failed open) and hands each event to `deliver`. Resolves when the
 * shell has the channel; a page without Tauri's `Channel` gets the events as app events from the shell.
 */
export function liveViewChannel(): (tauri: LiveViewTauri, deliver: (value: unknown) => void) => Promise<void> {
  let opened: Promise<void> | null = null;
  return (tauri, deliver) => {
    if (opened) return opened;
    const Channel = tauri.core.Channel;
    if (!Channel) return Promise.resolve();
    const channel = new Channel();
    channel.onmessage = (message) => {
      if (!(message instanceof ArrayBuffer)) return;
      const value = decodeLiveViewMessage(message);
      if (value !== null) deliver(value);
    };
    const open = tauri.core.invoke("browser_frames", { channel }).then(
      () => undefined,
      () => {
        opened = null;
      },
    );
    opened = open;
    return open;
  };
}
