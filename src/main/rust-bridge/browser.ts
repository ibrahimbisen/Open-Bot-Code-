import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** Off by default. Set CODEBOT_RUST_BROWSER=1 to route browser automation to `codebot-browser-host` (downloaded Chrome + CDP). */
export function rustBrowserEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_BROWSER?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveBrowserHostBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_BROWSER_HOST_BIN) return env.CODEBOT_BROWSER_HOST_BIN;
  const name = process.platform === "win32" ? "codebot-browser-host.exe" : "codebot-browser-host";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export type BrowserWaitUntil = "commit" | "domcontentloaded" | "load" | "networkidle";

export interface BrowserLaunchParams {
  /** Profile directory (never the app's real profile unless the caller means it). */
  profile: string;
  chromeRoot?: string;
  /** Download Chrome for Testing when it is not installed (pinned SHA-256). */
  download?: boolean;
  proxy?: string;
  headless?: boolean;
  width?: number;
  height?: number;
  downloadDir?: string;
  dialogPolicy?: "manual" | "accept" | "dismiss";
}

/** Same JSON as `BrowserElement` in contracts, plus `ref`. */
export interface RustBrowserElement {
  ref: string;
  role: string;
  name: string;
  description: string;
  tag: string;
  value: string | null;
  states: string[];
  disabled: boolean;
  bounds: null;
  frame: { id: string; url: string } | null;
}

export interface RustBrowserSnapshot {
  text: string;
  truncated: boolean;
  elements: RustBrowserElement[];
  hasVisualSurface: boolean;
  hasFrame: boolean;
  hasRoot: boolean;
  fallback: boolean;
}

export interface ActionResult {
  ok: true;
  /** Present when a JavaScript dialog opened during the action; answer it with `handleDialog`. */
  dialog?: { type: string; message: string; defaultPrompt: string };
}

export type BrowserHostEvent =
  | { kind: "tab.created"; tabId: string; url: string; title: string; openerId: string | null }
  | { kind: "tab.updated"; tabId: string; url: string; title: string }
  | { kind: "tab.closed" | "tab.crashed"; tabId: string }
  | { kind: "dialog.opened"; tabId: string; type: string; message: string; defaultPrompt: string }
  | { kind: "dialog.closed"; tabId: string; accepted: boolean }
  | {
      kind: "download";
      guid: string;
      url: string;
      filename: string;
      state: string;
      received: number;
      total: number;
      path: string | null;
    }
  | { kind: "screencast.frame"; tabId: string; sequence: number; width: number; height: number; data: string }
  | { kind: "exited" };

export class BrowserHostError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

interface Reply {
  id: number;
  ok: boolean;
  result?: unknown;
  error?: { code: string; message: string };
}

/** One long-lived `codebot-browser-host` child speaking line JSON. Methods are listed in crates/browser/src/host.rs. */
export class RustBrowserHost {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
  readonly #listeners: ((event: BrowserHostEvent) => void)[] = [];
  #next = 1;

  constructor(binary = resolveBrowserHostBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.on("data", () => {});
    createInterface({ input: this.#child.stdout }).on("line", (line) => {
      let message: Reply & { event?: string; payload?: BrowserHostEvent };
      try {
        message = JSON.parse(line);
      } catch {
        return;
      }
      if (message.event === "browser" && message.payload) {
        for (const listener of this.#listeners) listener(message.payload);
        return;
      }
      const waiter = this.#pending.get(message.id);
      if (!waiter) return;
      this.#pending.delete(message.id);
      if (message.ok) waiter.resolve(message.result);
      else waiter.reject(new BrowserHostError(message.error?.code ?? "INTERNAL", message.error?.message ?? "failed"));
    });
    this.#child.once("exit", () => {
      for (const waiter of this.#pending.values())
        waiter.reject(new BrowserHostError("EXITED", "codebot-browser-host exited"));
      this.#pending.clear();
    });
  }

  call<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const id = this.#next++;
    return new Promise<T>((resolve, reject) => {
      this.#pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  onEvent(listener: (event: BrowserHostEvent) => void): void {
    this.#listeners.push(listener);
  }

  /** Closing stdin makes the host close the browser (whole process tree) and exit. */
  close(): void {
    this.#child.stdin.end();
  }

  launch(params: BrowserLaunchParams): Promise<{ product: string; protocolVersion: string }> {
    return this.call("launch", params as unknown as Record<string, unknown>);
  }
  tabs(): Promise<{ tabId: string; url: string; title: string; openerId: string | null }[]> {
    return this.call("tabs");
  }
  openTab(url = "about:blank"): Promise<{ tabId: string }> {
    return this.call("openTab", { url });
  }
  closeTab(tabId: string): Promise<{ ok: true }> {
    return this.call("closeTab", { tabId });
  }
  activateTab(tabId: string): Promise<{ ok: true }> {
    return this.call("activateTab", { tabId });
  }
  navigate(
    tabId: string,
    url: string,
    waitUntil: BrowserWaitUntil = "load",
    timeoutMs = 30_000,
  ): Promise<{ url: string; sameDocument: boolean; aborted: boolean; elapsedMs: number }> {
    return this.call("navigate", { tabId, url, waitUntil, timeoutMs });
  }
  reload(tabId: string, waitUntil: BrowserWaitUntil = "load"): Promise<{ ok: true }> {
    return this.call("reload", { tabId, waitUntil });
  }
  back(tabId: string): Promise<{ moved: boolean }> {
    return this.call("back", { tabId });
  }
  forward(tabId: string): Promise<{ moved: boolean }> {
    return this.call("forward", { tabId });
  }
  location(tabId: string): Promise<{ url: string; title: string }> {
    return this.call("url", { tabId });
  }
  evaluate(tabId: string, expression: string): Promise<{ value: unknown }> {
    return this.call("eval", { tabId, expression });
  }
  snapshot(tabId: string, includeText = true): Promise<RustBrowserSnapshot> {
    return this.call("snapshot", { tabId, includeText });
  }
  click(
    tabId: string,
    target:
      | { ref: string }
      | { x: number; y: number; button?: "left" | "middle" | "right"; clickCount?: number; modifiers?: number },
  ): Promise<ActionResult> {
    return this.call("click", { tabId, ...target });
  }
  type(tabId: string, text: string, options: { ref?: string; clear?: boolean } = {}): Promise<ActionResult> {
    return this.call("type", { tabId, text, ...options });
  }
  press(tabId: string, key: string): Promise<ActionResult> {
    return this.call("press", { tabId, key });
  }
  scroll(
    tabId: string,
    target: { ref: string } | { dx?: number; dy?: number; x?: number; y?: number },
  ): Promise<{ ok: true }> {
    return this.call("scroll", { tabId, ...target });
  }
  select(tabId: string, ref: string, values: string[]): Promise<{ selected: string[] }> {
    return this.call("select", { tabId, ref, values });
  }
  pageContains(tabId: string, text: string, timeoutMs = 5_000): Promise<{ matched: boolean }> {
    return this.call("pageContains", { tabId, text, timeoutMs });
  }
  handleDialog(tabId: string, accept: boolean, promptText?: string): Promise<{ ok: true }> {
    return this.call("handleDialog", { tabId, accept, ...(promptText === undefined ? {} : { promptText }) });
  }
  screenshot(
    tabId: string,
    options: { format?: "png" | "jpeg"; quality?: number; fullPage?: boolean } = {},
  ): Promise<{ data: string }> {
    return this.call("screenshot", { tabId, ...options });
  }
  setViewport(tabId: string, width: number, height: number, scale = 1): Promise<{ ok: true }> {
    return this.call("viewport", { tabId, width, height, scale });
  }
  screencastStart(
    tabId: string,
    options: { quality?: number; maxWidth?: number; maxHeight?: number } = {},
  ): Promise<{ ok: true }> {
    return this.call("screencastStart", { tabId, ...options });
  }
  screencastStop(tabId: string): Promise<{ ok: true }> {
    return this.call("screencastStop", { tabId });
  }
  downloads(): Promise<{ guid: string; url: string; filename: string; state: string; path: string | null }[]> {
    return this.call("downloads");
  }
  closeBrowser(): Promise<{ ok: true }> {
    return this.call("close");
  }
}
