// Dropped-file paths for the Tauri shell. The renderer needs absolute paths (Electron: `webUtils.getPathForFile`).
// WKWebView and WebView2 give `File` objects no path, and with Tauri's native drag-drop on the HTML5 file drop
// never fires. So: listen to Tauri's `tauri://drag-drop` (absolute paths + position), build one empty `File` per
// path, remember file -> path, and dispatch a synthetic HTML5 `drop` at that point. The preload then calls
// `webUtils.getPathForFile(file)` (electron-shim.ts) and gets the path from this table. The File body stays empty:
// the preload only reads bytes when the path is empty. Tauri sends a drop to the window it happened in; the listener
// has this webview's label as its target, so a drop on another window never lands here (tauri-global.ts).

import { isDynamicRecord } from "../../../../packages/contracts/src/runtime-values";
import { webviewLabel } from "./tauri-global";

export const droppedPaths = new WeakMap<File, string>();

interface DropPayload {
  paths: string[];
  x: number;
  y: number;
}

/** Tauri's `tauri://drag-drop` payload (`{paths, position: {x, y}}`, physical pixels), or `null` without paths. */
export function dropPayload(value: unknown): DropPayload | null {
  if (!isDynamicRecord(value) || !Array.isArray(value.paths)) return null;
  const paths = value.paths.filter((path): path is string => typeof path === "string" && path.length > 0);
  if (paths.length === 0) return null;
  const position = isDynamicRecord(value.position) ? value.position : {};
  const coordinate = (n: unknown) => (typeof n === "number" && Number.isFinite(n) ? n : 0);
  return { paths, x: coordinate(position.x), y: coordinate(position.y) };
}

function baseName(path: string): string {
  return path.split(/[\\/]/u).filter(Boolean).pop() ?? path;
}

export function filesForPaths(paths: readonly string[]): File[] {
  return paths.map((path) => {
    const file = new File([], baseName(path));
    droppedPaths.set(file, path);
    return file;
  });
}

export function installDropPaths(): void {
  const tauri = window.__TAURI__;
  const label = webviewLabel();
  if (!tauri || !label) return;
  void tauri.event.listen(
    "tauri://drag-drop",
    (event) => {
      const payload = dropPayload(event.payload);
      if (!payload) return;
      const ratio = window.devicePixelRatio || 1;
      const x = payload.x / ratio;
      const y = payload.y / ratio;
      const target = document.elementFromPoint(x, y) ?? document.body;
      const transfer = new DataTransfer();
      for (const file of filesForPaths(payload.paths)) transfer.items.add(file);
      for (const type of ["dragenter", "dragover", "drop"]) {
        target.dispatchEvent(
          new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer, clientX: x, clientY: y }),
        );
      }
    },
    { target: label },
  );
}
