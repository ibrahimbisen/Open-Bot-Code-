// Electron 45's typings lack two things the runtime has: `BrowserWindowConstructorOptions.webContents` (the popup's
// pre-created contents, passed to `createWindow`) and the `"close"` event on `WebContents`. These narrow local types add
// them without changing behavior.
import type { BrowserWindowConstructorOptions, WebContents } from "electron";

export type PopupWindowOptions = BrowserWindowConstructorOptions & { webContents?: WebContents };

export function onContentsClose(contents: WebContents, listener: () => void): void {
  const emitter: NodeJS.EventEmitter = contents;
  emitter.on("close", listener);
}

export function onceContentsClose(contents: WebContents, listener: () => void): void {
  const emitter: NodeJS.EventEmitter = contents;
  emitter.once("close", listener);
}
