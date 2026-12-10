import { describe, expect, it, vi } from "vitest";
import { velmOffStatus } from "../../../../packages/contracts/src/ipc-velm";
import { createMockVelm } from "../../../../src/renderer/src/preview/mock-velm";
import type { TauriGlobal } from "./tauri-global";
import { useVelmGroup, type VelmParts, velmGroup } from "./velm-group";

const RUNNING = {
  state: "running",
  port: 51234,
  url: "http://127.0.0.1:51234",
  version: "0.4.0",
  pid: 4242,
  generation: 1,
  enabled: true,
  supported: true,
  restarts: 0,
  lastProblem: null,
  dataDir: "/tmp/data/velm",
  webDir: null,
  binary: null,
};

const STOPPED = { ...RUNNING, state: "stopped" };

function tauriAnswering(answer: () => Promise<unknown>) {
  const invoke = vi.fn((_command: string, _args?: unknown) => answer());
  const tauri: TauriGlobal = { core: { invoke }, event: { listen: vi.fn() } };
  return { tauri, invoke };
}

const realGroup: VelmParts = { velm: createMockVelm(), onOpenSettings: vi.fn(() => () => undefined) };

describe("the Velm parts of the Tauri shell", () => {
  it("takes the real group in the main window while the shell's Velm host is on", async () => {
    for (const status of [RUNNING, STOPPED, { ...STOPPED, state: "starting", restarting: false }]) {
      const { tauri, invoke } = tauriAnswering(async () => status);
      const load = vi.fn(async () => realGroup);
      expect(await velmGroup(tauri, "main", load)).toBe(realGroup);
      expect(invoke).toHaveBeenCalledWith("ipc_invoke", { channel: "velm:status", args: [] });
      expect(load).toHaveBeenCalledTimes(1);
    }
  });

  it("keeps the mock while Velm is off, unknown or refused, and outside the main window", async () => {
    const cases: [label: string | undefined, answer: () => Promise<unknown>][] = [
      ["main", async () => velmOffStatus("VELM_DISABLED", "Velm is off.")],
      ["main", async () => velmOffStatus("VELM_UNSUPPORTED", "Not on this system.")],
      ["main", async () => ({ state: "running" })],
      ["main", () => Promise.reject("channel not implemented in the Rust shell: velm:status")],
      ["chat-1", async () => RUNNING],
      [undefined, async () => RUNNING],
    ];
    for (const [label, answer] of cases) {
      const { tauri } = tauriAnswering(answer);
      const load = vi.fn(async () => realGroup);
      expect(await velmGroup(tauri, label, load)).toBeNull();
      expect(load).not.toHaveBeenCalled();
    }
    const load = vi.fn(async () => realGroup);
    expect(await velmGroup(undefined, "main", load)).toBeNull();
    expect(load).not.toHaveBeenCalled();
  });

  it("puts the real group and the app's settings event into the mock and leaves the rest of the mock alone", () => {
    const explorer = { list: vi.fn() };
    const mockOpenSettings = vi.fn(() => () => undefined);
    const api = { velm: createMockVelm(), onOpenSettings: mockOpenSettings, explorer };
    useVelmGroup(api, realGroup);
    expect(api.velm).toBe(realGroup.velm);
    expect(api.onOpenSettings).toBe(realGroup.onOpenSettings);
    expect(api.explorer).toBe(explorer);
    expect(mockOpenSettings).not.toHaveBeenCalled();
  });
});
