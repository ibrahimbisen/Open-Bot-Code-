// Pointer forwarding for the overlay windows. Electron forwards the mouse moves to a window that lets the pointer
// through (`setIgnoreMouseEvents(true, { forward: true })`); a Tauri web view gets no input then, so the shell polls the
// cursor (crates/tauri-shell/src/overlays/pointer.rs) and calls window.__codebotOverlayPointer with the cursor in page
// coordinates. This file turns that into the pointer and mouse events the island and dock pages listen to.
// Windows: while the window lets the pointer through. macOS: always while the panel is not the key window, because
// WebKit sends no mouse moves to the page of a window that is not key (clicks and drags still arrive natively).

declare global {
  interface Window {
    __codebotOverlayPointer?: (x: number, y: number, inside: boolean) => void;
  }
}

function ancestors(element: Element | null): Element[] {
  const chain: Element[] = [];
  for (let node = element; node; node = node.parentElement) chain.push(node);
  return chain;
}

function init(x: number, y: number, related: Element | null): PointerEventInit {
  return {
    bubbles: true,
    cancelable: true,
    composed: true,
    clientX: x,
    clientY: y,
    screenX: window.screenX + x,
    screenY: window.screenY + y,
    relatedTarget: related,
    pointerId: 1,
    pointerType: "mouse",
    isPrimary: true,
    view: window,
  };
}

function send(target: Element, type: string, options: PointerEventInit, bubbles = true): void {
  const event = { ...options, bubbles };
  target.dispatchEvent(type.startsWith("pointer") ? new PointerEvent(type, event) : new MouseEvent(type, event));
}

export function installPointerForward(): void {
  let current: Element | null = null;
  window.__codebotOverlayPointer = (x, y, inside) => {
    const next = inside ? document.elementFromPoint(x, y) : null;
    if (next !== current) {
      const left = ancestors(current);
      const entered = ancestors(next);
      if (current) {
        const options = init(x, y, next);
        send(current, "pointerout", options);
        send(current, "mouseout", options);
        for (const element of left.filter((node) => !entered.includes(node))) {
          send(element, "pointerleave", options, false);
          send(element, "mouseleave", options, false);
        }
      }
      if (next) {
        const options = init(x, y, current);
        send(next, "pointerover", options);
        send(next, "mouseover", options);
        for (const element of entered.filter((node) => !left.includes(node)).reverse()) {
          send(element, "pointerenter", options, false);
          send(element, "mouseenter", options, false);
        }
      }
      current = next;
    }
    if (next) {
      const options = init(x, y, null);
      send(next, "pointermove", options);
      send(next, "mousemove", options);
    }
  };
}
