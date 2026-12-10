// biome-ignore-all lint: fixture recorder support, run by hand with bun.
// Preload of record-remote.ts: the handler modules import `electron`, which bun cannot load outside Electron.
// `ipcMain.handle` keeps each handler in `globalThis.__connectorHandlers`; `clipboard.writeText` and
// `dialog.showOpenDialog` answer from `globalThis.__connectorShell`, so the recorder sees the copied text and chooses
// the CSV file. Every other export is an inert object that the recorded code never reaches.
import { plugin } from "bun";

const handlers = new Map<string, (event: unknown, payload: unknown) => unknown>();
const shell = { clipboard: [] as string[], file: null as string | null };
(globalThis as Record<string, unknown>).__connectorHandlers = handlers;
(globalThis as Record<string, unknown>).__connectorShell = shell;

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
  "contentTracing",
  "contextBridge",
  "crashReporter",
  "desktopCapturer",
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
      exports.clipboard = { writeText: (text: string) => shell.clipboard.push(text) };
      exports.dialog = {
        showOpenDialog: async () =>
          shell.file === null ? { canceled: true, filePaths: [] } : { canceled: false, filePaths: [shell.file] },
      };
      exports.default = exports;
      return { loader: "object", exports };
    });
  },
});
