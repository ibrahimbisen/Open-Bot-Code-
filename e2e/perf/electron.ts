import { type ChildProcess, spawn } from "node:child_process";
import { closeSync, openSync } from "node:fs";
import { join } from "node:path";
import { type Browser, chromium, type Page } from "playwright-core";
import { Inspector, waitForJson } from "../harness/inspector";
import { REPO } from "../harness/paths";
import { descendants, isAlive, killTree, processTable } from "../harness/processes";

/** The production bundle built by e2e/perf/build.sh (electron-vite build, no packaging). */
export const PERF_APP_DIR = join(REPO, "out-perf-app");
/** The production renderer origin (`codebot-app` protocol of the main process). */
export const PROD_RENDERER = "codebot-app://app";

export type WindowMode = "transparent" | "hidden";

/**
 * Same start hook as the e2e harness (e2e/harness/electron-app.ts), plus a "hidden" mode. "transparent": windows
 * are shown inactive with opacity 0 (Chromium treats them as visible and paints them). "hidden": windows are never
 * shown (Chromium treats them as occluded), to compare with the Tauri test mode, whose windows are hidden.
 */
function startHook(childLauncher: string | null, mode: WindowMode): string {
  return `(() => {
  const launcher = ${JSON.stringify(childLauncher)};
  if (launcher) process.execPath = launcher;
  const hiddenMode = ${JSON.stringify(mode === "hidden")};
  const { app, BrowserWindow, Notification } = require("electron");
  const hide = (window) => {
    try { window.setOpacity(0); } catch {}
    try { window.setIgnoreMouseEvents(true); } catch {}
    try { window.setSkipTaskbar(true); } catch {}
    try { window.setFocusable(false); } catch {}
    if (hiddenMode) { try { window.hide(); } catch {} }
  };
  try {
    const showInactive = BrowserWindow.prototype.showInactive;
    BrowserWindow.prototype.show = hiddenMode ? function () {} : function () { showInactive.call(this); };
    if (hiddenMode) BrowserWindow.prototype.showInactive = function () {};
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

export interface ElectronLaunch {
  electron: string;
  profileDir: string;
  env: NodeJS.ProcessEnv;
  cdpPort: number;
  inspectorPort: number;
  logPath: string;
  childLauncher: string | null;
  extraArgs: string[];
  windowMode: WindowMode;
}

export class PerfElectron {
  readonly pid: number;
  readonly spawnedAt: number;
  resumedAt = 0;
  private exitInfo: { code: number | null; signal: string | null } | null = null;
  private readonly exited: Promise<void>;
  private browser: Browser | null = null;

  private constructor(
    private readonly child: ChildProcess,
    readonly options: ElectronLaunch,
    private readonly logFd: number,
  ) {
    if (child.pid === undefined) throw new Error("Electron did not start.");
    this.pid = child.pid;
    this.spawnedAt = Date.now();
    this.exited = new Promise((done) => {
      child.on("exit", (code, signal) => {
        this.exitInfo = { code, signal };
        done();
      });
    });
  }

  get running(): boolean {
    return this.exitInfo === null;
  }

  static async launch(options: ElectronLaunch): Promise<PerfElectron> {
    const logFd = openSync(options.logPath, "a");
    const child = spawn(
      options.electron,
      [
        PERF_APP_DIR,
        `--user-data-dir=${options.profileDir}`,
        "--use-mock-keychain",
        `--remote-debugging-port=${options.cdpPort}`,
        `--inspect-brk=127.0.0.1:${options.inspectorPort}`,
        ...options.extraArgs,
      ],
      { env: options.env, stdio: ["ignore", logFd, logFd], detached: true },
    );
    const app = new PerfElectron(child, options, logFd);
    try {
      const inspector = await Inspector.connect(options.inspectorPort, 120_000, () => app.running);
      await inspector.send("Runtime.enable");
      await inspector.runWithStartHook(120_000, async () => {
        await inspector.evaluate(startHook(options.childLauncher, options.windowMode), false);
      });
      app.resumedAt = Date.now();
      inspector.close();
    } catch (error) {
      await app.kill();
      throw error;
    }
    return app;
  }

  /** Connects Playwright over CDP and returns the main page once window.codebot exists. */
  async page(timeoutMs = 120_000): Promise<Page> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      if (!this.running) throw new Error(`Electron exited ${JSON.stringify(this.exitInfo)}.`);
      try {
        const targets = await waitForJson<Array<{ type?: string; url?: string }>>(
          `http://127.0.0.1:${this.options.cdpPort}/json/list`,
          5_000,
          () => this.running,
        );
        if (targets.some((target) => target.type === "page" && isMain(target.url ?? ""))) {
          this.browser ??= await chromium.connectOverCDP(`http://127.0.0.1:${this.options.cdpPort}`, {
            timeout: 30_000,
          });
          for (const context of this.browser.contexts()) {
            for (const page of context.pages()) {
              if (!isMain(page.url())) continue;
              const ready = await page
                .evaluate(() => typeof window.codebot === "object" && window.codebot !== null)
                .catch(() => false);
              if (ready) return page;
            }
          }
        }
      } catch {}
      if (Date.now() > deadline) throw new Error("The main window did not become ready.");
      await new Promise((done) => setTimeout(done, 100));
    }
  }

  /** Drops the CDP connection so that no DevTools session stays attached while memory is read. */
  async detach(): Promise<void> {
    await this.browser?.close().catch(() => undefined);
    this.browser = null;
  }

  async quit(timeoutMs = 60_000): Promise<{ exited: boolean; ms: number }> {
    const started = Date.now();
    await this.detach();
    const tree = [this.pid, ...descendants(this.pid, processTable()).map((row) => row.pid)];
    try {
      const inspector = await Inspector.connect(this.options.inspectorPort, 10_000, () => this.running);
      await inspector
        .evaluate(
          `(() => { const electron = require("electron"); setTimeout(() => electron.app.quit(), 0); return true; })()`,
        )
        .catch(() => undefined);
      inspector.close();
    } catch {}
    const exited = await this.waitForExit(timeoutMs);
    const ms = Date.now() - started;
    await this.kill();
    killTree(
      processTable().filter((row) => tree.includes(row.pid)),
      "SIGKILL",
    );
    return { exited, ms };
  }

  async waitForExit(timeoutMs: number): Promise<boolean> {
    if (!this.running) return true;
    const timer = new Promise<boolean>((done) => setTimeout(() => done(false), timeoutMs));
    return Promise.race([this.exited.then(() => true), timer]);
  }

  async kill(): Promise<void> {
    const tree = descendants(this.pid, processTable());
    await this.detach();
    if (this.running) {
      try {
        process.kill(-this.pid, "SIGKILL");
      } catch {}
    }
    killTree(tree);
    await this.waitForExit(10_000);
    try {
      closeSync(this.logFd);
    } catch {}
    for (const row of tree) if (isAlive(row.pid)) killTree([row]);
  }
}

function isMain(url: string): boolean {
  if (!url.startsWith(PROD_RENDERER) && !url.startsWith("http://127.0.0.1")) return false;
  try {
    const path = new URL(url).pathname;
    return path === "/" || path === "/index.html";
  } catch {
    return false;
  }
}
