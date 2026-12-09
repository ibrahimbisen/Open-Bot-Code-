import type { BrowserLiveViewEvent } from "@codebot/contracts/ipc";
import type { BrowserViewInput } from "@codebot/contracts/team-protocol/browser-view-v1";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import type { BrowserPaneInput } from "./browser";
import {
  BrowserViewRouter,
  clampGeometry,
  type HostedViewOptions,
  type PaneHostPort,
  paneInputFor,
  RustHostedView,
  screencastBox,
} from "./browser-pane";

interface Call {
  method: string;
  args: unknown[];
}

function fakeHost(overrides: Partial<PaneHostPort> = {}): { host: PaneHostPort; calls: Call[] } {
  const calls: Call[] = [];
  const host: PaneHostPort = {
    screencastStart: async (...args: unknown[]) => {
      calls.push({ method: "screencastStart", args });
      return { ok: true };
    },
    screencastStop: async (...args: unknown[]) => {
      calls.push({ method: "screencastStop", args });
      return { ok: true };
    },
    setViewport: async (...args: unknown[]) => {
      calls.push({ method: "setViewport", args });
      return { ok: true };
    },
    paneInput: async (...args: unknown[]) => {
      calls.push({ method: "paneInput", args });
      return { ok: true };
    },
    selectionText: async (...args: unknown[]) => {
      calls.push({ method: "selectionText", args });
      return { text: "chosen" };
    },
    handleDialog: async (...args: unknown[]) => {
      calls.push({ method: "handleDialog", args });
      return { ok: true };
    },
    evaluate: async (...args: unknown[]) => {
      calls.push({ method: "evaluate", args });
      return { value: null };
    },
    uploadFiles: async (...args: unknown[]) => {
      calls.push({ method: "uploadFiles", args });
      return { ok: true };
    },
    ...overrides,
  };
  return { host, calls };
}

function setup(
  options: { maxInFlight?: number; frameWatchMs?: number; pickFiles?: HostedViewOptions["pickFiles"] } = {},
  hostOverrides: Partial<PaneHostPort> = {},
) {
  const { host, calls } = fakeHost(hostOverrides);
  const events: { event: BrowserLiveViewEvent; owner: number }[] = [];
  const inputs: string[] = [];
  const view = new RustHostedView({
    host,
    hostTabId: (tabId) => (tabId.startsWith("ts-") ? `host-${tabId.slice(3)}` : undefined),
    emit: (event, owner) => events.push({ event, owner }),
    onUserInput: (tabId) => inputs.push(tabId),
    resizeDelayMs: 0,
    frameWatchMs: 0,
    ...options,
  });
  return { view, calls, events, inputs };
}

const geometry = { width: 800, height: 600, scale: 2 };
const frameEvent = (tab: string, n = 1) =>
  ({
    kind: "screencast.frame",
    tabId: tab,
    sequence: n,
    width: 800,
    height: 600,
    data: Buffer.from("jpg").toString("base64"),
  }) as const;
const framesOf = (events: { event: BrowserLiveViewEvent }[]) =>
  events.flatMap(({ event }) => (event.type === "frame" ? [event] : []));
const methods = (calls: Call[]) => calls.map((call) => call.method);

describe("hosted pane geometry", () => {
  it("clamps the panel size and scale and sizes the screencast in device pixels", () => {
    expect(clampGeometry({ width: 10, height: 99999, scale: 0.5 })).toEqual({ width: 100, height: 4000, scale: 1 });
    expect(clampGeometry({ width: Number.NaN, height: 500.4, scale: Number.NaN })).toEqual({
      width: 100,
      height: 500,
      scale: 1,
    });
    expect(screencastBox({ width: 800, height: 600, scale: 2 })).toEqual({ maxWidth: 1600, maxHeight: 1200 });
    expect(screencastBox({ width: 3000, height: 2000, scale: 2 })).toEqual({ maxWidth: 2560, maxHeight: 1600 });
  });
});

describe("hosted pane input mapping", () => {
  const frame = { width: 800, height: 600 };
  const pointer = (over: Partial<Extract<BrowserViewInput, { type: "pointer" }>> = {}): BrowserViewInput => ({
    type: "pointer",
    action: "down",
    x: 0.5,
    y: 0.25,
    button: "left",
    clickCount: 1,
    deltaX: 0,
    deltaY: 0,
    modifiers: 0,
    ...over,
  });

  it("maps a click from fractions of the frame to page CSS pixels", () => {
    expect(paneInputFor(pointer(), frame)).toEqual({
      type: "pointer",
      action: "down",
      x: 400,
      y: 150,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
  });

  it("keeps wheel deltas, modifiers and buttons", () => {
    const mapped: BrowserPaneInput | null = paneInputFor(
      pointer({ action: "wheel", deltaY: 120, deltaX: -4, modifiers: 8, button: "right", clickCount: 2 }),
      frame,
    );
    expect(mapped).toMatchObject({
      action: "wheel",
      deltaY: 120,
      deltaX: -4,
      modifiers: 8,
      button: "right",
      clickCount: 2,
    });
  });

  it("drops a pointer when no frame was seen, maps keys, paste and cut, ignores the rest", () => {
    expect(paneInputFor(pointer(), null)).toBeNull();
    expect(
      paneInputFor({ type: "key", action: "char", key: "a", code: "KeyA", text: "a", modifiers: 0 }, null),
    ).toEqual({ type: "key", action: "char", key: "a", code: "KeyA", text: "a", modifiers: 0 });
    expect(paneInputFor({ type: "paste", text: "hi" }, null)).toEqual({ type: "paste", text: "hi" });
    expect(paneInputFor({ type: "cut", text: "hi" }, null)).toEqual({ type: "cut", text: "hi" });
    expect(paneInputFor({ type: "copy" }, null)).toBeNull();
    expect(paneInputFor({ type: "ack", sequence: 3 }, null)).toBeNull();
  });

  it("maps composition input to the host's ime input, committed or not", () => {
    expect(paneInputFor({ type: "ime", text: "ni", selectionStart: 2, selectionEnd: 2 }, null)).toEqual({
      type: "ime",
      text: "ni",
      selectionStart: 2,
      selectionEnd: 2,
    });
    expect(paneInputFor({ type: "ime", text: "你好", commit: true }, null)).toEqual({
      type: "ime",
      text: "你好",
      commit: true,
    });
  });
});

describe("hosted pane stream", () => {
  it("starts nothing until the tab is shown, then sets the viewport (with scale) and starts the screencast", async () => {
    const { view, calls } = setup();
    await view.start("ts-1", 7);
    expect(calls).toEqual([]);
    view.show("ts-1", geometry);
    await vi.waitFor(() => expect(methods(calls)).toEqual(["screencastStart", "setViewport"]));
    expect(calls[0]?.args).toEqual(["host-1", { quality: 70, maxWidth: 1600, maxHeight: 1200 }]);
    expect(calls[1]?.args).toEqual(["host-1", 800, 600, 2]);
  });

  it("stops the screencast when the tab is not shown and starts it again when it is shown", async () => {
    const { view, calls } = setup();
    view.show("ts-1", geometry);
    await view.start("ts-1", 7);
    expect(methods(calls)).toEqual(["screencastStart", "setViewport"]);
    view.show(null);
    await vi.waitFor(() => expect(methods(calls)).toContain("screencastStop"));
    view.show("ts-1", geometry);
    await vi.waitFor(() => expect(methods(calls).filter((m) => m === "screencastStart")).toHaveLength(2));
  });

  it("stops the screencast when another tab is shown", async () => {
    const { view, calls } = setup();
    view.show("ts-1", geometry);
    await view.start("ts-1", 7);
    view.show("ts-2", geometry);
    await vi.waitFor(() => expect(calls.at(-1)?.method).toBe("screencastStop"));
  });

  it("stops when the window stops the view, and only for its own owner", async () => {
    const { view, calls } = setup();
    view.show("ts-1", geometry);
    await view.start("ts-1", 7);
    await view.stop(8);
    expect(methods(calls)).not.toContain("screencastStop");
    await view.stop(7);
    expect(calls.at(-1)).toEqual({ method: "screencastStop", args: ["host-1"] });
    expect(view.active()).toBe(false);
  });

  it("follows a resize with the viewport and restarts the screencast when its box changes", async () => {
    const { view, calls } = setup();
    view.show("ts-1", geometry);
    await view.start("ts-1", 7);
    calls.length = 0;
    view.show("ts-1", { width: 1000, height: 700, scale: 2 });
    await vi.waitFor(() => expect(methods(calls)).toEqual(["screencastStop", "screencastStart", "setViewport"]));
    expect(calls[2]?.args).toEqual(["host-1", 1000, 700, 2]);
  });

  it("only moves the viewport for a small resize that keeps the frame box", async () => {
    const { view, calls } = setup();
    view.show("ts-1", { width: 800, height: 600, scale: 1 });
    await view.start("ts-1", 7);
    calls.length = 0;
    view.show("ts-1", { width: 800, height: 600, scale: 1 });
    view.show("ts-1", { width: 800, height: 600, scale: 1.0 });
    view.show("ts-1", { width: 801, height: 600, scale: 1 });
    // The equal sizes did nothing: the only calls are the restart for the new size.
    await vi.waitFor(() => expect(methods(calls)).toEqual(["screencastStop", "screencastStart", "setViewport"]));
  });

  it("restarts the screencast when a start brings no frame, and stops trying after three restarts", async () => {
    vi.useFakeTimers();
    try {
      const { view, calls } = setup({ frameWatchMs: 400 });
      view.show("ts-1", geometry);
      await view.start("ts-1", 7);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(methods(calls).filter((m) => m === "screencastStart")).toHaveLength(4);
      await view.stop();
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not restart when a frame arrives in time", async () => {
    vi.useFakeTimers();
    try {
      const { view, calls } = setup({ frameWatchMs: 400 });
      view.show("ts-1", geometry);
      await view.start("ts-1", 7);
      view.handleHostEvent(frameEvent("host-1"));
      await vi.advanceTimersByTimeAsync(10_000);
      expect(methods(calls).filter((m) => m === "screencastStart")).toHaveLength(1);
      await view.stop();
    } finally {
      vi.useRealTimers();
    }
  });

  it("refuses a tab the host does not hold", async () => {
    const { view } = setup();
    expect(view.hosts("plain-tab")).toBe(false);
    await expect(view.start("plain-tab", 1)).rejects.toThrow("not shown by the Rust browser");
  });

  it("reports a start failure to the caller", async () => {
    const { host } = fakeHost({
      screencastStart: async () => {
        throw new Error("A screencast is already running for this tab.");
      },
    });
    const view = new RustHostedView({ host, hostTabId: () => "h", emit: () => {} });
    view.show("t", geometry);
    await expect(view.start("t", 1)).rejects.toThrow("already running");
    expect(view.active()).toBe(false);
  });
});

describe("hosted pane frames and acknowledgements", () => {
  async function running(maxInFlight = 2) {
    const harness = setup({ maxInFlight });
    harness.view.show("ts-1", geometry);
    await harness.view.start("ts-1", 7);
    return harness;
  }

  it("sends frames to the owner window as live view frames", async () => {
    const { view, events } = await running();
    view.handleHostEvent(frameEvent("host-1"));
    const frames = framesOf(events);
    expect(frames).toHaveLength(1);
    expect(frames[0]).toMatchObject({ type: "frame", tabId: "ts-1", sequence: 1, width: 800, height: 600 });
    expect(Buffer.from(frames[0]?.image ?? []).toString()).toBe("jpg");
    expect(events[0]?.owner).toBe(7);
  });

  it("holds back frames past the in-flight limit, keeps only the newest and sends it on the next ack", async () => {
    const { view, events } = await running(2);
    for (let n = 1; n <= 6; n += 1) view.handleHostEvent(frameEvent("host-1", n));
    expect(framesOf(events).map((frame) => frame.sequence)).toEqual([1, 2]);
    view.sendInput({ type: "ack", sequence: 1 });
    expect(framesOf(events).map((frame) => frame.sequence)).toEqual([1, 2, 3]);
    view.sendInput({ type: "ack", sequence: 3 });
    expect(framesOf(events)).toHaveLength(3);
    view.handleHostEvent(frameEvent("host-1", 9));
    expect(framesOf(events).map((frame) => frame.sequence)).toEqual([1, 2, 3, 4]);
  });

  it("ignores frames of other tabs and frames while the screencast is stopped", async () => {
    const { view, events } = await running();
    view.handleHostEvent(frameEvent("host-2"));
    view.show(null);
    await view.settled();
    view.handleHostEvent(frameEvent("host-1"));
    expect(framesOf(events)).toHaveLength(0);
  });

  it("maps a click with the size of the frame the person saw, not of the latest one", async () => {
    const { view, calls } = await running(4);
    view.handleHostEvent({ ...frameEvent("host-1", 1), width: 800, height: 600 });
    view.handleHostEvent({ ...frameEvent("host-1", 2), width: 400, height: 300 });
    calls.length = 0;
    view.sendInput({
      type: "pointer",
      action: "down",
      x: 0.5,
      y: 0.5,
      sequence: 1,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    await vi.waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ method: "paneInput", args: ["host-1", { type: "pointer", x: 400, y: 300 }] });
    view.sendInput({
      type: "pointer",
      action: "move",
      x: 0.5,
      y: 0.5,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    await vi.waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toMatchObject({ args: ["host-1", { x: 200, y: 150 }] });
  });
});

describe("hosted pane input order", () => {
  it("sends one input at a time in order and keeps only the newest of waiting mouse moves", async () => {
    const order: string[] = [];
    let release: (() => void) | undefined;
    const { host } = fakeHost({
      paneInput: async (_tab, input) => {
        const action = "action" in input ? input.action : "";
        const x = input.type === "pointer" ? input.x : "";
        order.push(`${input.type}:${action}:${x}`);
        if (order.length === 1) await new Promise<void>((resolve) => (release = resolve));
        return { ok: true };
      },
    });
    const view = new RustHostedView({ host, hostTabId: () => "h", emit: () => {}, frameWatchMs: 0 });
    view.show("t", geometry);
    await view.start("t", 1);
    view.handleHostEvent({ ...frameEvent("h"), width: 100, height: 100 });
    const move = (x: number): BrowserViewInput => ({
      type: "pointer",
      action: "move",
      x,
      y: 0,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    view.sendInput({ type: "key", action: "down", key: "a", code: "KeyA", text: "", modifiers: 0 });
    view.sendInput(move(0.1));
    view.sendInput(move(0.2));
    view.sendInput(move(0.3));
    view.sendInput({ type: "key", action: "up", key: "a", code: "KeyA", text: "", modifiers: 0 });
    // The first call is still running: nothing else was sent yet.
    expect(order).toEqual(["key:down:"]);
    release?.();
    await vi.waitFor(() => expect(order).toHaveLength(3));
    expect(order).toEqual(["key:down:", "pointer:move:30", "key:up:"]);
  });
});

describe("hosted pane input", () => {
  async function shown() {
    const harness = setup();
    harness.view.show("ts-1", geometry);
    await harness.view.start("ts-1", 7);
    harness.view.handleHostEvent(frameEvent("host-1"));
    harness.calls.length = 0;
    return harness;
  }

  it("sends typed keys and notes the user input", async () => {
    const { view, calls, inputs } = await shown();
    view.sendInput({ type: "key", action: "down", key: "h", code: "KeyH", text: "", modifiers: 0 });
    view.sendInput({ type: "key", action: "char", key: "h", code: "KeyH", text: "h", modifiers: 0 });
    view.sendInput({ type: "key", action: "up", key: "h", code: "KeyH", text: "", modifiers: 0 });
    await vi.waitFor(() => expect(calls).toHaveLength(3));
    expect(calls.map((call) => call.args[1])).toMatchObject([{ action: "down" }, { action: "char" }, { action: "up" }]);
    expect(inputs).toEqual(["ts-1", "ts-1", "ts-1"]);
  });

  it("does not count a mouse move as a user action", async () => {
    const { view, inputs } = await shown();
    view.sendInput({
      type: "pointer",
      action: "move",
      x: 0.1,
      y: 0.1,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    });
    expect(inputs).toEqual([]);
  });

  it("answers copy with the selection and says when it is too large", async () => {
    const { view, events, calls } = await shown();
    view.sendInput({ type: "copy" });
    await vi.waitFor(() => expect(events.at(-1)?.event).toEqual({ type: "copied", tabId: "ts-1", text: "chosen" }));
    expect(calls[0]).toEqual({ method: "selectionText", args: ["host-1", 100_000] });
  });

  it("answers a page dialog in the pane", async () => {
    const { view, events, calls } = await shown();
    view.handleHostEvent({
      kind: "dialog.opened",
      tabId: "host-1",
      type: "confirm",
      message: "Sure?",
      defaultPrompt: "",
    });
    const shownDialog = events.at(-1)?.event;
    expect(shownDialog).toMatchObject({ type: "dialog", tabId: "ts-1", dialog: { type: "confirm", message: "Sure?" } });
    const id = shownDialog?.type === "dialog" ? shownDialog.dialog?.id : undefined;
    view.sendInput({ type: "dialog", id: "wrong", accept: true });
    expect(calls).toEqual([]);
    view.sendInput({ type: "dialog", id: id ?? "", accept: true });
    expect(calls[0]).toEqual({ method: "handleDialog", args: ["host-1", true] });
    view.handleHostEvent({ kind: "dialog.closed", tabId: "host-1", accepted: true });
    expect(events.at(-1)?.event).toEqual({ type: "dialog", tabId: "ts-1", dialog: null });
  });

  it("ends the pane when the host tab closes or crashes", async () => {
    const { view, events } = await shown();
    view.handleHostEvent({ kind: "tab.crashed", tabId: "host-1" });
    expect(events.at(-1)?.event).toMatchObject({ type: "stopped", tabId: "ts-1", reason: "The page crashed." });
    expect(view.active()).toBe(false);
  });

  it("stops the pane with the reason when the page shows protected data", async () => {
    const { view, events, calls } = await shown();
    view.show("ts-1", geometry, "Protected.");
    expect(events.at(-1)?.event).toEqual({ type: "stopped", tabId: "ts-1", reason: "Protected." });
    await vi.waitFor(() => expect(calls.at(-1)?.method).toBe("screencastStop"));
    expect(view.active()).toBe(false);
  });
});

describe("live view router", () => {
  function routed(local: boolean) {
    const log: string[] = [];
    const remote = {
      start: (tabId: string, owner: number) => Effect.sync(() => void log.push(`remote.start ${tabId} ${owner}`)),
      stop: (owner?: number) => Effect.sync(() => void log.push(`remote.stop ${owner}`)),
      sendInput: () => void log.push("remote.input"),
    };
    let active = false;
    const pane = {
      hosts: (tabId: string) => tabId.startsWith("hosted"),
      start: async (tabId: string, owner: number) => {
        active = true;
        log.push(`pane.start ${tabId} ${owner}`);
      },
      stop: async (owner?: number) => {
        log.push(`pane.stop ${owner}`);
        active = false;
      },
      sendInput: () => void log.push("pane.input"),
      active: () => active,
      dropFiles: async () => void log.push("pane.drop"),
    };
    const router = new BrowserViewRouter(
      remote,
      pane,
      () => local,
      (cause) => new Error(String(cause)),
    );
    return { router, log };
  }

  it("streams a hosted tab from the pane and sends input there", async () => {
    const { router, log } = routed(true);
    await Effect.runPromise(router.start("hosted-1", 5));
    router.sendInput({ type: "ack", sequence: 1 });
    expect(log).toEqual(["remote.stop 5", "pane.start hosted-1 5", "pane.input"]);
  });

  it("hands dropped files to the pane only while it runs", async () => {
    const { router, log } = routed(true);
    router.dropFiles({ paths: ["/tmp/a"], x: 0, y: 0 });
    expect(log).toEqual([]);
    await Effect.runPromise(router.start("hosted-1", 5));
    router.dropFiles({ paths: ["/tmp/a"], x: 0, y: 0 });
    expect(log.at(-1)).toBe("pane.drop");
  });

  it("keeps every other tab on the remote view client", async () => {
    const { router, log } = routed(true);
    await Effect.runPromise(router.start("plain-1", 5));
    router.sendInput({ type: "ack", sequence: 1 });
    expect(log).toEqual(["pane.stop 5", "remote.start plain-1 5", "remote.input"]);
  });

  it("uses the remote client for a hosted-looking id while a remote server is active", async () => {
    const { router, log } = routed(false);
    await Effect.runPromise(router.start("hosted-1", 5));
    expect(log).toEqual(["pane.stop 5", "remote.start hosted-1 5"]);
  });

  it("stops both", async () => {
    const { router, log } = routed(true);
    await Effect.runPromise(router.stop(3));
    expect(log).toEqual(["pane.stop 3", "remote.stop 3"]);
  });
});

describe("flags", () => {
  it("the hosted pane needs both flags and both are off by default", async () => {
    const { rustBrowserPagesEnabled } = await import("../../backend/browser-rust-pages");
    const { rustBrowserEnabled } = await import("./browser");
    expect(rustBrowserPagesEnabled({})).toBe(false);
    expect(rustBrowserEnabled({})).toBe(false);
    // The pane exists only when the host started (needs CODEBOT_RUST_BROWSER) and the pages flag is on.
    expect(rustBrowserEnabled({ CODEBOT_RUST_BROWSER_PAGES: "1" })).toBe(false);
  });
});

describe("files in a hosted page", () => {
  const down = (x: number, y: number) =>
    ({
      type: "pointer",
      action: "down",
      x,
      y,
      button: "left",
      clickCount: 1,
      deltaX: 0,
      deltaY: 0,
      modifiers: 0,
    }) as const;
  const up = (x: number, y: number) => ({ ...down(x, y), action: "up" }) as const;

  async function started(pickFiles?: HostedViewOptions["pickFiles"], probe: unknown = null) {
    const made = setup(pickFiles ? { pickFiles } : {}, {
      evaluate: async (...args: unknown[]) => {
        made.calls.push({ method: "evaluate", args });
        return { value: probe };
      },
    });
    await made.view.start("ts-1", 7);
    made.view.show("ts-1", geometry);
    await vi.waitFor(() => expect(methods(made.calls)).toContain("setViewport"));
    made.view.handleHostEvent(frameEvent("host-1"));
    made.calls.length = 0;
    return made;
  }

  it("answers a click on a file input with the app's picker and hands the files to the input", async () => {
    const picked: unknown[] = [];
    const { view, calls } = await started(
      async (choice, owner) => {
        picked.push([choice, owner]);
        return ["/tmp/a.txt"];
      },
      { multiple: true, accept: ".txt", input: true },
    );
    view.sendInput(down(0.5, 0.5));
    view.sendInput(up(0.5, 0.5));
    await vi.waitFor(() => expect(methods(calls)).toContain("uploadFiles"));
    expect(picked).toEqual([[{ multiple: true, accept: ".txt" }, 7]]);
    const upload = calls.find((call) => call.method === "uploadFiles");
    expect(upload?.args[0]).toBe("host-1");
    expect(upload?.args[1]).toMatchObject({ kind: "css" });
    expect(upload?.args[2]).toEqual(["/tmp/a.txt"]);
    // The click itself is not sent to the page (the page's own chooser must not open), neither is its release.
    await view.settled();
    expect(methods(calls)).not.toContain("paneInput");
  });

  it("sends the click to the page when the picker is cancelled or when nothing there takes files", async () => {
    const cancelled = await started(async () => null, { multiple: false, accept: "", input: true });
    cancelled.view.sendInput(down(0.1, 0.1));
    cancelled.view.sendInput(up(0.1, 0.1));
    await vi.waitFor(() => expect(methods(cancelled.calls)).toContain("evaluate"));
    await cancelled.view.settled();
    expect(methods(cancelled.calls)).not.toContain("uploadFiles");
    expect(methods(cancelled.calls)).not.toContain("paneInput");

    const plain = await started(async () => ["/tmp/never"], null);
    plain.view.sendInput(down(0.2, 0.2));
    plain.view.sendInput(up(0.2, 0.2));
    await vi.waitFor(() => expect(methods(plain.calls).filter((method) => method === "paneInput")).toHaveLength(2));
    expect(methods(plain.calls)).not.toContain("uploadFiles");
  });

  it("flag off: without a picker a click goes straight to the page and no probe runs", async () => {
    const { view, calls } = await started();
    view.sendInput(down(0.2, 0.2));
    view.sendInput(up(0.2, 0.2));
    await vi.waitFor(() => expect(methods(calls).filter((method) => method === "paneInput")).toHaveLength(2));
    expect(methods(calls)).not.toContain("evaluate");
  });

  it("uploads files dropped on the pane at the point of the frame the person saw", async () => {
    const { view, calls, inputs } = await started(undefined, { multiple: true, accept: "", input: true });
    await view.dropFiles({ paths: ["/tmp/a", "/tmp/b"], x: 0.25, y: 0.5 });
    expect(String(calls.find((call) => call.method === "evaluate")?.args[1])).toContain("elementFromPoint(200, 300)");
    expect(calls.find((call) => call.method === "uploadFiles")?.args[2]).toEqual(["/tmp/a", "/tmp/b"]);
    expect(inputs).toEqual(["ts-1"]);
  });

  it("ignores a drop when no pane runs", async () => {
    const { view, calls } = setup();
    await view.dropFiles({ paths: ["/tmp/a"], x: 0.5, y: 0.5 });
    expect(calls).toEqual([]);
  });
});
