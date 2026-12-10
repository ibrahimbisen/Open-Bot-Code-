import {
  type CodeBotDesktopApi,
  type VelmConnectInfo,
  type VelmFlushRequest,
  type VelmPendingOpen,
  type VelmSaveFileInput,
  type VelmStatus,
  velmOffStatus,
} from "@codebot/contracts/ipc";
import { describe, expect, it, vi } from "vitest";
import { velmHost } from "./velm-port";

type VelmBridge = CodeBotDesktopApi["velm"];

const TOKEN = "f".repeat(64);
const COMMON = {
  enabled: true,
  supported: true,
  restarts: 0,
  lastProblem: null,
  dataDir: "/tmp/velm-test",
  webDir: null,
  binary: null,
} as const;
const RUNNING: VelmStatus = {
  ...COMMON,
  state: "running",
  port: 41234,
  url: "http://127.0.0.1:41234",
  version: "0.1.0",
  pid: 4242,
  generation: 3,
};
const CONNECT_INFO: VelmConnectInfo = {
  url: "http://127.0.0.1:41234",
  origin: "http://127.0.0.1:41234",
  port: 41234,
  token: TOKEN,
  generation: 3,
  version: "0.1.0",
};

function fakeBridge(overrides: Partial<VelmBridge> = {}) {
  const changed = new Set<(status: VelmStatus) => void>();
  const opened = new Set<(pending: VelmPendingOpen) => void>();
  const flushes = new Set<(request: VelmFlushRequest) => void>();
  const subscribe =
    <Value>(listeners: Set<(value: Value) => void>) =>
    (listener: (value: Value) => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    };
  const bridge = {
    status: vi.fn(async () => RUNNING),
    connectInfo: vi.fn(async () => CONNECT_INFO),
    restart: vi.fn(async (): Promise<VelmStatus> => ({ ...COMMON, state: "starting", restarting: true })),
    listBoards: vi.fn(async () => []),
    openBoard: vi.fn(async ({ id }: { id: string }) => ({ id, title: "Plan", path: `boards.html?board=${id}` })),
    newBoard: vi.fn(async () => ({ id: "b2", title: "Untitled board", path: "boards.html?board=b2" })),
    takePendingOpen: vi.fn(async (): Promise<VelmPendingOpen | null> => ({ id: "b3", title: "Later" })),
    flushDone: vi.fn(async () => ({ accepted: true })),
    saveFile: vi.fn(async (_input: VelmSaveFileInput) => ({ saved: true })),
    onChanged: vi.fn(subscribe(changed)),
    onOpenRequested: vi.fn(subscribe(opened)),
    onFlushRequested: vi.fn(subscribe(flushes)),
    ...overrides,
  } satisfies VelmBridge;
  return {
    bridge,
    emitStatus: (status: VelmStatus) => {
      for (const listener of changed) listener(status);
    },
    emitOpen: (pending: VelmPendingOpen) => {
      for (const listener of opened) listener(pending);
    },
    emitFlush: (request: VelmFlushRequest) => {
      for (const listener of flushes) listener(request);
    },
  };
}

function hostFor(bridge: VelmBridge) {
  const host = velmHost(bridge);
  if (!host) throw new Error("The bridge was refused.");
  return host;
}

describe("velmHost", () => {
  it("is missing when the bridge has no Velm group", () => {
    expect(velmHost(undefined)).toBeNull();
  });

  it("reads the connection details of velmd on this computer", async () => {
    await expect(hostFor(fakeBridge().bridge).connect()).resolves.toEqual({
      apiBase: "http://127.0.0.1:41234",
      token: TOKEN,
      generation: 3,
    });
  });

  it("refuses an address that is not this computer or a key Velm cannot use", async () => {
    const answers: VelmConnectInfo[] = [
      { ...CONNECT_INFO, url: "http://192.168.1.4:41234" },
      { ...CONNECT_INFO, url: "https://127.0.0.1:41234" },
      { ...CONNECT_INFO, url: "http://user:secret@127.0.0.1:41234" },
      { ...CONNECT_INFO, url: "not a url" },
      { ...CONNECT_INFO, token: "short" },
      { ...CONNECT_INFO, token: `${"a".repeat(32)} ${"b".repeat(32)}` },
      { ...CONNECT_INFO, token: "a".repeat(513) },
    ];
    for (const answer of answers) {
      const host = hostFor(fakeBridge({ connectInfo: async () => answer }).bridge);
      await expect(host.connect()).rejects.toThrow();
    }
  });

  it("maps every status of the host", async () => {
    const statusOf = (status: VelmStatus) => hostFor(fakeBridge({ status: async () => status }).bridge).status();

    await expect(statusOf(velmOffStatus("VELM_UNSUPPORTED", "Velm runs on macOS and Windows."))).resolves.toEqual({
      state: "disabled",
    });
    await expect(statusOf({ ...COMMON, state: "stopped" })).resolves.toEqual({ state: "stopped" });
    await expect(statusOf({ ...COMMON, state: "starting", restarting: false })).resolves.toEqual({ state: "starting" });
    await expect(statusOf(RUNNING)).resolves.toEqual({ state: "running", generation: 3 });
    await expect(
      statusOf({ ...COMMON, state: "failed", code: "VELMD_EXITED", message: "velmd stopped" }),
    ).resolves.toEqual({ state: "failed", message: "velmd stopped" });
  });

  it("hands a file to save to the app and reads whether it was saved", async () => {
    const saveFile = vi.fn(async (_input: VelmSaveFileInput) => ({ saved: true }));
    const host = hostFor(fakeBridge({ saveFile }).bridge);
    const bytes = Uint8Array.from([1, 2, 3]);
    await expect(host.saveFile?.({ name: "Plan.csv", mime: "text/csv", bytes })).resolves.toBe(true);
    expect(saveFile).toHaveBeenCalledWith({ name: "Plan.csv", mime: "text/csv", bytes });
    saveFile.mockResolvedValueOnce({ saved: false });
    await expect(host.saveFile?.({ name: "Plan.csv", mime: "text/csv", bytes })).resolves.toBe(false);

    const older = fakeBridge().bridge;
    Reflect.deleteProperty(older, "saveFile");
    expect(hostFor(older).saveFile).toBeUndefined();
  });

  it("sends the parameters the core expects and passes on the boards it gets back", async () => {
    const velm = fakeBridge();
    const host = hostFor(velm.bridge);

    await expect(host.openBoard("b1")).resolves.toEqual({ id: "b1", title: "Plan" });
    await expect(host.newBoard(null)).resolves.toEqual({ id: "b2", title: "Untitled board" });
    await host.newBoard("Roadmap");
    await expect(host.takePendingOpen()).resolves.toBe("b3");

    expect(velm.bridge.openBoard).toHaveBeenCalledWith({ id: "b1" });
    expect(velm.bridge.newBoard).toHaveBeenNthCalledWith(1, {});
    expect(velm.bridge.newBoard).toHaveBeenNthCalledWith(2, { title: "Roadmap" });
  });

  it("treats a failed pending-open call as nothing to open", async () => {
    const host = hostFor(
      fakeBridge({ takePendingOpen: async () => Promise.reject(new Error("The core is not ready.")) }).bridge,
    );

    await expect(host.takePendingOpen()).resolves.toBeNull();
  });

  it("passes on status changes, open requests and flush requests", () => {
    const velm = fakeBridge();
    const host = hostFor(velm.bridge);
    const statuses = vi.fn();
    const opens = vi.fn();
    const flushes = vi.fn();
    const stops = [host.onStatus(statuses), host.onOpenRequest(opens), host.onFlushRequest(flushes)];

    velm.emitStatus({ ...RUNNING, generation: 4 });
    velm.emitOpen({ id: "b5", title: "Next" });
    velm.emitFlush({ id: 12 });

    expect(statuses).toHaveBeenCalledWith({ state: "running", generation: 4 });
    expect(opens).toHaveBeenCalledWith("b5");
    expect(flushes).toHaveBeenCalledWith(12);

    for (const stop of stops) stop();
    velm.emitOpen({ id: "b6", title: "After" });
    expect(opens).toHaveBeenCalledTimes(1);
  });

  it("answers a flush with the id and the unsaved flag", async () => {
    const velm = fakeBridge();

    await hostFor(velm.bridge).flushDone(12, true);

    expect(velm.bridge.flushDone).toHaveBeenCalledWith({ id: 12, unsaved: true });
  });
});
