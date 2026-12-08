// Window dragging for the Tauri shell. Electron uses the CSS property `-webkit-app-region`; WebKit ignores it, so
// the Vite build mirrors it into `--codebot-app-region` (see vite.config.ts) and this handler reads that.
// `--codebot-app-region` inherits like the CSS cascade does, so a `no-drag` button inside a `drag` bar stops the drag.
// An element can also opt in with the standard Tauri attribute `data-tauri-drag-region`.

interface TauriGlobal {
  core: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
}

function interactive(element: Element): boolean {
  return element.closest("button, a, input, textarea, select, [contenteditable='true'], [role='button']") !== null;
}

function isDragTarget(element: Element): boolean {
  if (element.closest("[data-tauri-drag-region]") && !interactive(element)) return true;
  return getComputedStyle(element).getPropertyValue("--codebot-app-region").trim() === "drag";
}

export function installWindowDrag(): void {
  const tauri = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
  if (!tauri) return;
  const call = (cmd: string) => void tauri.core.invoke(cmd, { label: null }).catch(() => undefined);
  window.addEventListener(
    "mousedown",
    (event) => {
      if (event.button !== 0 || event.defaultPrevented || !(event.target instanceof Element)) return;
      if (!isDragTarget(event.target)) return;
      if (event.detail === 2) call("plugin:window|toggle_maximize");
      else call("plugin:window|start_dragging");
    },
    true,
  );
}
