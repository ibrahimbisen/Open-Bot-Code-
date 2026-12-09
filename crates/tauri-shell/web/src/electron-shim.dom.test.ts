import { afterEach, describe, expect, it, vi } from "vitest";
import { normalizeMessage } from "../../../../packages/user-errors/src/reference";
import { ipcRenderer, remoteMethodError } from "./electron-shim";

type EventCallback = (event: { payload: unknown }) => void;

/** The shim subscribes to `codebot://ipc` once per page, so the callback it gave stays valid for every later test. */
let callback: EventCallback | undefined;

function installTauri(invoke: (cmd: string, args?: unknown) => Promise<unknown>): { emit: (payload: unknown) => void } {
  const listen = vi.fn((name: string, cb: EventCallback) => {
    expect(name).toBe("codebot://ipc");
    callback = cb;
    return Promise.resolve(() => {});
  });
  Object.assign(window, { __TAURI__: { core: { invoke }, event: { listen } } });
  return { emit: (payload) => callback?.({ payload }) };
}

describe("the Electron shim of the Tauri shell", () => {
  afterEach(() => {
    Reflect.deleteProperty(window, "__TAURI__");
  });

  it("sends every invoke to ipc_invoke with the channel and all arguments", async () => {
    const invoke = vi.fn(() => Promise.resolve({ ok: true }));
    installTauri(invoke);
    await expect(ipcRenderer.invoke("explorer:list", { serverId: "local" }, 2)).resolves.toEqual({ ok: true });
    expect(invoke).toHaveBeenCalledWith("ipc_invoke", { channel: "explorer:list", args: [{ serverId: "local" }, 2] });
  });

  it("rejects like Electron, so the renderer's error text rules keep working", async () => {
    installTauri(() => Promise.reject("serverId is required."));
    const error = await ipcRenderer.invoke("storage:get-machine-load", {}).catch((e: unknown) => e);
    if (!(error instanceof Error)) throw new Error("the shim must reject with an Error");
    expect(error.message).toBe("Error invoking remote method 'storage:get-machine-load': Error: serverId is required.");
    expect(normalizeMessage(error)).toBe("serverId is required.");
    expect(remoteMethodError("a:b", new Error("x")).message).toBe("Error invoking remote method 'a:b': Error: x");
    expect(remoteMethodError("a:b", { code: 1 }).message).toBe(
      "Error invoking remote method 'a:b': Error: {\"code\":1}",
    );
  });

  it("carries the velm group: calls to ipc_invoke, and the three events to their listeners", async () => {
    const invoke = vi.fn(() => Promise.resolve({ state: "disabled" }));
    const { emit } = installTauri(invoke);
    await ipcRenderer.invoke("velm:status");
    expect(invoke).toHaveBeenCalledWith("ipc_invoke", { channel: "velm:status", args: [] });
    const seen: [string, unknown][] = [];
    const channels = ["velm:changed", "velm:open-requested", "velm:flush-requested"];
    const listeners = channels.map((channel) => {
      const listener = (_event: unknown, value: unknown) => seen.push([channel, value]);
      ipcRenderer.on(channel, listener);
      return listener;
    });
    emit({ channel: "velm:changed", value: { state: "running" } });
    emit({ channel: "velm:open-requested", value: { id: "plan", title: "Plan" } });
    emit({ channel: "velm:flush-requested", value: { id: 1 } });
    channels.forEach((channel, index) => {
      const listener = listeners[index];
      if (listener) ipcRenderer.removeListener(channel, listener);
    });
    expect(seen).toEqual([
      ["velm:changed", { state: "running" }],
      ["velm:open-requested", { id: "plan", title: "Plan" }],
      ["velm:flush-requested", { id: 1 }],
    ]);
  });

  it("delivers codebot://ipc events to the listeners of their channel until they are removed", () => {
    const { emit } = installTauri(() => Promise.resolve(null));
    const seen: unknown[] = [];
    const listener = (_event: unknown, value: unknown) => seen.push(value);
    ipcRenderer.on("update:event", listener);
    emit({ channel: "update:event", value: { state: "idle" } });
    emit({ channel: "explorer:changed", value: "other channel" });
    ipcRenderer.removeListener("update:event", listener);
    emit({ channel: "update:event", value: "after removal" });
    expect(seen).toEqual([{ state: "idle" }]);
  });
});
