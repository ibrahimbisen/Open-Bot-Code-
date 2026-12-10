import { afterEach, describe, expect, it, vi } from "vitest";
import { errorReference, normalizeMessage } from "../../../../packages/user-errors/src/reference";
import { ipcRenderer, remoteMethodError } from "./electron-shim";

type EventCallback = (event: { payload: unknown }) => void;
type Invoke = (cmd: string, args?: unknown, options?: unknown) => Promise<unknown>;

/** The shim subscribes to `codebot://ipc` once per page, so the callback it gave stays valid for every later test. */
let callback: EventCallback | undefined;

/**
 * Tauri's globals as a webview has them: the API object and the internals with this webview's label. `keep: false` for
 * a fresh copy of the shim, which must not take the callback of the page's shim away from the other tests.
 */
function installTauri(invoke: Invoke, label: string | null = "main", keep = true) {
  const listen = vi.fn((name: string, cb: EventCallback, _options?: unknown) => {
    expect(name).toBe("codebot://ipc");
    if (keep) callback = cb;
    return Promise.resolve(() => {});
  });
  Object.assign(window, { __TAURI__: { core: { invoke }, event: { listen } } });
  if (label !== null) Object.assign(window, { __TAURI_INTERNALS__: { metadata: { currentWebview: { label } } } });
  return { emit: (payload: unknown) => callback?.({ payload }), listen };
}

/** A new copy of the shim, which has not subscribed yet. */
async function freshShim(): Promise<typeof import("./electron-shim")> {
  vi.resetModules();
  return import("./electron-shim");
}

const SAVE = { name: "Plan – Q3 #2.png", mime: "image/png", bytes: new Uint8Array([137, 80, 78, 71]) };

describe("the Electron shim of the Tauri shell", () => {
  afterEach(() => {
    Reflect.deleteProperty(window, "__TAURI__");
    Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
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
    expect(remoteMethodError("browser:open", "TypeError: Invalid URL").message).toBe(
      "Error invoking remote method 'browser:open': TypeError: Invalid URL",
    );
    expect(remoteMethodError("a:b", { code: 1 }).message).toBe(
      "Error invoking remote method 'a:b': Error: {\"code\":1}",
    );
  });

  it("keeps the reference of an error, as Electron's withReference sends it", async () => {
    installTauri(() => Promise.reject("Error[ref:errno/EACCES]: permission denied, open '/x'"));
    const error = await ipcRenderer.invoke("explorer:write", {}).catch((e: unknown) => e);
    if (!(error instanceof Error)) throw new Error("the shim must reject with an Error");
    expect(error.message).toBe(
      "Error invoking remote method 'explorer:write': Error[ref:errno/EACCES]: permission denied, open '/x'",
    );
    expect(errorReference(error)).toBe("errno/EACCES");
    expect(normalizeMessage(error)).toBe("permission denied, open '/x'");
    expect(remoteMethodError("a:b", "Error[ref:bad ref]: x").message).toBe(
      "Error invoking remote method 'a:b': Error: Error[ref:bad ref]: x",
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

  it("listens with its own webview as the target, so events sent to another window never arrive (QA-5)", async () => {
    const { listen } = installTauri(() => Promise.resolve(null), "chat-1", false);
    const shim = await freshShim();
    shim.ipcRenderer.on("velm:changed", () => {});
    shim.ipcRenderer.on("explorer:changed", () => {});
    expect(listen).toHaveBeenCalledTimes(1);
    expect(listen).toHaveBeenCalledWith("codebot://ipc", expect.any(Function), { target: "chat-1" });
  });

  it("does not listen at all when the webview label is missing", async () => {
    const { listen } = installTauri(() => Promise.resolve(null), null, false);
    const shim = await freshShim();
    expect(() => shim.ipcRenderer.on("velm:changed", () => {})).toThrow("Tauri webview label is missing");
    expect(listen).not.toHaveBeenCalled();
  });

  it("sends velm:save-file to velm_save_file: the bytes as the raw body, the name and MIME type in headers", async () => {
    const invoke = vi.fn<Invoke>(() => Promise.resolve({ saved: true }));
    installTauri(invoke);
    await expect(ipcRenderer.invoke("velm:save-file", SAVE)).resolves.toEqual({ saved: true });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("velm_save_file", SAVE.bytes, {
      headers: { "x-velm-name": "Plan%20%E2%80%93%20Q3%20%232.png", "x-velm-mime": "image/png" },
    });
    expect(invoke.mock.calls[0]?.[1]).toBe(SAVE.bytes);
    expect(decodeURIComponent("Plan%20%E2%80%93%20Q3%20%232.png")).toBe(SAVE.name);
  });

  it("refuses a bad velm:save-file before Tauri sees it, and rejects like Electron when the save fails", async () => {
    const invoke = vi.fn<Invoke>(() => Promise.reject("Permission denied (os error 13)"));
    installTauri(invoke);
    const invalid = "Error invoking remote method 'velm:save-file': Error: Velm file to save is invalid.";
    for (const input of [
      undefined,
      { ...SAVE, name: "../plan.png" },
      { ...SAVE, name: ".plan.png" },
      { ...SAVE, name: "\uD800.png" },
      { ...SAVE, mime: "image/png; charset=x" },
      { ...SAVE, mime: "bild/png\u00e9" },
      { ...SAVE, bytes: [137, 80, 78, 71] },
    ]) {
      await expect(ipcRenderer.invoke("velm:save-file", input)).rejects.toThrow(invalid);
    }
    expect(invoke).not.toHaveBeenCalled();
    await expect(ipcRenderer.invoke("velm:save-file", SAVE)).rejects.toThrow(
      "Error invoking remote method 'velm:save-file': Error: Permission denied (os error 13)",
    );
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
