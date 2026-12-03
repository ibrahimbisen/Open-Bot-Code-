import type { LiveStorage } from "./live-page-types";

export const LIVE_PAGE_PREVIEW_POLICY = [
  "sandbox allow-scripts",
  "default-src 'none'",
  "script-src 'unsafe-inline' 'unsafe-eval' data: blob:",
  "style-src 'unsafe-inline' data:",
  "img-src data: blob:",
  "font-src data:",
  "media-src data: blob:",
  "connect-src 'none'",
  "frame-src 'none'",
  "worker-src 'none'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
  "webrtc 'block'",
].join("; ");

const DOCTYPE = /^\s*<!doctype[^>]*>/iu;

const MEMORY_STORAGE = `(entries) => {
  const memory = (values) => new Proxy({
    getItem: (key) => values.get(String(key)) ?? null,
    setItem: (key, value) => void values.set(String(key), String(value)),
    removeItem: (key) => void values.delete(String(key)),
    clear: () => values.clear(),
    key: (index) => [...values.keys()][index] ?? null,
  }, {
    get: (target, name) =>
      name === "length" ? values.size : Object.hasOwn(target, name) ? target[name] : values.get(String(name)),
    set: (target, name, value) => { values.set(String(name), String(value)); return true; },
    deleteProperty: (target, name) => { values.delete(String(name)); return true; },
    has: (target, name) => Object.hasOwn(target, name) || values.has(String(name)),
    ownKeys: () => [...values.keys()],
    getOwnPropertyDescriptor: (target, name) => values.has(String(name))
      ? { value: values.get(String(name)), enumerable: true, configurable: true, writable: true }
      : undefined,
  });
  Object.defineProperty(window, "localStorage", { value: memory(new Map(entries)), enumerable: true });
  Object.defineProperty(window, "sessionStorage", { value: memory(new Map()), enumerable: true });
  document.currentScript?.remove();
}`;

export function livePagePreviewHtml(html: string, storage: LiveStorage): string {
  const entries = JSON.stringify([...storage])
    .replaceAll("<", "\\u003c")
    .replaceAll("\u2028", "\\u2028")
    .replaceAll("\u2029", "\\u2029");
  const doctype = DOCTYPE.exec(html)?.[0] ?? "";
  return `${doctype}<script>(${MEMORY_STORAGE})(${entries})</script>${html.slice(doctype.length)}`;
}
