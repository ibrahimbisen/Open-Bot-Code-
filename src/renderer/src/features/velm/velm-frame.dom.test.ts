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
    presentation: vi.fn(),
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
    child.say({ type: "velm:presentation", protocol: 1, active: true, board: "b1" });
    child.say({ type: "velm:presentation", protocol: 1, active: true, board: "b1" }, { source: window });
    child.say({ type: "velm:presentation", protocol: 1, active: "no", board: "b1" });
    child.say({ type: "velm:presentation", protocol: 1, active: false, board: "b1" });

    expect(events.state).toHaveBeenCalledWith({ id: "b1", title: "Plan" }, true);
    expect(events.error).toHaveBeenNthCalledWith(1, { code: "unauthorized", message: "401", fatal: true });
    expect(events.error).toHaveBeenNthCalledWith(2, { code: "no-webgpu", message: "none", fatal: false });
    expect(events.openLink).toHaveBeenCalledTimes(1);
    expect(events.openLink).toHaveBeenCalledWith("https://example.com/page");
    expect(events.presentation.mock.calls).toEqual([[true], [false]]);
    bridge.stop();
  });

  it("forwards theme and visibility changes, and the end of a presentation", async () => {
    const child = fakeChild();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    bridge.setTheme({ mode: "light", colors: { accent: "#007cf7" }, font: "Inter, sans-serif" });
    bridge.setVisible(false);
    bridge.endPresentation();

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
        { type: "velm:end-presentation", protocol: 1 },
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

const EXPORTS = [
  { name: "Plan.png", mime: "image/png", bytes: [0x89, 0x50, 0x4e, 0x47] },
  { name: "Plan.pdf", mime: "application/pdf", bytes: [0x25, 0x50, 0x44, 0x46] },
  { name: "Plan.svg", mime: "image/svg+xml", bytes: [0x3c, 0x73, 0x76, 0x67] },
  { name: "Plan.csv", mime: "text/csv", bytes: [0x61, 0x2c, 0x62, 0x0a] },
  { name: "Plan.velm", mime: "application/octet-stream", bytes: [0, 1, 2, 255] },
] as const;

function arrayBuffer(bytes: readonly number[]): ArrayBuffer {
  return Uint8Array.from(bytes).buffer;
}

describe("files the Velm page asks the app to save", () => {
  it("says in init that the app saves files only when it can", async () => {
    const child = fakeChild();
    const saving = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      saveFile: async () => ({ saved: true }),
    });
    const plain = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());
    saving.init(connection, theme);
    plain.init(connection, theme);
    await vi.waitFor(() => expect(child.received).toHaveLength(2));
    expect(child.received[0]).toMatchObject({ type: "velm:init", files: "host" });
    expect(child.received[1]).not.toHaveProperty("files");
    saving.stop();
    plain.stop();
  });

  it("hands each of the five formats over and answers what became of it", async () => {
    const child = fakeChild();
    const saved: { name: string; mime: string; bytes: number[] }[] = [];
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      saveFile: async (file) => {
        if (file === null) return { saved: false, error: "unreadable" };
        saved.push({ name: file.name, mime: file.mime, bytes: [...new Uint8Array(file.bytes)] });
        return file.name === "Plan.velm" ? { saved: false } : { saved: true };
      },
    });
    for (const [index, file] of EXPORTS.entries()) {
      child.say({ type: "velm:save-file", protocol: 1, id: `file-${index}`, ...file, bytes: arrayBuffer(file.bytes) });
    }
    await vi.waitFor(() => expect(child.received).toHaveLength(5));
    expect(saved).toEqual(EXPORTS.map((file) => ({ ...file, bytes: [...file.bytes] })));
    expect(child.received).toEqual(
      EXPORTS.map((file, index) => ({
        type: "velm:file-saved",
        protocol: 1,
        id: `file-${index}`,
        saved: file.name !== "Plan.velm",
      })),
    );
    bridge.stop();
  });

  it("passes on why a save failed, and answers not saved when the app cannot save or the file is unusable", async () => {
    const child = fakeChild();
    const failing = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      saveFile: async (file) =>
        file === null
          ? { saved: false, error: "The file could not be read." }
          : { saved: false, error: `  Disk full\n  while writing ${file.name}  ` },
    });
    child.say({
      type: "velm:save-file",
      protocol: 1,
      id: "a",
      name: "x.png",
      mime: "image/png",
      bytes: arrayBuffer([1]),
    });
    child.say({ type: "velm:save-file", protocol: 1, id: "b", name: "x.png", mime: "image/png", bytes: [1, 2] });
    await vi.waitFor(() => expect(child.received).toHaveLength(2));
    expect(child.received).toContainEqual({
      type: "velm:file-saved",
      protocol: 1,
      id: "a",
      saved: false,
      error: "Disk full while writing x.png",
    });
    expect(child.received).toContainEqual({
      type: "velm:file-saved",
      protocol: 1,
      id: "b",
      saved: false,
      error: "The file could not be read.",
    });
    failing.stop();

    const plain = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());
    child.say({
      type: "velm:save-file",
      protocol: 1,
      id: "c",
      name: "x.png",
      mime: "image/png",
      bytes: arrayBuffer([1]),
    });
    await vi.waitFor(() => expect(child.received).toHaveLength(3));
    expect(child.received[2]).toEqual({ type: "velm:file-saved", protocol: 1, id: "c", saved: false });
    plain.stop();
  });

  it("ignores a save asked by another window or origin", async () => {
    const child = fakeChild();
    const saveFile = vi.fn(async () => ({ saved: true as const }));
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      saveFile,
    });
    const file = { type: "velm:save-file", protocol: 1, id: "x", name: "x.png", mime: "image/png" };
    child.say({ ...file, bytes: arrayBuffer([1]) }, { origin: "http://127.0.0.1:41234" });
    child.say({ ...file, bytes: arrayBuffer([1]) }, { source: window });
    child.say({ ...file, protocol: 2, bytes: arrayBuffer([1]) });
    child.say({ ...file, id: "own", bytes: arrayBuffer([2]) });
    await vi.waitFor(() => expect(child.received).toHaveLength(1));
    expect(child.received).toEqual([{ type: "velm:file-saved", protocol: 1, id: "own", saved: true }]);
    expect(saveFile).toHaveBeenCalledTimes(1);
    bridge.stop();
  });
});

describe("Velm's settings and commands through the frame", () => {
  it("says in init that the app shows Velm's settings only when it can open them", async () => {
    const child = fakeChild();
    const showing = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      settings: vi.fn(),
      openSettings: vi.fn(),
    });
    const plain = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());
    showing.init(connection, theme);
    plain.init(connection, theme);
    await vi.waitFor(() => expect(child.received).toHaveLength(2));
    expect(child.received[0]).toMatchObject({ type: "velm:init", settings: "host" });
    expect(child.received[1]).not.toHaveProperty("settings");
    showing.stop();
    plain.stop();
  });

  it("passes on the settings and the request for the settings page, only from the frame", () => {
    const child = fakeChild();
    const settings = vi.fn();
    const openSettings = vi.fn();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, {
      ...listener(),
      settings,
      openSettings,
    });
    const offer = {
      type: "velm:settings",
      protocol: 1,
      schema: [{ key: "snap_to_grid", type: "boolean", section: "Board", label: "Snap to grid", default: false }],
      values: { snap_to_grid: true },
      revision: "r1",
    };

    child.say(offer);
    child.say(offer, { source: window });
    child.say(offer, { origin: "https://example.com" });
    child.say({ type: "velm:open-settings", protocol: 1, section: "velm" });
    child.say({ type: "velm:open-settings", protocol: 1, section: "velm" }, { source: null });

    expect(settings).toHaveBeenCalledTimes(1);
    expect(settings).toHaveBeenCalledWith(expect.objectContaining({ values: { snap_to_grid: true }, revision: "r1" }));
    expect(openSettings).toHaveBeenCalledTimes(1);
    bridge.stop();
  });

  it("asks for the settings, changes one and runs a command", async () => {
    const child = fakeChild();
    const bridge = connectVelmFrame(() => child.frame.contentWindow, window.location.origin, listener());

    bridge.getSettings();
    bridge.setSetting("link_previews", false);
    bridge.runCommand("CommandPalette");

    await vi.waitFor(() =>
      expect(child.received).toEqual([
        { type: "velm:get-settings", protocol: 1 },
        { type: "velm:set-setting", protocol: 1, key: "link_previews", value: false },
        { type: "velm:run-command", protocol: 1, id: "CommandPalette" },
      ]),
    );
    bridge.stop();
  });
});
