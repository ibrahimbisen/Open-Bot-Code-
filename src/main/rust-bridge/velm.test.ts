// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the fake bridge returns canned JSON for typed wrappers.
import { describe, expect, it, vi } from "vitest";
import {
  RustBridgeRpcError,
  type RustBridgeStatus,
  RustBridgeUnavailableError,
  type RustEventListener,
} from "./client";
import {
  attachVelm,
  rustVelmEnabled,
  urlOrigin,
  VELM_METHODS,
  VELM_RENDERER_METHODS,
  velmApi,
  velmAppOrigins,
  velmAvailable,
  velmErrorReason,
  velmPlatformSupported,
} from "./velm";

/** A core connection whose replies come from `answer`; events and status changes are pushed by the test. */
function fakeBridge(answer: (method: string, params: unknown) => unknown = () => null) {
  const events = new Set<RustEventListener>();
  const statuses = new Set<(status: RustBridgeStatus) => void>();
  const calls: [string, unknown][] = [];
  const request = vi.fn(async (method: string, params?: unknown) => {
    calls.push([method, params]);
    return answer(method, params);
  });
  return {
    bridge: {
      request: request as never,
      onEvent: (listener: RustEventListener) => {
        events.add(listener);
        return () => events.delete(listener);
      },
      onStatus: (listener: (status: RustBridgeStatus) => void) => {
        statuses.add(listener);
        return () => statuses.delete(listener);
      },
    },
    calls,
    request,
    emit: (name: string, payload: unknown) => {
      for (const listener of events) listener(name, payload);
    },
    status: (status: RustBridgeStatus) => {
      for (const listener of statuses) listener(status);
    },
    listeners: () => events.size + statuses.size,
  };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("flags", () => {
  it("is off unless CODEBOT_VELM is set, and only on macOS and Windows", () => {
    expect(rustVelmEnabled({})).toBe(false);
    expect(rustVelmEnabled({ CODEBOT_VELM: "0" })).toBe(false);
    expect(rustVelmEnabled({ CODEBOT_VELM: " On " })).toBe(true);
    expect(rustVelmEnabled({ CODEBOT_VELM: "yes" })).toBe(true);
    expect(velmPlatformSupported("darwin")).toBe(true);
    expect(velmPlatformSupported("win32")).toBe(true);
    expect(velmPlatformSupported("linux")).toBe(false);
    expect(velmAvailable({ CODEBOT_VELM: "1" }, "linux")).toBe(false);
    expect(velmAvailable({ CODEBOT_VELM: "1" }, "darwin")).toBe(true);
    expect(velmAvailable({}, "win32")).toBe(false);
  });
});

describe("velmApi", () => {
  it("sends each wrapper to its method with the params the Rust host reads", async () => {
    const fake = fakeBridge();
    const api = velmApi(fake.bridge);
    await api.status();
    await api.connectInfo();
    await api.restart();
    await api.listBoards();
    await api.openBoard("notes");
    await api.newBoard();
    await api.newBoard("Plan");
    await api.takePendingOpen();
    await api.flushDone(3, true);
    await api.configure({ userData: "/u", appOrigins: ["codebot-app://app"] });
    await api.start();
    await api.stop();
    await api.stop(false);
    expect(fake.calls).toEqual([
      ["velm:status", null],
      ["velm:connect-info", null],
      ["velm:restart", null],
      ["velm:list-boards", null],
      ["velm:open-board", { id: "notes" }],
      ["velm:new-board", {}],
      ["velm:new-board", { title: "Plan" }],
      ["velm:take-pending-open", null],
      ["velm:flush-done", { id: 3, unsaved: true }],
      ["velm:configure", { userData: "/u", appOrigins: ["codebot-app://app"] }],
      ["velm:start", null],
      ["velm:stop", { flush: true }],
      ["velm:stop", { flush: false }],
    ]);
    // Longer limits than the bridge's 30 s default where the host may wait for a start or a stop.
    const options = fake.request.mock.calls.map((call) => (call as unknown[])[2] as { timeoutMs?: number } | undefined);
    expect(options[2]?.timeoutMs).toBe(45_000);
    expect(options[11]?.timeoutMs).toBe(16_000);
  });

  it("keeps the main-process methods off the renderer list", () => {
    expect(VELM_RENDERER_METHODS).not.toContain(VELM_METHODS.configure);
    expect(VELM_RENDERER_METHODS).not.toContain(VELM_METHODS.start);
    expect(VELM_RENDERER_METHODS).not.toContain(VELM_METHODS.stop);
    expect(VELM_RENDERER_METHODS).toContain(VELM_METHODS.connectInfo);
    expect(new Set(Object.values(VELM_METHODS)).size).toBe(Object.values(VELM_METHODS).length);
  });
});

describe("velmErrorReason", () => {
  it("reads the host's problem code from data.reason", () => {
    expect(velmErrorReason(new RustBridgeRpcError(-32603, "no", { reason: "VELMD_NOT_FOUND" }))).toBe(
      "VELMD_NOT_FOUND",
    );
    expect(velmErrorReason(new RustBridgeRpcError(-32602, "bad", { reason: "VELM_INVALID_PARAMS" }))).toBe(
      "VELM_INVALID_PARAMS",
    );
    expect(velmErrorReason(new RustBridgeRpcError(-32603, "other", { reason: "NOT_OURS" }))).toBeUndefined();
    expect(velmErrorReason(new RustBridgeRpcError(-32603, "plain"))).toBeUndefined();
    expect(velmErrorReason(new RustBridgeUnavailableError("down"))).toBeUndefined();
    expect(velmErrorReason("text")).toBeUndefined();
  });
});

describe("origins", () => {
  it("names the packaged scheme and the development renderer", () => {
    expect(urlOrigin("codebot-app://app/index.html")).toBe("codebot-app://app");
    expect(urlOrigin("http://localhost:5173/")).toBe("http://localhost:5173");
    expect(urlOrigin("tauri://localhost")).toBe("tauri://localhost");
    expect(urlOrigin("not a url")).toBeUndefined();
    expect(velmAppOrigins({})).toEqual(["codebot-app://app"]);
    expect(velmAppOrigins({ ELECTRON_RENDERER_URL: "http://localhost:5173/" })).toEqual([
      "codebot-app://app",
      "http://localhost:5173",
    ]);
  });
});

describe("attachVelm", () => {
  const options = (send: (channel: string, payload: unknown) => boolean = () => true) => ({
    userData: "/Users/me/Library/Application Support/CodeBot Dev",
    resourcesPath: "/Applications/Open Bot Code.app/Contents/Resources",
    appOrigins: ["codebot-app://app"],
    send,
  });

  it("gives every new core the app's folders before a renderer call can start velmd", async () => {
    const order: string[] = [];
    let releaseConfigure: () => void = () => {};
    const fake = fakeBridge((method) => {
      order.push(method);
      if (method === "velm:configure") return new Promise<null>((resolve) => (releaseConfigure = () => resolve(null)));
      return method === "velm:connect-info" ? { port: 1, token: "t" } : null;
    });
    const velm = attachVelm(fake.bridge, options());
    // The first renderer call configures first and waits for it.
    const info = velm.api.connectInfo();
    await flush();
    expect(order).toEqual(["velm:configure"]);
    releaseConfigure();
    await expect(info).resolves.toEqual({ port: 1, token: "t" });
    expect(fake.calls[0]).toEqual([
      "velm:configure",
      {
        userData: "/Users/me/Library/Application Support/CodeBot Dev",
        resourcesPath: "/Applications/Open Bot Code.app/Contents/Resources",
        appOrigins: ["codebot-app://app"],
      },
    ]);
    // Configured: the next call goes straight through.
    await velm.api.listBoards();
    expect(order).toEqual(["velm:configure", "velm:connect-info", "velm:list-boards"]);

    // The core restarts: it is configured again as soon as it is ready.
    fake.status("restarting");
    fake.status("starting");
    fake.status("ready");
    await flush();
    releaseConfigure();
    await flush();
    expect(order.filter((m) => m === "velm:configure")).toHaveLength(2);
    // Status and flush answers never wait for the folders.
    fake.status("restarting");
    await velm.api.status();
    expect(order.at(-1)).toBe("velm:status");
    velm.detach();
    expect(fake.listeners()).toBe(0);
  });

  it("goes on when the host refuses the folders, and fails like the call when the core is down", async () => {
    let refuse = true;
    const fake = fakeBridge((method) => {
      if (method === "velm:configure" && refuse) {
        throw new RustBridgeRpcError(-32603, "Stop Velm first.", { reason: "VELM_RUNNING" });
      }
      if (method === "velm:configure") throw new RustBridgeUnavailableError("down");
      return [];
    });
    const warn = vi.fn();
    const velm = attachVelm(fake.bridge, { ...options(), logger: { info() {}, warn } });
    await expect(velm.api.listBoards()).resolves.toEqual([]);
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("VELM_RUNNING"));
    refuse = false;
    fake.status("starting");
    await expect(velm.api.listBoards()).rejects.toBeInstanceOf(RustBridgeUnavailableError);
  });

  it("forwards the events and answers a flush itself when no window can", async () => {
    let window = true;
    const sent: [string, unknown][] = [];
    const fake = fakeBridge();
    attachVelm(
      fake.bridge,
      options((channel, payload) => {
        if (!window) return false;
        sent.push([channel, payload]);
        return true;
      }),
    );
    fake.emit("velm:changed", { state: "running" });
    fake.emit("velm:open-requested", { id: "notes", title: "Notes" });
    fake.emit("velm:flush-requested", { id: 4 });
    fake.emit("messaging:conn", { other: true });
    expect(sent).toEqual([
      ["velm:changed", { state: "running" }],
      ["velm:open-requested", { id: "notes", title: "Notes" }],
      ["velm:flush-requested", { id: 4 }],
    ]);
    expect(fake.calls).toEqual([]);
    window = false;
    fake.emit("velm:flush-requested", { id: 5 });
    await flush();
    expect(fake.calls).toEqual([["velm:flush-done", { id: 5, unsaved: false }]]);
  });

  it("stops velmd before quit and never throws", async () => {
    const fake = fakeBridge();
    const velm = attachVelm(fake.bridge, options());
    await velm.stopForQuit();
    expect(fake.calls).toEqual([["velm:stop", { flush: true }]]);

    const down = fakeBridge(() => {
      throw new RustBridgeUnavailableError("down");
    });
    const info = vi.fn();
    await expect(
      attachVelm(down.bridge, { ...options(), logger: { info, warn() {} } }).stopForQuit(),
    ).resolves.toBeUndefined();
    expect(info).toHaveBeenCalled();

    const hung = fakeBridge(() => new Promise(() => {}));
    const warn = vi.fn();
    await attachVelm(hung.bridge, { ...options(), logger: { info() {}, warn } }).stopForQuit(20);
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("did not stop in time"));
  });
});
