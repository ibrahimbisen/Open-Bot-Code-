// Remote viewers, previews and the pane share one host screencast per hosted tab (fake host, no Chrome).
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import type { BrowserCdpEngine, BrowserScreencastFrame } from "../../backend/browser-cdp";
import { popupRefusal, type RustPageHostPort, type RustPageRoute, routeEngine } from "../../backend/browser-rust-pages";
import { RustTabSignals } from "../../backend/browser-rust-signals";
import type { BrowserHostEvent } from "./browser";
import { HostScreencastHub } from "./browser-screencast";

const OK = { ok: true } as const;

function fakeHost() {
  const calls: [string, ...unknown[]][] = [];
  const failNextStart = { value: false };
  const host = {
    screencastStart: async (...args: unknown[]) => {
      calls.push(["screencastStart", ...args]);
      if (failNextStart.value) {
        failNextStart.value = false;
        throw new Error("start failed");
      }
      return OK;
    },
    screencastStop: async (...args: unknown[]) => {
      calls.push(["screencastStop", ...args]);
      return OK;
    },
  };
  return { host, calls, failNextStart };
}

const frameEvent = (tabId: string, width = 10, height = 8): BrowserHostEvent => ({
  kind: "screencast.frame",
  tabId,
  sequence: 1,
  width,
  height,
  data: Buffer.from([0xff, 0xd8, 1, 2]).toString("base64"),
});

describe("HostScreencastHub", () => {
  it("runs one host cast for several viewers, with the largest box, and stops with the last one", async () => {
    const { host, calls } = fakeHost();
    const hub = new HostScreencastHub(host);
    const pane = hub.paneControl();
    await pane.screencastStart("h1", { quality: 70, maxWidth: 800, maxHeight: 600 });
    expect(calls).toEqual([["screencastStart", "h1", { quality: 70, maxWidth: 800, maxHeight: 600 }]]);
    const seen: number[] = [];
    const stop = await hub.subscribe("h1", { quality: 50, maxWidth: 1200, maxHeight: 500 }, (frame) =>
      seen.push(frame.width),
    );
    // The newcomer restarts the cast (so it gets a first frame) with the largest box.
    expect(calls.slice(1)).toEqual([
      ["screencastStop", "h1"],
      ["screencastStart", "h1", { quality: 70, maxWidth: 1200, maxHeight: 600 }],
    ]);
    hub.handleHostEvent(frameEvent("h1", 33));
    expect(seen).toEqual([33]);
    expect(hub.viewers("h1")).toBe(2);
    // The pane leaves: the viewer keeps the cast.
    await pane.screencastStop("h1");
    expect(calls.at(-1)?.[0]).toBe("screencastStart");
    await stop();
    expect(calls.at(-1)).toEqual(["screencastStop", "h1"]);
    expect(hub.viewers("h1")).toBe(0);
    hub.handleHostEvent(frameEvent("h1", 44));
    expect(seen).toEqual([33]);
  });

  it("gives frames only to viewers of that tab and ends them when the tab closes", async () => {
    const { host } = fakeHost();
    const hub = new HostScreencastHub(host);
    const one: number[] = [];
    const ended: string[] = [];
    await hub.subscribe(
      "h1",
      { quality: 50, maxWidth: 100, maxHeight: 100 },
      (f) => one.push(f.width),
      (r) => ended.push(r),
    );
    hub.handleHostEvent(frameEvent("h2", 5));
    hub.handleHostEvent(frameEvent("h1", 6));
    expect(one).toEqual([6]);
    hub.handleHostEvent({ kind: "tab.closed", tabId: "h1" });
    expect(ended).toEqual(["Browser tab was closed."]);
    hub.handleHostEvent(frameEvent("h1", 7));
    expect(one).toEqual([6]);
  });

  it("drops a viewer whose start failed and restarts the others", async () => {
    const { host, calls, failNextStart } = fakeHost();
    const hub = new HostScreencastHub(host);
    await hub.subscribe("h1", { quality: 50, maxWidth: 100, maxHeight: 100 }, () => {});
    // Restart for the second viewer: stop works, the start fails, then the first viewer is started again.
    await Promise.resolve();
    failNextStart.value = true;
    await expect(hub.subscribe("h1", { quality: 50, maxWidth: 900, maxHeight: 900 }, () => {})).rejects.toThrow(
      "start failed",
    );
    expect(hub.viewers("h1")).toBe(1);
    expect(calls.at(-1)).toEqual(["screencastStart", "h1", { quality: 50, maxWidth: 100, maxHeight: 100 }]);
  });
});

function setup(options: { hosted?: boolean; screencast?: boolean } = {}) {
  const hosted = options.hosted ?? true;
  const base = fakeHost();
  const hostCalls = base.calls;
  const hub = new HostScreencastHub(base.host);
  const record =
    <A>(name: string, result: A) =>
    (...args: unknown[]) => {
      hostCalls.push([name, ...args]);
      return Promise.resolve(result);
    };
  const gateLog: string[] = [];
  const gate = { release: () => {}, wait: Promise.resolve(), log: gateLog, slow: false };
  const host = {
    paneInput: async (tabId: string, input: { type: string }) => {
      hostCalls.push(["paneInput", tabId, input]);
      if (gate.slow) {
        gate.log.push(`${input.type}-start`);
        if (input.type === "pointer") await gate.wait;
        gate.log.push(`${input.type}-end`);
      }
      return OK;
    },
    selectionText: record("selectionText", { text: "chosen" }),
    setViewport: record("setViewport", OK),
    viewportGet: record("viewportGet", { width: null, height: null, scale: null }),
    viewportClear: record("viewportClear", OK),
    tabsClosedNote: record("tabsClosedNote", { message: null, ownerThreadId: null, ownerAgentId: null }),
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub, only the members this test reads exist.
  } as unknown as RustPageHostPort;
  const innerCalls: string[] = [];
  const inner = {
    startScreencast: () => {
      innerCalls.push("startScreencast");
      return Effect.succeed(() => Effect.void);
    },
    dispatchViewportInput: () => {
      innerCalls.push("dispatchViewportInput");
      return Effect.void;
    },
    forContents: () => inner,
  };
  const route: RustPageRoute = {
    host,
    hostTabId: () => (hosted ? "h1" : undefined),
    state: () => ({ document: 1, secret: false, httpSignIn: false }),
    documentChanged: () => {},
    // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub, only the members this test reads exist.
    createImage: (png) => ({ png }) as never,
    ...(options.screencast === false ? {} : { screencast: hub }),
  };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub, only the members this test reads exist.
  const engine = routeEngine(inner as unknown as BrowserCdpEngine, route);
  const slowFirstInput = () => {
    gate.slow = true;
    gate.wait = new Promise<void>((resolve) => {
      gate.release = resolve;
    });
    return gate;
  };
  return { engine, hub, hostCalls, innerCalls, slowFirstInput };
}

describe("viewers of a hosted tab through the engine", () => {
  it("streams the host frames with a sequence and stops the host cast", async () => {
    const { engine, hub, hostCalls } = setup();
    const frames: BrowserScreencastFrame[] = [];
    const stop = await Effect.runPromise(
      engine.startScreencast({ quality: 60, maxWidth: 640, maxHeight: 400 }, (frame) => frames.push(frame)),
    );
    expect(hostCalls[0]).toEqual(["screencastStart", "h1", { quality: 60, maxWidth: 640, maxHeight: 400 }]);
    hub.handleHostEvent(frameEvent("h1", 640, 400));
    expect(frames).toHaveLength(1);
    expect(frames[0]).toMatchObject({ sequence: 1, width: 640, height: 400 });
    expect(Array.from(frames[0]?.image ?? [])).toEqual([0xff, 0xd8, 1, 2]);
    await Effect.runPromise(stop());
    expect(hostCalls.at(-1)).toEqual(["screencastStop", "h1"]);
  });

  it("applies the viewer's viewport and reports the end of the tab", async () => {
    const { engine, hub, hostCalls } = setup();
    const ended: unknown[] = [];
    await Effect.runPromise(
      engine.startScreencast(
        { quality: 60, maxWidth: 640, maxHeight: 400, viewport: { width: 800, height: 600 } },
        () => {},
        (error) => ended.push(error),
      ),
    );
    // The size the page had is read first (the viewer's end restores it), then the viewer's size is set.
    expect(hostCalls).toContainEqual(["viewportGet", "h1"]);
    expect(hostCalls).toContainEqual(["setViewport", "h1", 800, 600, 1]);
    hub.handleHostEvent({ kind: "tab.crashed", tabId: "h1" });
    expect(ended).toHaveLength(1);
    expect(String(ended[0])).toContain("The page crashed.");
  });

  it("sends the person's input to the host one call at a time and reads the selection there", async () => {
    const { engine, hostCalls, slowFirstInput } = setup();
    const order = slowFirstInput();
    const pointer = {
      type: "pointer",
      action: "down",
      x: 1,
      y: 2,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    } as const;
    const a = Effect.runPromise(engine.dispatchViewportInput(pointer));
    const b = Effect.runPromise(
      engine.dispatchViewportInput({ type: "key", action: "down", key: "a", code: "KeyA", text: "a", modifiers: 0 }),
    );
    await vi.waitFor(() => expect(order.log).toEqual(["pointer-start"]));
    order.release();
    await Promise.all([a, b]);
    expect(order.log).toEqual(["pointer-start", "pointer-end", "key-start", "key-end"]);
    await Effect.runPromise(engine.dispatchViewportInput({ type: "ime", text: "你好", commit: true }));
    expect(hostCalls.at(-1)).toEqual(["paneInput", "h1", { type: "ime", text: "你好", commit: true }]);
    expect(await Effect.runPromise(engine.viewportSelectionText(50))).toBe("chosen");
  });

  it("leaves a tab without a host tab, or without the screencast port, on the Electron engine", async () => {
    for (const options of [{ hosted: false }, { screencast: false }]) {
      const { engine, innerCalls, hostCalls } = setup(options);
      await Effect.runPromise(engine.startScreencast({ quality: 1, maxWidth: 1, maxHeight: 1 }, () => {}));
      if (options.hosted === false) await Effect.runPromise(engine.dispatchViewportInput({ type: "paste", text: "x" }));
      expect(innerCalls[0]).toBe("startScreencast");
      expect(hostCalls).toEqual([]);
    }
  });
});

describe("popups of a hosted tab", () => {
  const open = {
    openerSecret: false,
    url: "https://a.test/next",
    addressAllowed: (url: string) => url.startsWith("https:"),
    browserOn: true,
    privateOpener: false,
    hasCapacity: true,
    memoryLow: false,
  };

  it("follows the Electron popup rules in the same order", () => {
    expect(popupRefusal(open)).toBeUndefined();
    expect(popupRefusal({ ...open, openerSecret: true, url: "file:///x", hasCapacity: false })).toBe(
      "error.backend.popupSecureInput",
    );
    expect(popupRefusal({ ...open, url: "file:///x", browserOn: false })).toBe("error.backend.popupUnsupportedAddress");
    expect(popupRefusal({ ...open, browserOn: false, hasCapacity: false })).toBe("error.advanced.browserOff");
    // A private tab opens popups even when the browser switch is off.
    expect(popupRefusal({ ...open, browserOn: false, privateOpener: true })).toBeUndefined();
    expect(popupRefusal({ ...open, hasCapacity: false, memoryLow: true })).toBe("error.backend.popupTabLimit");
    expect(popupRefusal({ ...open, memoryLow: true })).toBe("error.backend.browserLowMemory");
    // A popup that starts blank has no address to check yet.
    expect(popupRefusal({ ...open, url: "about:blank", addressAllowed: () => false })).toBeUndefined();
  });

  it("maps a host tab to an app tab, and closes a refused popup in the host", async () => {
    const closed: string[] = [];
    const signals = new RustTabSignals({
      closeTab: async (id: string) => {
        closed.push(id);
        return OK;
      },
      tabsHold: async () => OK,
      tabsFlags: async () => OK,
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stub with the three host calls this test reads.
    } as never);
    signals.attach("app-1", "host-1");
    signals.attach("app-2", "host-2");
    expect(signals.tabIdOf("host-2")).toBe("app-2");
    signals.closeHost("host-9");
    await Promise.resolve();
    expect(closed).toEqual(["host-9"]);
    signals.close("app-2");
    expect(closed).toContain("host-2");
    expect(signals.tabIdOf("host-2")).toBeUndefined();
  });
});
