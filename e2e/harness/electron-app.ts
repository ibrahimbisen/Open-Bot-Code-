import { type ChildProcess, spawn } from "node:child_process";
import { closeSync, openSync, readFileSync } from "node:fs";
import { type Browser, chromium, type Page } from "playwright-core";
import { APP_DIR } from "./app-build";
import { Inspector, waitForJson } from "./inspector";
import { descendants, isAlive, killTree, type ProcessInfo, processTable, stillRunning } from "./processes";
import { SAVE_DIALOG_HOOK } from "./save-dialog-hook";

export interface LaunchOptions {
  electron: string;
  profileDir: string;
  env: NodeJS.ProcessEnv;
  rendererUrl: string;
  cdpPort: number;
  inspectorPort: number;
  logPath: string;
  hideWindows: boolean;
  childLauncher: string | null;
  resetWorkerArgv: boolean;
  extraArgs: string[];
}

export interface QuitResult {
  quitError: string | null;
  exited: boolean;
  exitCode: number | null;
  signal: string | null;
  ms: number;
  leftovers: ProcessInfo[];
}

const START_TIMEOUT_MS = 180_000;

export interface IpcCounts {
  invoke: Record<string, number>;
  send: Record<string, number>;
  push: Record<string, number>;
}

const IPC_KINDS = ["invoke", "send", "push"] as const;

function countRecord(value: unknown): Record<string, number> | null {
  if (typeof value !== "object" || value === null) return null;
  const counts: Record<string, number> = {};
  for (const [key, count] of Object.entries(value)) if (typeof count === "number") counts[key] = count;
  return counts;
}

function ipcCounts(value: unknown): IpcCounts | null {
  if (typeof value !== "object" || value === null) return null;
  const entries = Object.entries(value);
  const pick = (kind: string) => countRecord(entries.find(([key]) => key === kind)?.[1]) ?? {};
  return { invoke: pick("invoke"), send: pick("send"), push: pick("push") };
}

export function emptyIpcCounts(): IpcCounts {
  return { invoke: {}, send: {}, push: {} };
}

export function addIpcCounts(total: IpcCounts, more: IpcCounts): void {
  for (const kind of IPC_KINDS) {
    for (const [channel, count] of Object.entries(more[kind]))
      total[kind][channel] = (total[kind][channel] ?? 0) + count;
  }
}

const IPC_RECORDER = `(() => {
  const { app, ipcMain } = require("electron");
  globalThis.__codebotE2eIpc = { invoke: {}, send: {}, push: {} };
  const count = (kind, channel) => {
    const bucket = globalThis.__codebotE2eIpc[kind];
    const name = String(channel);
    bucket[name] = (bucket[name] || 0) + 1;
  };
  for (const name of ["handle", "handleOnce"]) {
    const original = ipcMain[name].bind(ipcMain);
    ipcMain[name] = (channel, listener) =>
      original(channel, (event, ...args) => {
        count("invoke", channel);
        return listener(event, ...args);
      });
  }
  app.on("web-contents-created", (_event, contents) => {
    contents.on("ipc-message", (_message, channel) => count("send", channel));
    contents.on("ipc-message-sync", (_message, channel) => count("send", channel));
    const send = contents.send;
    contents.send = function (channel, ...args) {
      count("push", channel);
      return send.call(this, channel, ...args);
    };
  });
  return true;
})()`;

const DRAIN_IPC = `(() => {
  const counts = globalThis.__codebotE2eIpc;
  globalThis.__codebotE2eIpc = { invoke: {}, send: {}, push: {} };
  return counts ?? null;
})()`;

function hideWindowsHook(childLauncher: string | null, resetWorkerArgv: boolean): string {
  return `(() => {
  const launcher = ${JSON.stringify(childLauncher)};
  if (launcher) {
    process.execPath = launcher;
    if (process.execPath !== launcher) throw new Error("process.execPath could not be replaced.");
  }
  if (${JSON.stringify(resetWorkerArgv)}) {
    const threads = require("worker_threads");
    const BaseWorker = threads.Worker;
    threads.Worker = class extends BaseWorker {
      constructor(filename, options = {}) {
        super(filename, { ...options, execArgv: options.execArgv ?? [] });
      }
    };
    require("module").syncBuiltinESMExports();
  }
  const { app, BrowserWindow, Notification } = require("electron");
  const hide = (window) => {
    try { window.setOpacity(0); } catch {}
    try { window.setIgnoreMouseEvents(true); } catch {}
    try { window.setSkipTaskbar(true); } catch {}
    try { window.setFocusable(false); } catch {}
  };
  try {
    const showInactive = BrowserWindow.prototype.showInactive;
    BrowserWindow.prototype.show = function () { showInactive.call(this); };
    BrowserWindow.prototype.focus = function () {};
    BrowserWindow.prototype.moveTop = function () {};
  } catch {}
  try { app.focus = () => {}; } catch {}
  try { Notification.prototype.show = function () {}; } catch {}
  app.on("browser-window-created", (_event, window) => hide(window));
  if (process.platform === "darwin" && app.dock) {
    try { app.dock.show = () => Promise.resolve(); } catch {}
    try { app.dock.bounce = () => 0; } catch {}
    app.whenReady().then(() => app.dock.hide());
  }
  return true;
})()`;
}

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`No answer in ${ms} ms.`)), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error: unknown) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

const QUIT_APP = `(() => {
  const electron = require("electron");
  setTimeout(() => electron.app.quit(), 0);
  return true;
})()`;

export class RunningApp {
  readonly pid: number;
  private exitInfo: { code: number | null; signal: string | null } | null = null;
  private readonly exited: Promise<void>;
  private knownTree: ProcessInfo[] = [];
  browser: Browser | null = null;
  page: Page | null = null;
  inspector: Inspector | null = null;
  quitError: string | null = null;
  readonly pageErrors: string[] = [];
  readonly consoleErrors: string[] = [];

  private constructor(
    private readonly child: ChildProcess,
    readonly options: LaunchOptions,
    private readonly logFd: number,
  ) {
    if (child.pid === undefined) throw new Error("Electron did not start.");
    this.pid = child.pid;
    this.exited = new Promise((done) => {
      child.on("exit", (code, signal) => {
        this.exitInfo = { code, signal };
        done();
      });
    });
  }

  static async launch(options: LaunchOptions): Promise<RunningApp> {
    const logFd = openSync(options.logPath, "a");
    const args = [
      APP_DIR,
      `--user-data-dir=${options.profileDir}`,
      "--use-mock-keychain",
      `--remote-debugging-port=${options.cdpPort}`,
      `--inspect-brk=127.0.0.1:${options.inspectorPort}`,
      ...options.extraArgs,
    ];
    const child = spawn(options.electron, args, {
      env: options.env,
      stdio: ["ignore", logFd, logFd],
      detached: process.platform !== "win32",
    });
    const app = new RunningApp(child, options, logFd);
    try {
      await app.attach();
    } catch (error) {
      await app.kill();
      throw error;
    }
    return app;
  }

  get running(): boolean {
    return this.exitInfo === null;
  }

  get exit(): { code: number | null; signal: string | null } | null {
    return this.exitInfo;
  }

  private async attach(): Promise<void> {
    const alive = () => this.running;
    const inspector = await Inspector.connect(this.options.inspectorPort, START_TIMEOUT_MS, alive);
    this.inspector = inspector;
    await inspector.send("Runtime.enable");
    await inspector.runWithStartHook(START_TIMEOUT_MS, async () => {
      if (this.options.hideWindows)
        await inspector.evaluate(hideWindowsHook(this.options.childLauncher, this.options.resetWorkerArgv), false);
      await inspector.evaluate(IPC_RECORDER, false);
      await inspector.evaluate(SAVE_DIALOG_HOOK, false);
    });
    const deadline = Date.now() + START_TIMEOUT_MS;
    await this.waitForMainTarget(deadline);
    for (let attempt = 1; ; attempt += 1) {
      const page = await this.connectToMainPage(deadline).catch((error: unknown) => {
        if (Date.now() > deadline || !this.running) throw error;
        return null;
      });
      if (page) {
        this.page = page;
        break;
      }
      await this.browser?.close().catch(() => undefined);
      this.browser = null;
      await new Promise((done) => setTimeout(done, Math.min(5_000, attempt * 1_000)));
    }
    this.page.on("pageerror", (error) => this.pageErrors.push(error.stack ?? error.message));
    this.page.on("console", (message) => {
      if (message.type() === "error") this.consoleErrors.push(message.text().slice(0, 500));
    });
  }

  private async waitForMainTarget(deadline: number): Promise<void> {
    const list = `http://127.0.0.1:${this.options.cdpPort}/json/list`;
    for (;;) {
      if (!this.running)
        throw new Error(`Electron exited (${JSON.stringify(this.exitInfo)}) before the window opened.`);
      const failure = this.startupFailure();
      if (failure) throw new Error(`CodeBot failed to start: ${failure}`);
      const targets = await waitForJson<Array<{ type?: string; url?: string }>>(list, 10_000, () => this.running).catch(
        () => [],
      );
      if (targets.some((target) => target.type === "page" && this.isMainUrl(target.url ?? ""))) return;
      if (Date.now() > deadline) throw new Error("The main window did not open.");
      await new Promise((done) => setTimeout(done, 250));
    }
  }

  private async connectToMainPage(deadline: number): Promise<Page | null> {
    this.browser = await chromium.connectOverCDP(`http://127.0.0.1:${this.options.cdpPort}`, {
      timeout: Math.max(5_000, Math.min(30_000, deadline - Date.now())),
    });
    const settleBy = Math.min(deadline, Date.now() + 30_000);
    while (Date.now() < settleBy) {
      if (!this.running)
        throw new Error(`Electron exited (${JSON.stringify(this.exitInfo)}) before the window opened.`);
      const failure = this.startupFailure();
      if (failure) throw new Error(`CodeBot failed to start: ${failure}`);
      for (const context of this.browser.contexts()) {
        for (const page of context.pages()) {
          if (!this.isMainUrl(page.url())) continue;
          const ready = await withTimeout(
            page.evaluate(() => typeof window.codebot === "object" && window.codebot !== null),
            5_000,
          ).catch(() => false);
          if (ready) return page;
        }
      }
      await new Promise((done) => setTimeout(done, 250));
    }
    return null;
  }

  private isMainUrl(url: string): boolean {
    if (!url.startsWith(this.options.rendererUrl)) return false;
    const path = new URL(url).pathname;
    return path === "/" || path === "/index.html";
  }

  startupFailure(): string | null {
    try {
      const text = readFileSync(this.options.logPath, "utf8");
      const match = /ERROR \[main\] CodeBot failed to start: (.*)/u.exec(text);
      return match?.[1]?.slice(0, 1_000) ?? null;
    } catch {
      return null;
    }
  }

  mainPage(): Page {
    if (!this.page) throw new Error("No main page.");
    return this.page;
  }

  tree(): ProcessInfo[] {
    const rows = descendants(this.pid, processTable());
    const known = new Map(this.knownTree.map((row) => [row.pid, row]));
    for (const row of rows) known.set(row.pid, row);
    this.knownTree = [...known.values()];
    return rows;
  }

  async evaluateMain(expression: string): Promise<unknown> {
    if (!this.inspector) throw new Error("No main-process inspector.");
    return this.inspector.evaluate(expression);
  }

  async drainIpc(): Promise<IpcCounts | null> {
    if (!this.running || !this.inspector) return null;
    return ipcCounts(await this.evaluateMain(DRAIN_IPC).catch(() => null));
  }

  async waitForExit(timeoutMs: number): Promise<boolean> {
    if (!this.running) return true;
    const timer = new Promise<boolean>((done) => setTimeout(() => done(false), timeoutMs));
    return Promise.race([this.exited.then(() => true), timer]);
  }

  async quit(timeoutMs = 60_000): Promise<QuitResult> {
    const started = Date.now();
    this.tree();
    const before = [...this.knownTree];
    await this.browser?.close().catch(() => undefined);
    this.browser = null;
    const quitAnswer = await this.evaluateMain(QUIT_APP).catch((error: unknown) =>
      error instanceof Error ? error.message : String(error),
    );
    if (quitAnswer !== true) this.quitError = String(quitAnswer);
    this.inspector?.close();
    this.inspector = null;
    const exited = await this.waitForExit(timeoutMs);
    const ms = Date.now() - started;
    let leftovers = stillRunning(before);
    const settleBy = Date.now() + 13_000;
    while (leftovers.length > 0 && Date.now() < settleBy) {
      await new Promise((done) => setTimeout(done, 250));
      leftovers = stillRunning(before);
    }
    const result: QuitResult = {
      quitError: this.quitError,
      exited,
      exitCode: this.exitInfo?.code ?? null,
      signal: this.exitInfo?.signal ?? null,
      ms,
      leftovers,
    };
    await this.kill();
    return result;
  }

  async kill(): Promise<ProcessInfo[]> {
    if (this.running) this.tree();
    const tree = [...this.knownTree];
    this.inspector?.close();
    await this.browser?.close().catch(() => undefined);
    this.browser = null;
    if (this.running && process.platform !== "win32") {
      try {
        process.kill(-this.pid, "SIGKILL");
      } catch {}
    } else if (this.running) {
      this.child.kill("SIGKILL");
    }
    killTree(tree);
    await this.waitForExit(10_000);
    try {
      closeSync(this.logFd);
    } catch {}
    return tree.filter((row) => isAlive(row.pid));
  }
}
