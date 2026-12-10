// biome-ignore-all lint: fixture recorder support, run by hand with bun.
// Preload of record-host-admin.ts: the main-process modules import `electron`, which bun cannot load outside Electron.
// `ipcMain.handle` keeps each handler in `globalThis.__hostAdminHandlers`, so the recorder calls the real handlers;
// every other export is an inert object that the recorded code never reaches.
import { plugin } from "bun";

const handlers = new Map<string, (event: unknown, payload: unknown) => unknown>();
(globalThis as Record<string, unknown>).__hostAdminHandlers = handlers;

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
  name: "electron-stub",
  setup(build) {
    build.module("electron", () => {
      const exports: Record<string, unknown> = {};
      for (const name of NAMES) exports[name] = inert(name);
      exports.ipcMain = {
        handle: (channel: string, listener: (event: unknown, payload: unknown) => unknown) => {
          handlers.set(channel, listener);
        },
        removeHandler: (channel: string) => handlers.delete(channel),
        on: () => undefined,
      };
      exports.default = exports;
      return { loader: "object", exports };
    });
  },
});
