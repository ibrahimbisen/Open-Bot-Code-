import { type DynamicRecord, isDynamicRecord } from "@codebot/contracts/runtime-values";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { VelmConnection, VelmTheme } from "./velm-embed-protocol";
import { connectVelmFrame, type VelmFrameListener } from "./velm-frame";

const connection: VelmConnection = { apiBase: "http://127.0.0.1:41234", token: "a".repeat(64) };
const theme: VelmTheme = { mode: "dark", colors: { canvas: "#1a1a1a" }, font: null };

interface FakeChild {
  readonly frame: HTMLIFrameElement;
  readonly window: Window;
  readonly received: unknown[];
  readonly say: (data: unknown, options?: { origin?: string; source?: Window | null }) => void;
  readonly answer: (type: string, reply: (data: DynamicRecord) => unknown) => void;
}

function fakeChild(): FakeChild {
  const frame = document.createElement("iframe");
  frame.src = "/velm/boards.html?embed=1";
  document.body.append(frame);
  const child = frame.contentWindow;
  if (!child) throw new Error("The test frame has no window.");
  const received: unknown[] = [];
  child.addEventListener("message", (event) => {
    received.push(event.data);
  });
  const say = (data: unknown, options: { origin?: string; source?: Window | null } = {}) => {
    const source = options.source === undefined ? child : options.source;
    window.dispatchEvent(
      new MessageEvent("message", { data, origin: options.origin ?? window.location.origin, source }),
    );
  };
  const answer = (type: string, reply: (data: DynamicRecord) => unknown) => {
    child.addEventListener("message", (event: MessageEvent<unknown>) => {
      const data = event.data;
      if (isDynamicRecord(data) && data.type === type) say(reply(data));
    });
  };
  return { frame, window: child, received, say, answer };
}

function listener() {
  return {
    hello: vi.fn(),
    ready: vi.fn(),
    state: vi.fn(),
    error: vi.fn(),
    openLink: vi.fn(),
  } satisfies VelmFrameListener;
}

afterEach(() => {
  document.body.replaceChildren();
});

describe("the Velm frame handshake", () => {
  it("answers hello with the key, only inside the frame", async () => {
    const child = fakeChild();
    const events = listener();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...events,
      hello: (supported) => {
        events.hello(supported);
        bridge.init(connection, theme);
      },
    });

    child.say({ type: "velm:hello", protocol: 1, page: "library", board: null });

    expect(events.hello).toHaveBeenCalledWith(true);
    await vi.waitFor(() =>
      expect(child.received).toContainEqual({
        type: "velm:init",
        protocol: 1,
        token: connection.token,
        apiBase: connection.apiBase,
        theme: "dark",
        colors: { canvas: "#1a1a1a" },
      }),
    );
    bridge.stop();
  });

  it("never posts the key to another origin", async () => {
    const child = fakeChild();
    const stranger = connectVelmFrame(() => child.frame.contentWindow, "http://127.0.0.1:41234", listener());
    const own = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    stranger.init(connection, theme);
    own.openBoard("after");

    await vi.waitFor(() => expect(child.received).toHaveLength(1));
    expect(child.received).toEqual([{ type: "velm:open-board", protocol: 1, id: "after" }]);
    stranger.stop();
    own.stop();
  });

  it("reads only the frame's own window on the own origin", () => {
    const child = fakeChild();
    const other = fakeChild();
    const events = listener();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, events);
    const ready = { type: "velm:ready", protocol: 1, page: "library" };

    child.say(ready, { source: window });
    child.say(ready, { source: other.window });
    child.say(ready, { source: null });
    child.say(ready, { origin: "http://127.0.0.1:41234" });
    child.say(ready, { origin: "null" });
    child.say({ ...ready, protocol: 2 });
    expect(events.ready).not.toHaveBeenCalled();

    child.say(ready);
    expect(events.ready).toHaveBeenCalledTimes(1);

    bridge.stop();
    child.say(ready);
    expect(events.ready).toHaveBeenCalledTimes(1);
  });

  it("passes on state, errors and links in their checked form", () => {
    const child = fakeChild();
    const events = listener();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, events);

    child.say({
      type: "velm:state",
      protocol: 1,
      page: "board",
      board: { id: "b1", title: "Plan" },
      tabs: [],
      unsaved: true,
    });
    child.say({ type: "velm:error", protocol: 1, code: "unauthorized", message: "401" });
    child.say({ type: "velm:error", protocol: 1, code: "no-webgpu", message: "none", fatal: false });
    child.say({ type: "velm:open-link", protocol: 1, url: "javascript:alert(1)" });
    child.say({ type: "velm:open-link", protocol: 1, url: "https://example.com/page" });

    expect(events.state).toHaveBeenCalledWith({ id: "b1", title: "Plan" }, true);
    expect(events.error).toHaveBeenNthCalledWith(1, { code: "unauthorized", message: "401", fatal: true });
    expect(events.error).toHaveBeenNthCalledWith(2, { code: "no-webgpu", message: "none", fatal: false });
    expect(events.openLink).toHaveBeenCalledTimes(1);
    expect(events.openLink).toHaveBeenCalledWith("https://example.com/page");
    bridge.stop();
  });

  it("forwards theme and visibility changes", async () => {
    const child = fakeChild();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    bridge.setTheme({ mode: "light", colors: { accent: "#007cf7" }, font: "Inter, sans-serif" });
    bridge.setVisible(false);

    await vi.waitFor(() =>
      expect(child.received).toEqual([
        {
          type: "velm:set-theme",
          protocol: 1,
          theme: "light",
          colors: { accent: "#007cf7" },
          font: "Inter, sans-serif",
        },
        { type: "velm:visibility", protocol: 1, visible: false },
      ]),
    );
    bridge.stop();
  });
});

describe("the Velm flush", () => {
  it("waits for the matching answer", async () => {
    const child = fakeChild();
    child.answer("velm:flush", () => ({ type: "velm:flushed", protocol: 1, id: "other", unsaved: true }));
    child.answer("velm:flush", (data) => ({ type: "velm:flushed", protocol: 1, id: data.id, unsaved: false }));
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    await expect(bridge.flush()).resolves.toBe(false);
    bridge.stop();
  });

  it("counts a frame that does not answer in time as unsaved", async () => {
    const child = fakeChild();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    await expect(bridge.flush(25)).resolves.toBe(true);
    bridge.stop();
  });

  it("has nothing to push when there is no frame", async () => {
    const bridge = connectVelmFrame(() => null, window.location.origin, listener());

    await expect(bridge.flush()).resolves.toBe(false);
    bridge.stop();
  });

  it("gives up a waiting flush when the frame goes away", async () => {
    const child = fakeChild();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());
    const flushed = bridge.flush();

    bridge.stop();

    await expect(flushed).resolves.toBe(true);
  });
});
