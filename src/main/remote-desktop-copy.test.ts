import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { acceptablePng, pngSize, RemoteDesktopClipboardWatch, retryClipboard } from "./remote-desktop-copy";

function png(width: number, height: number, extra = 0): Buffer {
  const header = Buffer.alloc(33 + extra);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(header);
  header.writeUInt32BE(13, 8);
  header.write("IHDR", 12, "latin1");
  header.writeUInt32BE(width, 16);
  header.writeUInt32BE(height, 20);
  return header;
}

describe("png checks", () => {
  it("reads the size and refuses other bytes", () => {
    expect(pngSize(png(10, 20))).toEqual({ width: 10, height: 20 });
    expect(pngSize(Buffer.from("not a png at all, just text........"))).toBeNull();
    expect(acceptablePng(png(100, 100))).toBe(true);
    expect(acceptablePng(png(8193, 10))).toBe(false);
    expect(acceptablePng(png(0, 10))).toBe(false);
    expect(acceptablePng(png(10, 10, 20 * 1024 * 1024))).toBe(false);
  });
});

describe("retryClipboard", () => {
  it("tries 3 times, then gives up", async () => {
    let calls = 0;
    await expect(
      retryClipboard(
        () => {
          calls += 1;
          throw new Error("locked");
        },
        { delayMs: 1 },
      ),
    ).rejects.toThrow("locked");
    expect(calls).toBe(3);
    let flaky = 0;
    expect(
      await retryClipboard(
        () => {
          flaky += 1;
          if (flaky < 3) throw new Error("locked");
          return "ok";
        },
        { delayMs: 1 },
      ),
    ).toBe("ok");
  });
});

describe("RemoteDesktopClipboardWatch images", () => {
  function setup() {
    const host: { text: string; image: Buffer | null; textReadsFailing: number; reads: number } = {
      text: "",
      image: null,
      textReadsFailing: 0,
      reads: 0,
    };
    const watch = new RemoteDesktopClipboardWatch(
      async () => {
        host.reads += 1;
        if (host.textReadsFailing > 0) {
          host.textReadsFailing -= 1;
          throw new Error("locked");
        }
        return host.text;
      },
      1024,
      { readImage: async () => host.image, imageEvery: 1 },
    );
    return { host, watch };
  }

  it("offers a new image once, never the image from before the session", async () => {
    const { host, watch } = setup();
    host.image = png(4, 4, 10);
    watch.start();
    await vi.waitFor(() => expect(host.reads).toBeGreaterThan(1));
    const baseline = watch.current();
    expect(baseline).toEqual({ version: 0 });
    host.image = png(5, 5, 10);
    const change = await Effect.runPromise(watch.waitForChange(0, 2_000));
    expect(change?.image?.bytes).toBe(host.image.length);
    expect(watch.image(change?.version ?? -1)?.equals(host.image)).toBe(true);
    expect(await Effect.runPromise(watch.waitForChange(change?.version ?? 0, 1_200))).toBeNull();
    watch.stop();
  });

  it("does not send an image back that the viewer pasted", async () => {
    const { host, watch } = setup();
    watch.start();
    await vi.waitFor(() => expect(host.reads).toBeGreaterThan(1));
    const pasted = png(6, 6, 10);
    await Effect.runPromise(
      watch.writeImage(pasted, (bytes) => {
        host.image = bytes;
      }),
    );
    expect(await Effect.runPromise(watch.waitForChange(0, 1_200))).toBeNull();
    watch.stop();
  });

  it("reads text through a locked clipboard", async () => {
    const { host, watch } = setup();
    watch.start();
    await vi.waitFor(() => expect(host.reads).toBeGreaterThan(1));
    host.textReadsFailing = 2;
    host.text = "hello";
    const change = await Effect.runPromise(watch.waitForChange(0, 2_000));
    expect(change?.text).toBe("hello");
    watch.stop();
  });
});
