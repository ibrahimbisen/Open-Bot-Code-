// @vitest-environment node

import { IPC_ENDPOINTS, type VelmSaveFileInput, velmOffStatus } from "@codebot/contracts/ipc";
import { referenceCarrierName } from "@codebot/user-errors";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RustVelmCalls } from "../rust-bridge";
import { velmIpcHandlers } from "./velm-handlers";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

interface SenderFrame {
  readonly url: string;
}

const MAIN_FRAME: SenderFrame = { url: "codebot-app://app/index.html" };
const VELM_FRAME: SenderFrame = { url: "codebot-app://app/velm/boards.html?board=plan&embed=1" };
const MAIN_WINDOW = { isDestroyed: () => false, webContents: { id: 1, mainFrame: MAIN_FRAME } };
const OFF = velmOffStatus("VELM_DISABLED", "Velm is off. Set CODEBOT_VELM=1 to turn it on.");
const OPENED = { id: "plan", title: "Plan", path: "boards.html?board=plan" };

type VelmApi = NonNullable<RustVelmCalls["api"]>;

function fakeApi() {
  const calls: unknown[][] = [];
  const api: VelmApi = {
    status: async () => OFF,
    connectInfo: async () => {
      calls.push(["connectInfo"]);
      const url = "http://127.0.0.1:5";
      return { url, origin: url, port: 5, token: "t".repeat(64), generation: 1, version: null };
    },
    restart: async () => OFF,
    listBoards: async () => [],
    openBoard: async (id) => {
      calls.push(["openBoard", id]);
      return OPENED;
    },
    newBoard: async (title) => {
      calls.push(["newBoard", title]);
      return OPENED;
    },
    takePendingOpen: async () => ({ id: "plan", title: "Plan" }),
    flushDone: async (id, unsaved) => {
      calls.push(["flushDone", id, unsaved]);
      return { accepted: true };
    },
  };
  return { api, calls };
}

const EXPORTS = [
  { name: "Plan.png", mime: "image/png", bytes: new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) },
  { name: "Plan.pdf", mime: "application/pdf", bytes: new TextEncoder().encode("%PDF-1.7\n") },
  {
    name: "Plan.svg",
    mime: "image/svg+xml",
    bytes: new TextEncoder().encode("<svg xmlns='http://www.w3.org/2000/svg'/>"),
  },
  { name: "Plan.csv", mime: "text/csv", bytes: new TextEncoder().encode("Type,Text\nsticky,Çalışma\n") },
  { name: "Plan.velm", mime: "application/octet-stream", bytes: new Uint8Array([0, 1, 2, 255]) },
] as const;

function register(velm: RustVelmCalls, saveFile = vi.fn(async (_input: VelmSaveFileInput) => ({ saved: true }))) {
  const { velm: group } = velmIpcHandlers({ velm, getMainWindow: () => MAIN_WINDOW, saveFile });
  const channels = new Map(Object.entries(IPC_ENDPOINTS.velm).map(([name, endpoint]) => [name, endpoint.channel]));
  for (const [name, bind] of Object.entries(group)) bind(channels.get(name) ?? name);
  const call = (channel: string, payload?: unknown, frame: SenderFrame = MAIN_FRAME, senderId = 1) => {
    const listener = registrations.get(channel);
    if (!listener) throw new Error(`No listener on ${channel}.`);
    return listener({ senderFrame: frame, sender: { id: senderId } }, payload);
  };
  return { call, saveFile };
}

beforeEach(() => registrations.clear());

describe("velm IPC handlers", () => {
  it("bind every request of the group and nothing else", () => {
    register({ api: null, offStatus: OFF });
    expect([...registrations.keys()].sort()).toEqual(
      [
        "velm:connect-info",
        "velm:flush-done",
        "velm:list-boards",
        "velm:new-board",
        "velm:open-board",
        "velm:restart",
        "velm:save-file",
        "velm:status",
        "velm:take-pending-open",
      ].sort(),
    );
  });

  it("say why Velm is off, and refuse the calls that need it", async () => {
    const { call } = register({ api: null, offStatus: OFF });
    expect(await call("velm:status")).toEqual(OFF);
    expect(await call("velm:take-pending-open")).toBeNull();
    expect(await call("velm:flush-done", { id: 1, unsaved: false })).toEqual({ accepted: false });
    for (const channel of ["velm:connect-info", "velm:restart", "velm:list-boards"]) {
      await expect(async () => call(channel)).rejects.toThrow("Velm is off. Set CODEBOT_VELM=1");
    }
    await expect(async () => call("velm:open-board", { id: "plan" })).rejects.toThrow("Velm is off");
  });

  it("pass decoded, clean payloads to the running Velm", async () => {
    const { api, calls } = fakeApi();
    const { call } = register({ api, offStatus: null });
    expect(await call("velm:open-board", { id: "plan", extra: "dropped" })).toEqual(OPENED);
    await call("velm:new-board", { title: "Ideas" });
    await call("velm:new-board", {});
    await call("velm:new-board");
    expect(await call("velm:flush-done", { id: 4, unsaved: true })).toEqual({ accepted: true });
    expect(await call("velm:take-pending-open")).toEqual({ id: "plan", title: "Plan" });
    expect(calls).toEqual([
      ["openBoard", "plan"],
      ["newBoard", "Ideas"],
      ["newBoard", undefined],
      ["newBoard", undefined],
      ["flushDone", 4, true],
    ]);
  });

  it("refuse bad payloads before Velm sees them", async () => {
    const { api, calls } = fakeApi();
    const { call } = register({ api, offStatus: null });
    for (const [channel, payload] of [
      ["velm:open-board", {}],
      ["velm:open-board", { id: "" }],
      ["velm:open-board", { id: "a\u0000b" }],
      ["velm:open-board", { id: "x".repeat(1_025) }],
      ["velm:new-board", { title: 7 }],
      ["velm:new-board", { title: "x".repeat(1_001) }],
      ["velm:new-board", null],
      ["velm:flush-done", { id: 1 }],
      ["velm:flush-done", { id: -1, unsaved: false }],
    ] as const) {
      expect(() => call(channel, payload)).toThrow("invalid");
    }
    expect(calls).toEqual([]);
  });

  it("answer only the main frame of the main window: the token of velmd is in connectInfo", async () => {
    const { api, calls } = fakeApi();
    const { call } = register({ api, offStatus: null });
    expect(() => call("velm:connect-info", undefined, VELM_FRAME)).toThrow("outside the main window");
    expect(() => call("velm:connect-info", undefined, MAIN_FRAME, 2)).toThrow("outside the main window");
    expect(() => call("velm:open-board", { id: "plan" }, MAIN_FRAME, 2)).toThrow("outside the main window");
    expect(calls).toEqual([]);
    await call("velm:connect-info");
    expect(calls).toEqual([["connectInfo"]]);
  });

  it("hand each of Velm's five export formats to the save dialog, also while velmd is off", async () => {
    const { call, saveFile } = register({ api: null, offStatus: OFF });
    for (const file of EXPORTS) {
      expect(await call("velm:save-file", { ...file, extra: "dropped" })).toEqual({ saved: true });
    }
    expect(saveFile.mock.calls.map(([input]) => input)).toEqual(EXPORTS.map((file) => ({ ...file })));
    saveFile.mockResolvedValueOnce({ saved: false });
    expect(await call("velm:save-file", EXPORTS[0])).toEqual({ saved: false });
    const denied = Object.assign(new Error("EACCES: permission denied, open '/Locked/Plan.png'"), { code: "EACCES" });
    saveFile.mockRejectedValueOnce(denied);
    const failure = await (async () => call("velm:save-file", EXPORTS[0]))().catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(Error);
    expect(failure).toMatchObject({ name: referenceCarrierName("errno/EACCES"), message: denied.message });
    expect(failure instanceof Error ? failure.cause : null).toBe(denied);
  });

  it("refuse a file to save that names a folder, has no usable name or type, or is too large", () => {
    const { call, saveFile } = register({ api: null, offStatus: OFF });
    const png = EXPORTS[0];
    const tooLarge = { byteLength: 512 * 1024 * 1024 + 1 };
    Object.setPrototypeOf(tooLarge, Uint8Array.prototype);
    for (const payload of [
      { ...png, name: "../Plan.png" },
      { ...png, name: "folder/Plan.png" },
      { ...png, name: "C:\\Plan.png" },
      { ...png, name: ".hidden.png" },
      { ...png, name: "" },
      { ...png, name: " Plan.png" },
      { ...png, name: "Plan\u0000.png" },
      { ...png, name: "CON.png" },
      { ...png, name: `${"x".repeat(197)}.png` },
      { ...png, mime: "image/png; charset=x" },
      { ...png, mime: "" },
      { ...png, bytes: [1, 2, 3] },
      { ...png, bytes: new ArrayBuffer(4) },
      { ...png, bytes: tooLarge },
      { name: "Plan.png", mime: "image/png" },
      null,
    ]) {
      expect(() => call("velm:save-file", payload)).toThrow("invalid");
    }
    expect(saveFile).not.toHaveBeenCalled();
  });

  it("save files only for the main frame of the main window", () => {
    const { call, saveFile } = register({ api: null, offStatus: OFF });
    expect(() => call("velm:save-file", EXPORTS[0], VELM_FRAME)).toThrow("outside the main window");
    expect(() => call("velm:save-file", EXPORTS[0], MAIN_FRAME, 2)).toThrow("outside the main window");
    expect(saveFile).not.toHaveBeenCalled();
  });
});
