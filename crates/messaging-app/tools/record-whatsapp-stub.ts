// biome-ignore-all lint: fixture recorder support, run by hand with bun.
// Preload of record-whatsapp-ipc.ts: bun cannot load `electron` outside Electron. Every export is inert, except
// `ipcMain.handle`, which keeps the handler of each channel in `globalThis.__whatsappIpc` so the recorder can call the
// REAL handlers of src/main/ipc/messaging-handlers.ts (with the checks of src/main/trusted-ipc.ts).
import { plugin } from "bun";

const handlers = new Map<string, (event: unknown, payload: unknown) => unknown>();
(globalThis as Record<string, unknown>).__whatsappIpc = handlers;

const inert = (name: string): unknown =>
  new Proxy(function () {}, {
    get: (_target, key) =>
      key === "then" ? undefined : key === "platform" ? process.platform : inert(`${name}.${String(key)}`),
    apply: () => undefined,
    construct: () => ({}),
  });

const NAMES = [
  "app",
  "autoUpdater",
  "BaseWindow",
  "BrowserView",
  "BrowserWindow",
  "clipboard",
  "contentTracing",
  "contextBridge",
  "crashReporter",
  "desktopCapturer",
  "dialog",
  "globalShortcut",
  "inAppPurchase",
  "ipcRenderer",
  "Menu",
  "MenuItem",
  "MessageChannelMain",
  "nativeImage",
  "nativeTheme",
  "net",
  "netLog",
  "Notification",
  "powerMonitor",
  "powerSaveBlocker",
  "protocol",
  "pushNotifications",
  "safeStorage",
  "screen",
  "session",
  "shell",
  "systemPreferences",
  "TouchBar",
  "Tray",
  "utilityProcess",
  "View",
  "webContents",
  "WebContentsView",
  "webFrame",
  "webFrameMain",
  "webUtils",
  "ShareMenu",
  "ImageView",
];

plugin({
  name: "electron-stub-whatsapp",
  setup(build) {
    build.module("electron", () => {
      const exports: Record<string, unknown> = {};
      for (const name of NAMES) exports[name] = inert(name);
      exports.ipcMain = {
        handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) => {
          handlers.set(channel, listener);
        },
        removeHandler: (channel: string) => void handlers.delete(channel),
        on: () => undefined,
        off: () => undefined,
        removeListener: () => undefined,
      };
      exports.default = exports;
      return { loader: "object", exports };
    });
  },
});
