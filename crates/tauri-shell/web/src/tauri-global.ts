// Tauri's globals in the shell's webviews (`app.withGlobalTauri`), as far as the shell uses them, and the label of
// the webview a page runs in.
//
// Event listeners give that label as their target. Tauri 2 hands an event that the shell sends to one window
// (`emit_to(label, ...)`) to the listeners with that label AND to every listener without a target, in every window
// (tauri 2.13 `event/listener.rs` `match_any_or_filter`). With its own label as the target, a listener gets the
// events sent to all windows (`emit`) and the events sent to its own window, never those of another window.

/**
 * `event.listen` always takes a target: the webview's own label (see above), or a `WebviewWindow` target for the
 * events that Tauri sends with `emit_to_window` / `emit_to_webview` (the drag events): those match only `Window`,
 * `Webview` or `WebviewWindow` targets, never a label alone (tauri 2.13 `manager/window.rs` `emit_to_window`).
 */
export interface TauriGlobal {
  core: {
    invoke: (cmd: string, args?: unknown, options?: { headers: Record<string, string> }) => Promise<unknown>;
    /** Tauri's channel class: the browser's live view comes on one (browser-live-view.ts). */
    Channel?: new () => { onmessage: (message: unknown) => void };
  };
  event: {
    listen: (
      name: string,
      cb: (event: { payload: unknown }) => void,
      options: { target: string | { kind: "WebviewWindow"; label: string } },
    ) => Promise<() => void>;
  };
}

declare global {
  interface Window {
    __TAURI__?: TauriGlobal;
    /** Tauri's internals: the shell reads only the metadata of the page's webview, which Tauri defines first. */
    __TAURI_INTERNALS__?: { metadata?: { currentWebview?: { label?: string } } };
  }
}

/** This page's webview label (`main`, `chat-<n>`, the overlay windows), or `undefined` outside a Tauri webview. */
export function webviewLabel(): string | undefined {
  const label = window.__TAURI_INTERNALS__?.metadata?.currentWebview?.label;
  return typeof label === "string" && label.length > 0 ? label : undefined;
}
