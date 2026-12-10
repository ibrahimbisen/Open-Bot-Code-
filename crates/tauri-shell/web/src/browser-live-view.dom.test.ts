import { describe, expect, it, vi } from "vitest";
import { decodeBrowserLiveViewEvent } from "../../../../src/preload/browser-decoding";
import { decodeLiveViewMessage, liveViewChannel, type TauriChannel } from "./browser-live-view";

/** A message as `live_view_message` in crates/tauri-shell/src/browser.rs makes it. */
function message(header: unknown, image: number[] = []): ArrayBuffer {
  const head = new TextEncoder().encode(JSON.stringify(header));
  const bytes = new Uint8Array(8 + head.length + image.length);
  bytes.set([0x43, 0x42, 0x46, 0x31]);
  new DataView(bytes.buffer).setUint32(4, head.length, true);
  bytes.set(head, 8);
  bytes.set(image, 8 + head.length);
  return bytes.buffer;
}

describe("the live view channel of a Tauri page", () => {
  it("gives a frame its bytes as a Uint8Array, which the preload takes", () => {
    const event = decodeLiveViewMessage(
      message({ type: "frame", tabId: "t", sequence: 3, width: 800, height: 500 }, [255, 216, 255]),
    );
    const decoded = decodeBrowserLiveViewEvent(event);
    expect(decoded).toEqual({
      type: "frame",
      tabId: "t",
      sequence: 3,
      width: 800,
      height: 500,
      image: new Uint8Array([255, 216, 255]),
    });
  });

  it("gives the other events as the shell sent them", () => {
    const stopped = { type: "stopped", tabId: "t", reason: "The tab was closed." };
    expect(decodeLiveViewMessage(message(stopped))).toEqual(stopped);
    const dialog = { type: "dialog", tabId: "t", dialog: { id: "h-1", type: "alert", message: "Hi" } };
    expect(decodeBrowserLiveViewEvent(decodeLiveViewMessage(message(dialog)))).toEqual(dialog);
  });

  it("refuses bytes that are not a message", () => {
    expect(decodeLiveViewMessage(new Uint8Array([1, 2, 3]).buffer)).toBeNull();
    const wrong = new Uint8Array(message({ type: "stopped" }));
    wrong[0] = 0;
    expect(decodeLiveViewMessage(wrong.buffer)).toBeNull();
    const short = new Uint8Array(message({ type: "stopped" })).slice(0, 10);
    expect(decodeLiveViewMessage(short.buffer)).toBeNull();
  });

  it("opens the channel once and delivers its events", async () => {
    const channels: TauriChannel[] = [];
    class Channel implements TauriChannel {
      onmessage: (message: unknown) => void = () => undefined;
      constructor() {
        channels.push(this);
      }
    }
    const invoke = vi.fn(() => Promise.resolve(null));
    const delivered: unknown[] = [];
    const open = liveViewChannel();
    await open({ core: { invoke, Channel } }, (value) => delivered.push(value));
    await open({ core: { invoke, Channel } }, (value) => delivered.push(value));
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("browser_frames", { channel: channels[0] });
    channels[0]?.onmessage(message({ type: "copyTooLarge", tabId: "t" }));
    channels[0]?.onmessage("not bytes");
    expect(delivered).toEqual([{ type: "copyTooLarge", tabId: "t" }]);
  });

  it("opens it again after a failed open", async () => {
    class Channel implements TauriChannel {
      onmessage: (message: unknown) => void = () => undefined;
    }
    const invoke = vi.fn().mockRejectedValueOnce("not ready").mockResolvedValue(null);
    const open = liveViewChannel();
    await open({ core: { invoke, Channel } }, () => undefined);
    await open({ core: { invoke, Channel } }, () => undefined);
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});
