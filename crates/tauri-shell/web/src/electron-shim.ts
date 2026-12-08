// Replaces the `electron` module for src/preload/index.ts when it is bundled for Tauri.
// ipcRenderer.invoke -> Tauri command `ipc_invoke`; ipcRenderer.on -> Tauri event `codebot://ipc`.
// contextBridge.exposeInMainWorld -> plain window assignment (Tauri has no context isolation).
// webUtils.getPathForFile -> path recorded from Tauri drag-drop events (see drop-paths.ts), "" otherwise.
// This is the shell-agnostic helper: the preload calls webUtils (Electron: native; Tauri: this table).

interface TauriGlobal {
  core: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
  event: { listen: (name: string, cb: (event: { payload: unknown }) => void) => Promise<() => void> };
}

function tauri(): TauriGlobal {
  const value = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
  if (!value) throw new Error("Tauri global is missing (set app.withGlobalTauri).");
  return value;
}

type Listener = (event: unknown, value: unknown) => void;
const listeners = new Map<string, Set<Listener>>();
let subscribed: Promise<() => void> | undefined;

function ensureSubscribed(): void {
  subscribed ??= tauri().event.listen("codebot://ipc", (event) => {
    const { channel, value } = event.payload as { channel: string; value: unknown };
    for (const listener of listeners.get(channel) ?? []) listener({}, value);
  });
}

export const ipcRenderer = {
  invoke(channel: string, ...args: unknown[]): Promise<unknown> {
    return tauri().core.invoke("ipc_invoke", { channel, args });
  },
  on(channel: string, listener: Listener): void {
    ensureSubscribed();
    let set = listeners.get(channel);
    if (!set) listeners.set(channel, (set = new Set()));
    set.add(listener);
  },
  removeListener(channel: string, listener: Listener): void {
    listeners.get(channel)?.delete(listener);
  },
};

export const contextBridge = {
  exposeInMainWorld(name: string, api: unknown): void {
    (window as unknown as Record<string, unknown>)[name] = api;
  },
};

import { droppedPaths } from "./drop-paths";

export const webUtils = {
  getPathForFile(file: File): string {
    return droppedPaths.get(file) ?? "";
  },
};
