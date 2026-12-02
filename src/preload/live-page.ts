import {
  LIVE_PAGE_LINK_CHANNEL,
  LIVE_PAGE_LINK_LIMIT,
  LIVE_PAGE_MESSAGE_CHANNEL,
  LIVE_PAGE_MESSAGE_LIMIT,
  LIVE_PAGE_SEED_CHANNEL,
  type LivePageMessage,
  parseLivePageMessage,
  parseLivePageSeed,
} from "@codebot/contracts/live-page-bridge";
import { contextBridge, ipcRenderer } from "electron";

type Post = (type: string, text: string) => void;

function installAppShim(storageJson: string, localJson: string, restoreJson: string | null, post: Post): void {
  type Control = HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;
  type ControlValue = { c: boolean } | { v: string };
  interface RestoreState {
    scroll?: [number, number];
    controls?: { [key: string]: { was?: ControlValue; now?: ControlValue } | undefined };
    backed?: string[];
  }
  interface StorageApi {
    getItem(key: string): string | null;
    setItem(key: string, value: string): void;
    removeItem(key: string): void;
    clear(): void;
    key(index: number): string | null;
    readonly length: number;
    [name: string | symbol]: unknown;
  }

  const data: { [key: string]: string } = Object.create(null);
  const seed: { [key: string]: string } = JSON.parse(storageJson);
  for (const [k, v] of Object.entries(seed)) data[k] = v;
  const has = (k: string) => Object.hasOwn(data, k);
  const send = (type: string, text: string): void => {
    try {
      post(type, text);
    } catch {}
  };

  const localData: { [key: string]: string } = Object.create(null);
  const localSeed: { [key: string]: string } = JSON.parse(localJson);
  for (const [k, v] of Object.entries(localSeed)) localData[k] = v;
  const hasLocal = (k: string) => Object.hasOwn(localData, k);
  const localRe = /(^|[_\-.:])(tab|tabs|view|views|filter|filters|sort|sorting|scroll|panel|theme|zoom)$/i;
  const camelRe = /[a-z0-9](Tab|Tabs|View|Filter|Filters|Sort|Sorting|Scroll|Panel|Theme|Zoom)$/;
  let metaKeys: Set<string> | null = null;
  const isLocal = (k: string): boolean => {
    const head: HTMLHeadElement | null = document.head;
    if (metaKeys === null && head) {
      const meta = head.querySelector<HTMLMetaElement>('meta[name="cloudsync-local-keys"]');
      if (meta || document.readyState !== "loading")
        metaKeys = new Set(
          meta
            ? String(meta.content)
                .split(/[\s,]+/)
                .filter(Boolean)
            : [],
        );
    }
    return localRe.test(k) || camelRe.test(k) || (metaKeys?.has(k) ?? false);
  };
  const postLocal = () => send("local", JSON.stringify(Object.fromEntries(Object.entries(localData))));
  const allKeys = () => Array.from(new Set([...Object.keys(data), ...Object.keys(localData)]));
  const val = (k: string): string | null =>
    (hasLocal(k) && isLocal(k) ? localData[k] : has(k) ? data[k] : null) ?? null;
  const known = (k: string) => (hasLocal(k) && isLocal(k)) || has(k);
  const copy = () => Object.fromEntries(Object.entries(data));
  let timer: ReturnType<typeof setTimeout> | undefined;
  const changed = () => {
    clearTimeout(timer);
    timer = setTimeout(() => send("storage", JSON.stringify(copy())), 400);
  };

  let restoring = false;
  let wrote = false;
  let lastEl: EventTarget | null = null;
  let lastAt = 0;
  const backed = new Set<EventTarget>();
  const touched = new Set<EventTarget>();
  const write = (): boolean => {
    if (restoring) {
      wrote = true;
      return false;
    }
    if (lastEl && Date.now() - lastAt < 1000) backed.add(lastEl);
    return true;
  };
  const api: StorageApi = {
    getItem(key) {
      return val(String(key));
    },
    setItem(key, value) {
      const k = String(key);
      const v = String(value);
      if (isLocal(k)) {
        if (localData[k] !== v) {
          localData[k] = v;
          postLocal();
        }
        return;
      }
      if (data[k] === v || !write()) return;
      data[k] = v;
      changed();
    },
    removeItem(key) {
      const k = String(key);
      if (isLocal(k)) {
        if (hasLocal(k)) {
          delete localData[k];
          postLocal();
        }
        return;
      }
      if (!has(k) || !write()) return;
      delete data[k];
      changed();
    },
    clear() {
      if (Object.keys(localData).length) {
        for (const k in localData) delete localData[k];
        postLocal();
      }
      if (!Object.keys(data).length || !write()) return;
      for (const k in data) delete data[k];
      changed();
    },
    key(index) {
      return allKeys()[index] ?? null;
    },
    get length() {
      return allKeys().length;
    },
  };
  const store = new Proxy(api, {
    get(target, p) {
      if (p in target) {
        const v = target[p];
        return typeof v === "function" ? v.bind(target) : v;
      }
      return typeof p === "string" && known(p) ? val(p) : undefined;
    },
    set(_target, p, v) {
      api.setItem(String(p), v);
      return true;
    },
    deleteProperty(_target, p) {
      api.removeItem(String(p));
      return true;
    },
    has(target, p) {
      return p in target || (typeof p === "string" && known(p));
    },
    ownKeys() {
      return allKeys();
    },
    getOwnPropertyDescriptor(_target, p) {
      return typeof p === "string" && known(p)
        ? { value: val(p), enumerable: true, configurable: true, writable: true }
        : undefined;
    },
  });
  Object.defineProperty(window, "localStorage", { value: store, configurable: false, enumerable: true });

  const expose = (name: string, value: unknown): void => {
    Object.defineProperty(window, name, { value, writable: true, enumerable: true, configurable: true });
  };

  const addEL = window.addEventListener;
  const removeEL = window.removeEventListener;
  const storageListeners = new Set<EventListenerOrEventListenerObject>();
  expose(
    "addEventListener",
    function addEventListener(
      this: EventTarget | undefined,
      type: string,
      fn: EventListenerOrEventListenerObject,
      ...rest: [options?: boolean | AddEventListenerOptions]
    ) {
      const self = this ?? window;
      if (self === window && String(type) === "storage" && fn) storageListeners.add(fn);
      return addEL.call(self, type, fn, ...rest);
    },
  );
  expose(
    "removeEventListener",
    function removeEventListener(
      this: EventTarget | undefined,
      type: string,
      fn: EventListenerOrEventListenerObject,
      ...rest: [options?: boolean | EventListenerOptions]
    ) {
      const self = this ?? window;
      if (self === window && String(type) === "storage") storageListeners.delete(fn);
      return removeEL.call(self, type, fn, ...rest);
    },
  );
  const onWindow = (type: string, fn: EventListener, capture = false) => addEL.call(window, type, fn, capture);

  const editing = (): boolean => {
    const a = document.activeElement;
    if (!a) return false;
    if (a instanceof HTMLElement && a.isContentEditable) return true;
    if (a.tagName === "TEXTAREA" || a.tagName === "SELECT") return true;
    return a instanceof HTMLInputElement && !/^(checkbox|radio|button|submit|reset|range|color|file)$/i.test(a.type);
  };
  expose("__cloudsyncEditing", editing);
  expose("__cloudsyncDump", () => {
    clearTimeout(timer);
    return copy();
  });
  onWindow(
    "focusout",
    () => {
      setTimeout(() => {
        if (!editing()) send("idle", "");
      }, 0);
    },
    true,
  );

  const trustsAll = () => "__cloudsyncTrustAll" in window && Boolean(window.__cloudsyncTrustAll);
  const onInput = (e: Event) => {
    const t = e.target;
    if (restoring || !(t instanceof Element) || !/^(INPUT|SELECT|TEXTAREA)$/.test(t.tagName)) return;
    if (e.isTrusted || trustsAll()) touched.add(t);
    lastEl = t;
    lastAt = Date.now();
  };
  onWindow("input", onInput, true);
  onWindow("change", onInput, true);
  const elsewhere = (e: Event) => {
    if (e.target !== lastEl) lastEl = null;
  };
  onWindow("pointerdown", elsewhere, true);
  onWindow("keydown", elsewhere, true);

  const fill = (o: { [key: string]: string }) => {
    for (const k in data) delete data[k];
    Object.assign(data, o);
  };
  expose("__cloudsyncTryLive", (next: { [key: string]: string }, prev: { [key: string]: string }) => {
    const ks = Object.keys(data);
    if (ks.length !== Object.keys(prev).length || ks.some((k) => prev[k] !== data[k])) return "changed";
    fill(next);
    const ev = new CustomEvent("cloudsync-update", { cancelable: true });
    dispatchEvent(ev);
    if (ev.defaultPrevented) return "live";
    if (storageListeners.size || typeof window.onstorage === "function") {
      const own = (o: { [key: string]: string }, k: string) => (Object.hasOwn(o, k) ? (o[k] ?? null) : null);
      for (const k of new Set([...Object.keys(prev), ...Object.keys(next)])) {
        const o = own(prev, k);
        const n = own(next, k);
        if (o !== n && !(isLocal(k) && hasLocal(k)))
          dispatchEvent(new StorageEvent("storage", { key: k, oldValue: o, newValue: n, url: location.href }));
      }
      return "live";
    }
    fill(prev);
    return "reload";
  });

  const controls = () =>
    Array.from(document.querySelectorAll<Control>("input,select,textarea")).filter(
      (e) => e.type !== "file" && e.type !== "password" && Boolean(e.id || e.name),
    );
  const keys = (): [Control, string][] => {
    const all = controls().map((e): [Control, string] => [
      e,
      e.id ? `#${e.id}` : `n:${e.name}${e.type === "radio" || e.type === "checkbox" ? `:${e.value}` : ""}`,
    ]);
    const counts = new Map<string, number>();
    for (const [, k] of all) counts.set(k, (counts.get(k) ?? 0) + 1);
    return all.filter(([, k]) => counts.get(k) === 1);
  };
  const read = (e: Control): ControlValue =>
    e instanceof HTMLInputElement && (e.type === "checkbox" || e.type === "radio") ? { c: e.checked } : { v: e.value };
  const same = (a: ControlValue, b: ControlValue) => JSON.stringify(a) === JSON.stringify(b);
  let initial: Map<string, ControlValue> | null = null;
  const restore: RestoreState | null = restoreJson === null ? null : JSON.parse(restoreJson);
  const skip = new Set<string>(restore && Array.isArray(restore.backed) ? restore.backed : []);
  expose("__cloudsyncUIState", () => {
    const states: { [key: string]: { was: ControlValue; now: ControlValue } } = {};
    const saved = new Set(skip);
    for (const [e, k] of keys()) {
      if (backed.has(e)) {
        saved.add(k);
        continue;
      }
      const was = initial?.get(k);
      if (!was || !touched.has(e) || saved.has(k)) continue;
      const now = read(e);
      if (!same(now, was)) states[k] = { was, now };
    }
    return { scroll: [scrollX, scrollY], controls: states, backed: Array.from(saved) };
  });
  const fire = (e: Control) => {
    e.dispatchEvent(new Event("input", { bubbles: true }));
    e.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const put = (e: Control, v: ControlValue) => {
    if ("c" in v) {
      if (e instanceof HTMLInputElement) e.checked = v.c;
    } else e.value = v.v;
  };
  const shows = (e: Control, v: ControlValue): boolean =>
    "c" in v
      ? e instanceof HTMLInputElement && e.checked === v.c
      : e.value === v.v || (e instanceof HTMLSelectElement && !Array.from(e.options).some((o) => o.value === v.v));
  onWindow("load", () => {
    setTimeout(() => {
      initial = new Map(keys().map(([e, k]) => [k, read(e)]));
      if (!restore) return;
      for (const [e, k] of keys()) {
        const r = restore.controls?.[k];
        if (!r?.was || !r.now || skip.has(k) || !same(read(e), r.was)) continue;
        if (shows(e, r.now)) continue;
        const before = read(e);
        restoring = true;
        wrote = false;
        try {
          put(e, r.now);
          fire(e);
          if (wrote) {
            put(e, before);
            fire(e);
            skip.add(k);
          } else touched.add(e);
        } finally {
          restoring = false;
        }
      }
      const scroll = restore.scroll;
      if (scroll) requestAnimationFrame(() => scrollTo(scroll[0], scroll[1]));
    }, 0);
  });
}

function boundPageDialogs(): void {
  const limit = 4000;
  const bound = (value: unknown) => String(value ?? "").slice(0, limit);
  const shown = () => document.visibilityState === "visible";
  const nativeAlert = window.alert;
  const nativeConfirm = window.confirm;
  window.alert = (message?: unknown) => {
    if (shown()) nativeAlert.call(window, bound(message));
  };
  window.confirm = (message?: unknown) => shown() && nativeConfirm.call(window, bound(message));
}

function installDocBridge(post: Post): void {
  const postMessage = (message: { type?: unknown; text?: unknown; message?: unknown } | null): void => {
    if (!message) return;
    const text = message.type === "error" ? message.message : message.text;
    post(String(message.type), typeof text === "string" ? text : "");
  };
  Object.defineProperty(window, "webkit", { value: { messageHandlers: { live: { postMessage } } } });
}

function sendMessage(type: unknown, text: unknown): void {
  const tooLarge = typeof text === "string" && text.length > LIVE_PAGE_MESSAGE_LIMIT;
  const message: LivePageMessage | null = tooLarge
    ? { type: "too-large", text: "" }
    : parseLivePageMessage({ type, text });
  if (message) ipcRenderer.send(LIVE_PAGE_MESSAGE_CHANNEL, message);
}

function linkAddress(node: EventTarget): string | null {
  if (node instanceof HTMLAnchorElement || node instanceof HTMLAreaElement) return node.href || null;
  if (node instanceof SVGAElement && node.href.baseVal) {
    try {
      return new URL(node.href.baseVal, document.baseURI).href;
    } catch {
      return null;
    }
  }
  return null;
}

function reportClickedLink(event: Event): void {
  if (!event.isTrusted) return;
  for (const node of event.composedPath()) {
    const address = linkAddress(node);
    if (address === null) continue;
    if (address.length <= LIVE_PAGE_LINK_LIMIT) ipcRenderer.sendSync(LIVE_PAGE_LINK_CHANNEL, address);
    return;
  }
}

if (process.isMainFrame) {
  const seed = parseLivePageSeed(ipcRenderer.sendSync(LIVE_PAGE_SEED_CHANNEL));
  if (seed?.kind === "app") {
    contextBridge.executeInMainWorld({
      func: installAppShim,
      args: [seed.storage, seed.local, seed.restore, sendMessage],
    });
    contextBridge.executeInMainWorld({ func: boundPageDialogs });
  }
  if (seed?.kind === "doc") contextBridge.executeInMainWorld({ func: installDocBridge, args: [sendMessage] });
  if (seed) window.addEventListener("click", reportClickedLink, true);
}
