// Replaces the `electron` module for src/preload/index.ts when it is bundled for Tauri.
// ipcRenderer.invoke -> Tauri command `ipc_invoke` (rejections shaped like Electron's); ipcRenderer.on -> Tauri event
// `codebot://ipc`.
// contextBridge.exposeInMainWorld -> plain window assignment (Tauri has no context isolation).
// webUtils.getPathForFile -> path recorded from Tauri drag-drop events (see drop-paths.ts), "" otherwise.
// This is the shell-agnostic helper: the preload calls webUtils (Electron: native; Tauri: this table).

import { isDynamicRecord } from "../../../../packages/contracts/src/runtime-values";
import { droppedPaths } from "./drop-paths";

interface TauriGlobal {
  core: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
  event: { listen: (name: string, cb: (event: { payload: unknown }) => void) => Promise<() => void> };
}

declare global {
  interface Window {
    __TAURI__?: TauriGlobal;
  }
}

function tauri(): TauriGlobal {
  const value = window.__TAURI__;
  if (!value) throw new Error("Tauri global is missing (set app.withGlobalTauri).");
  return value;
}

type Listener = (event: unknown, value: unknown) => void;
const listeners = new Map<string, Set<Listener>>();
let subscribed = false;

function ipcEvent(payload: unknown): { channel: string; value: unknown } | null {
  if (!isDynamicRecord(payload) || typeof payload.channel !== "string") return null;
  return { channel: payload.channel, value: payload.value };
}

function ensureSubscribed(): void {
  if (subscribed) return;
  subscribed = true;
  void tauri().event.listen("codebot://ipc", (event) => {
    const message = ipcEvent(event.payload);
    if (!message) return;
    for (const listener of listeners.get(message.channel) ?? []) listener({}, message.value);
  });
}

/**
 * The rejection Electron gives for a failed `ipcRenderer.invoke`: an `Error` whose text carries the channel and the
 * handler's message. Tauri rejects with the plain string the command returned; renderer code reads `error.message`
 * and strips this prefix (packages/user-errors MESSAGE_PREFIX), so the shim gives the same shape.
 */
export function remoteMethodError(channel: string, error: unknown): Error {
  const message =
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : (JSON.stringify(error) ?? String(error));
  return new Error(`Error invoking remote method '${channel}': Error: ${message}`);
}

export const ipcRenderer = {
  invoke(channel: string, ...args: unknown[]): Promise<unknown> {
    return tauri()
      .core.invoke("ipc_invoke", { channel, args })
      .catch((error: unknown) => {
        throw remoteMethodError(channel, error);
      });
  },
  on(channel: string, listener: Listener): void {
    ensureSubscribed();
    const set = listeners.get(channel) ?? new Set<Listener>();
    listeners.set(channel, set);
    set.add(listener);
  },
  removeListener(channel: string, listener: Listener): void {
    listeners.get(channel)?.delete(listener);
  },
};

export const contextBridge = {
  exposeInMainWorld(name: string, api: unknown): void {
    Object.assign(window, { [name]: api });
  },
};

export const webUtils = {
  getPathForFile(file: File): string {
    return droppedPaths.get(file) ?? "";
  },
};
