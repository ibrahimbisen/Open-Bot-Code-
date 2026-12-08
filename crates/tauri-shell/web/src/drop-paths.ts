// Dropped-file paths for the Tauri shell. The renderer needs absolute paths (Electron: `webUtils.getPathForFile`).
// WKWebView and WebView2 give `File` objects no path, and with Tauri's native drag-drop on the HTML5 file drop
// never fires. So: listen to Tauri's `tauri://drag-drop` (absolute paths + position), build one empty `File` per
// path, remember file -> path, and dispatch a synthetic HTML5 `drop` at that point. The preload then calls
// `webUtils.getPathForFile(file)` (electron-shim.ts) and gets the path from this table. The File body stays empty:
// the preload only reads bytes when the path is empty.

interface TauriGlobal {
  event: { listen: (name: string, cb: (event: { payload: unknown }) => void) => Promise<() => void> };
}

export const droppedPaths = new WeakMap<File, string>();

interface DropPayload {
  paths?: string[];
  position?: { x: number; y: number };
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
  const tauri = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
  if (!tauri) return;
  void tauri.event.listen("tauri://drag-drop", (event) => {
    const payload = event.payload as DropPayload;
    if (!payload.paths?.length) return;
    const ratio = window.devicePixelRatio || 1;
    const x = (payload.position?.x ?? 0) / ratio;
    const y = (payload.position?.y ?? 0) / ratio;
    const target = document.elementFromPoint(x, y) ?? document.body;
    const transfer = new DataTransfer();
    for (const file of filesForPaths(payload.paths)) transfer.items.add(file);
    for (const type of ["dragenter", "dragover", "drop"]) {
      target.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: transfer, clientX: x, clientY: y }));
    }
  });
}
