// @vitest-environment node

// The app wiring of application-services.ts for two Rust parts (all off by default):
// - `useRustWorkflows(readyRustBridge)`: workflow plans and project rules get the sidecar only while it is ready and
//   CODEBOT_RUST_WORKFLOWS is on.
// - `attachRustBrowserEgress(exit)`: the Rust browser host's `egress.open` events get a member stream from
//   `BrowserEgressHost.exit`, or an immediate `egressRefuse`.
// - `rustVelmForApp` and `velmRendererSender`: Velm (CODEBOT_VELM with CODEBOT_RUST_CORE) gets the app's folders
//   before the first renderer call, its events reach the main window checked, and it stops before quit.
import { createServer, type Server, type Socket } from "node:net";
import { PassThrough } from "node:stream";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BrowserEgressRefusedError } from "../browser-egress-mux";
import type { BrowserEgressRefusal, BrowserHostEvent } from "./browser";
import type { RustBridgeClient, RustEventListener } from "./client";
import {
  attachRustBrowserEgress,
  readyRustBridge,
  rustVelmForApp,
  SYSTEM_KEY_STORE_ARGUMENT,
  sidecarArguments,
  startRustBridge,
  stopRustBridge,
  velmRendererSender,
} from "./index";
import { VELM_EVENTS } from "./velm";
import { sharedWorkflowsRpc, useRustWorkflows } from "./workflows";

vi.mock("electron", () => ({ ipcMain: { handle() {} } }));

const CORE_ON = { CODEBOT_RUST_CORE: "1", CODEBOT_RUST_CORE_BIN: "/x" };

function fakeClient(status: string): RustBridgeClient {
  const fake = { status, start: async () => {}, stop: async () => {}, request: async () => null };
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stand-in with only what the wiring reads.
  return fake as unknown as RustBridgeClient;
}

afterEach(async () => {
  useRustWorkflows(null);
  await stopRustBridge();
});

describe("sidecarArguments (review W-11)", () => {
  it("lets the sidecar use the system key store only when the app itself asks", () => {
    expect(SYSTEM_KEY_STORE_ARGUMENT).toBe("--system-key-store");
    expect(sidecarArguments({})).toEqual([]);
    expect(sidecarArguments({ systemKeyStore: false })).toEqual([]);
    expect(sidecarArguments({ systemKeyStore: true })).toEqual([SYSTEM_KEY_STORE_ARGUMENT]);
  });
});

describe("readyRustBridge and useRustWorkflows", () => {
  it("gives the workflow services the sidecar only while it is ready and the flag is on", async () => {
    useRustWorkflows(readyRustBridge);
    const flagOn = { CODEBOT_RUST_WORKFLOWS: "1" };
    // Nothing started (CODEBOT_RUST_CORE off): the TypeScript code runs.
    expect(readyRustBridge()).toBeUndefined();
    expect(sharedWorkflowsRpc(flagOn)).toBeNull();

    const client = fakeClient("ready");
    await startRustBridge({ env: CORE_ON, createClient: () => client });
    expect(readyRustBridge()).toBe(client);
    expect(sharedWorkflowsRpc(flagOn)).toBe(client);
    // The flag is off by default.
    expect(sharedWorkflowsRpc({})).toBeNull();

    await stopRustBridge();
    expect(readyRustBridge()).toBeUndefined();
    expect(sharedWorkflowsRpc(flagOn)).toBeNull();
  });

  it("does not hand out a sidecar that is still starting", async () => {
    useRustWorkflows(readyRustBridge);
    await startRustBridge({ env: CORE_ON, createClient: () => fakeClient("starting") });
    expect(readyRustBridge()).toBeUndefined();
    expect(sharedWorkflowsRpc({ CODEBOT_RUST_WORKFLOWS: "1" })).toBeNull();
  });
});

class FakeBrowserHost {
  readonly listeners: ((event: BrowserHostEvent) => void)[] = [];
  readonly refused: [string, BrowserEgressRefusal][] = [];

  onEvent(listener: (event: BrowserHostEvent) => void): void {
    this.listeners.push(listener);
  }

  async egressRefuse(requestId: string, reason: BrowserEgressRefusal): Promise<{ refused: boolean }> {
    this.refused.push([requestId, reason]);
    return { refused: true };
  }

  emit(event: BrowserHostEvent): void {
    for (const listener of this.listeners) listener(event);
  }
}

function egressOpen(requestId: string, bridge: string): BrowserHostEvent {
  return { kind: "egress.open", requestId, memberId: "member-1", host: "example.com", port: 443, bridge, token: "t" };
}

async function until(check: () => boolean): Promise<void> {
  for (let i = 0; i < 200 && !check(); i += 1) await new Promise((done) => setTimeout(done, 10));
  expect(check()).toBe(true);
}

/** A loopback bridge like the host's `BridgeLink`: it collects what each connection sends. */
async function loopbackBridge(): Promise<{ server: Server; address: string; received: () => string }> {
  let text = "";
  const sockets: Socket[] = [];
  const server = createServer((socket) => {
    sockets.push(socket);
    socket.on("data", (chunk: Buffer) => {
      text += chunk.toString("utf8");
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const bound = server.address();
  const port = typeof bound === "object" && bound !== null ? bound.port : 0;
  server.on("close", () => {
    for (const socket of sockets) socket.destroy();
  });
  return { server, address: `127.0.0.1:${port}`, received: () => text };
}

describe("attachRustBrowserEgress", () => {
  it("is null without a Rust browser host (CODEBOT_RUST_BROWSER off)", () => {
    const exit = vi.fn();
    expect(attachRustBrowserEgress(exit, undefined)).toBeNull();
    expect(attachRustBrowserEgress(exit)).toBeNull();
    expect(exit).not.toHaveBeenCalled();
  });

  it("opens the member stream through the given exit and pipes it to the host's bridge", async () => {
    const host = new FakeBrowserHost();
    const bridge = await loopbackBridge();
    const stream = new PassThrough();
    const exit = vi.fn((_memberId: string) => async (target: { host: string; port: number }) => {
      expect(target).toEqual({ host: "example.com", port: 443 });
      return { stream, early: Buffer.from("early ") };
    });
    const egress = attachRustBrowserEgress(exit, host);
    expect(egress).not.toBeNull();
    host.emit(egressOpen("r1", bridge.address));
    await until(() => bridge.received().startsWith("t r1\nearly "));
    stream.write("from the member");
    await until(() => bridge.received() === "t r1\nearly from the member");
    expect(exit).toHaveBeenCalledWith("member-1");
    expect(egress?.links).toBe(1);
    expect(host.refused).toEqual([]);
    egress?.close();
    expect(egress?.links).toBe(0);
    await new Promise<void>((done) => bridge.server.close(() => done()));
  });

  it("refuses at once when the member is offline, the bridge is not loopback, or the bridge is closed", async () => {
    const host = new FakeBrowserHost();
    const offline = vi.fn((_memberId: string) => async () => {
      throw new BrowserEgressRefusedError("closed");
    });
    const egress = attachRustBrowserEgress(offline, host);
    host.emit(egressOpen("r1", "127.0.0.1:9"));
    host.emit(egressOpen("r2", "10.0.0.1:9"));
    await until(() => host.refused.length === 2);
    expect(host.refused).toEqual(
      expect.arrayContaining([
        ["r1", "closed"],
        ["r2", "connect"],
      ]),
    );
    egress?.close();
    host.emit(egressOpen("r3", "127.0.0.1:9"));
    await until(() => host.refused.length === 3);
    expect(host.refused[2]).toEqual(["r3", "closed"]);
    // Other host events are not egress opens.
    host.emit({ kind: "tab.closed", tabId: "x" });
    expect(host.refused).toHaveLength(3);
  });
});

const VELM_STATUS = {
  state: "stopped",
  enabled: true,
  supported: true,
  restarts: 0,
  lastProblem: null,
  dataDir: "/u/velm",
  webDir: null,
  binary: null,
};

class FakeVelmCore {
  readonly status = "ready";
  readonly calls: [string, unknown][] = [];
  readonly events = new Set<RustEventListener>();
  async request(method: string, params?: unknown): Promise<unknown> {
    this.calls.push([method, params]);
    if (method === "velm:connect-info") {
      const url = "http://127.0.0.1:5000";
      return { url, origin: url, port: 5000, token: "a".repeat(64), generation: 1, version: null };
    }
    return VELM_STATUS;
  }
  onEvent(listener: RustEventListener): () => void {
    this.events.add(listener);
    return () => this.events.delete(listener);
  }
  onStatus(): () => void {
    return () => undefined;
  }
  emit(name: string, payload: unknown): void {
    for (const listener of this.events) listener(name, payload);
  }
}

function fakeWindow() {
  const sent: unknown[][] = [];
  const window = {
    isDestroyed: () => false,
    webContents: {
      isDestroyed: () => false,
      isLoadingMainFrame: () => false,
      mainFrame: { isDestroyed: () => false, detached: false },
      send: (channel: string, ...args: unknown[]) => sent.push([channel, ...args]),
    },
  };
  return { window, sent };
}

describe("rustVelmForApp", () => {
  it("is off by default, on Linux, and without the Rust core, and says why", async () => {
    const warnings: string[] = [];
    const logger = { info: () => undefined, warn: (message: string) => warnings.push(message) };
    const base = { userData: "/u", send: () => true, logger };
    const off = rustVelmForApp({ ...base, env: {}, platform: "darwin" });
    expect(off.api).toBeNull();
    expect(off.offStatus).toMatchObject({ state: "disabled", code: "VELM_DISABLED", enabled: false });
    expect(JSON.stringify(off.offStatus)).toContain("CODEBOT_VELM=1");
    const linux = rustVelmForApp({ ...base, env: { CODEBOT_VELM: "1" }, platform: "linux" });
    expect(linux.offStatus).toMatchObject({ state: "disabled", code: "VELM_UNSUPPORTED", supported: false });
    const noCore = rustVelmForApp({ ...base, env: { CODEBOT_VELM: "1" }, platform: "darwin" });
    expect(noCore.offStatus).toMatchObject({ state: "disabled", code: "VELM_DISABLED" });
    expect(JSON.stringify(noCore.offStatus)).toContain("CODEBOT_RUST_CORE=1");
    expect(warnings).toEqual(["Velm needs the Rust core: CODEBOT_VELM is on, but CODEBOT_RUST_CORE is off."]);
    await expect(noCore.stopForQuit()).resolves.toBeUndefined();
  });

  it("gives the core the app's folders before the first call, forwards events, and stops before quit", async () => {
    const core = new FakeVelmCore();
    const sent: [string, unknown][] = [];
    const velm = rustVelmForApp({
      userData: "/u",
      resourcesPath: "/r",
      send: (channel, payload) => {
        sent.push([channel, payload]);
        return true;
      },
      env: { CODEBOT_VELM: "1", CODEBOT_RUST_CORE: "1" },
      platform: "win32",
      // biome-ignore lint/nursery/noUnsafeTypeAssertion: a stand-in with only what the Velm wiring reads.
      getBridge: () => core as unknown as RustBridgeClient,
    });
    if (!velm.api) throw new Error("Velm should be on.");
    expect(velm.offStatus).toBeNull();
    const connection = await velm.api.connectInfo();
    expect(connection.url).toBe("http://127.0.0.1:5000");
    expect(core.calls.map(([method]) => method)).toEqual(["velm:configure", "velm:connect-info"]);
    expect(core.calls[0]?.[1]).toMatchObject({ userData: "/u", resourcesPath: "/r" });
    core.emit("velm:changed", VELM_STATUS);
    core.emit("velm:open-requested", { id: "plan", title: "Plan" });
    expect(sent).toEqual([
      ["velm:changed", VELM_STATUS],
      ["velm:open-requested", { id: "plan", title: "Plan" }],
    ]);
    await velm.stopForQuit(2_000);
    expect(core.calls.at(-1)).toEqual(["velm:stop", { flush: true }]);
    velm.detach();
    core.emit("velm:changed", VELM_STATUS);
    expect(sent).toHaveLength(2);
  });
});

describe("velmRendererSender", () => {
  it("uses the core's event names, which are the channels of the velm group", () => {
    expect([VELM_EVENTS.changed, VELM_EVENTS.openRequested, VELM_EVENTS.flushRequested]).toEqual([
      IPC_ENDPOINTS.velm.changed.channel,
      IPC_ENDPOINTS.velm.openRequested.channel,
      IPC_ENDPOINTS.velm.flushRequested.channel,
    ]);
  });

  it("sends checked Velm events to the main window, and nothing else", () => {
    const { window, sent } = fakeWindow();
    const send = velmRendererSender(() => window);
    expect(send("velm:changed", VELM_STATUS)).toBe(true);
    expect(send("velm:open-requested", { id: "plan", title: "Plan" })).toBe(true);
    expect(send("velm:flush-requested", { id: 2 })).toBe(true);
    expect(sent).toEqual([
      ["velm:changed", VELM_STATUS],
      ["velm:open-requested", { id: "plan", title: "Plan" }],
      ["velm:flush-requested", { id: 2 }],
    ]);
    // A broken payload, another event, or no window: not sent (the flush is then answered in main).
    expect(send("velm:changed", { ...VELM_STATUS, state: "paused" })).toBe(false);
    expect(send("velm:flush-requested", { id: "2" })).toBe(false);
    expect(send("velm:connect-info", {})).toBe(false);
    expect(velmRendererSender(() => null)("velm:flush-requested", { id: 3 })).toBe(false);
    expect(sent).toHaveLength(3);
  });
});
